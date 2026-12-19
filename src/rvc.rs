//! In-process RVC v2. 48 kHz mono in/out, 16 kHz features and 40 kHz synthesis.
use crate::dsp::FRAME;
use anyhow::{Context, Result, ensure};
use ort::{session::Session, value::Tensor};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub const BLOCK: usize = 8; // 80 ms
const HISTORY: usize = 14;
const FUTURE: usize = 4; // context for pitch estimation and consonants near block boundaries
const STEPS: usize = HISTORY + BLOCK + FUTURE;
const HOP: usize = 160;
const SOURCE: usize = 400;
const FADE: usize = SOURCE;

pub fn root() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = std::env::var_os("OPENMIC_TEST_VOICE_ROOT") {
        return dir.into();
    }
    directories::BaseDirs::new()
        .expect("user profile")
        .data_local_dir()
        .join("OpenMic/Voice")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub natural: bool,
    pub path: PathBuf,
    pub label: String,
}

pub fn models() -> Vec<Model> {
    let mut models = vec![];
    for entry in std::fs::read_dir(root().join("models"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let folder = entry.path();
        let Ok(data) = std::fs::read(folder.join("params.json")) else {
            continue;
        };
        let Ok(info) = serde_json::from_slice::<serde_json::Value>(&data) else {
            continue;
        };
        if info["voice_changer_type"] != "RVC"
            || info["sample_rate"] != 40000
            || info["is_f0"] != true
            || info["embedder"] != "hubert_base_l12"
        {
            continue;
        }
        let Some(filename) = info["model_file"].as_str() else {
            continue;
        };
        if Path::new(filename).file_name() != Some(filename.as_ref())
            || !filename.ends_with(".onnx")
        {
            continue;
        }
        let path = folder.join(filename);
        if !path.is_file() {
            continue;
        }
        let label = match filename {
            "kikoto_kurage_v2_40k_e100.onnx" => "Kikoto Kurage",
            "kikoto_mahiro_v2_40k.onnx" => "Kikoto Mahiro",
            "tokina_shigure_v2_40k_e100.onnx" => "Tokina Shigure",
            "amitaro_73e_2628s_best_epoch.onnx" => "Amitaro",
            "tsukuyomi_20e_1780s_best_epoch.onnx" => "Tsukuyomi-chan",
            _ => info["name"].as_str().unwrap_or(filename),
        };
        models.push(Model {
            natural: false,
            path,
            label: label.into(),
        });
    }
    models.sort_by(|a, b| a.path.cmp(&b.path));
    let mut voices = crate::meanvc::models(&root().join("MeanVC2"));
    voices.extend(models);
    voices
}

pub(crate) fn init() -> Result<()> {
    // A user can now install a missing runtime without restarting OpenMic.
    let runtime = root().join("runtime");
    let path = runtime.join(if cfg!(windows) {
        "onnxruntime.dll"
    } else {
        "libonnxruntime.so"
    });
    ensure!(path.is_absolute() && path.is_file(), "Missing ONNX Runtime");
    #[cfg(windows)]
    ensure!(
        runtime.join("DirectML.dll").is_file(),
        "Missing DirectML.dll"
    );
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    let result = INIT.get_or_init(|| {
        std::panic::catch_unwind(|| -> Result<()> {
            #[cfg(windows)]
            {
                // Pin the sibling DirectML dependency before ORT resolves it by name.
                static DML: OnceLock<libloading::Library> = OnceLock::new();
                let path = runtime.join("DirectML.dll");
                // SAFETY: fixed application runtime location, independent of voice model paths.
                let _ = DML.set(unsafe { libloading::Library::new(path) }?);
            }
            ort::init_from(path.to_string_lossy()).commit()?;
            Ok(())
        })
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Could not load ONNX Runtime 1.22")))
        .map_err(|e| e.to_string())
    });
    result.as_ref().map_err(|e| anyhow::anyhow!("{e}")).copied()
}

pub(crate) fn session(path: &Path, gpu: bool) -> Result<Session> {
    let mut builder = Session::builder()?
        .with_intra_threads(if gpu { 1 } else { 4 })?
        .with_intra_op_spinning(false)?;
    if gpu {
        let dml = ort::execution_providers::directml::DirectMLExecutionProvider::default()
            .build()
            .error_on_failure();
        builder = builder
            .with_memory_pattern(false)?
            .with_parallel_execution(false)?
            .with_execution_providers([dml])?;
    }
    Ok(builder.commit_from_file(path)?)
}

pub struct Converter {
    content: Session,
    pitch: Session,
    voice: Session,
    history: Vec<f32>,
    filter: crate::resample::LowPass,
    tail: Vec<f32>,
}
impl Converter {
    pub fn load(model: &Model, gpu: bool) -> Result<Self> {
        init()?;
        let content = session(&root().join("contentvec-f.onnx"), gpu).context("ContentVec")?;
        let pitch = session(&root().join("tiny.onnx"), gpu).context("CREPE")?;
        let voice = session(&model.path, gpu).context("RVC")?;
        Ok(Self {
            content,
            pitch,
            voice,
            history: vec![0.; STEPS * HOP],
            filter: crate::resample::LowPass::new(48000, 16000).unwrap(),
            tail: vec![0.; FADE],
        })
    }
    pub fn reset(&mut self) {
        self.history.fill(0.);
        self.tail.fill(0.);
        self.filter = crate::resample::LowPass::new(48000, 16000).unwrap();
    }
    pub fn process(&mut self, input: &[f32], shift: i32) -> Result<Vec<f32>> {
        ensure!(input.len() == BLOCK * FRAME, "Unexpected input length");
        let x = &mut self.history;
        x.rotate_left(BLOCK * HOP);
        for (dst, src) in x[(STEPS - BLOCK) * HOP..]
            .iter_mut()
            .zip(input.as_chunks::<3>().0)
        {
            *dst = self.filter.sample(src[0]);
            self.filter.sample(src[1]);
            self.filter.sample(src[2]);
        }
        if x.iter().all(|v| v.abs() < 1e-5) {
            self.tail.fill(0.);
            return Ok(vec![0.; BLOCK * FRAME]);
        }
        let results = self
            .content
            .run(ort::inputs![Tensor::from_array(([1, x.len()], x.clone()))?])?;
        let (_, features) = results
            .get("unit12")
            .context("Missing layer 12")?
            .try_extract_tensor::<f32>()?;
        ensure!(
            features.len() >= 768 && features.len() % 768 == 0,
            "Invalid ContentVec output"
        );
        let mut units = Vec::with_capacity(STEPS * 768);
        for i in 0..STEPS {
            let offset = (i / 2).min(features.len() / 768 - 1) * 768;
            units.extend_from_slice(&features[offset..offset + 768]);
        }
        let mut windows = vec![0.; STEPS * 1024];
        for (i, w) in windows.chunks_mut(1024).enumerate() {
            let center = i * HOP;
            let start = center.saturating_sub(512);
            let end = (center + 512).min(x.len());
            let left = start + 512 - center;
            w[left..left + end - start].copy_from_slice(&x[start..end]);
            let mean = w.iter().sum::<f32>() / 1024.;
            let scale = (w.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / 1024.)
                .sqrt()
                .max(1e-6);
            for v in w {
                *v = (*v - mean) / scale;
            }
        }
        let pitch = self
            .pitch
            .run(ort::inputs![Tensor::from_array(([STEPS, 1024], windows))?])?;
        let (_, bins) = pitch[0].try_extract_tensor::<f32>()?;
        ensure!(bins.len() == STEPS * 360, "Invalid pitch output");
        let hz: Vec<_> = bins.chunks(360).map(|b| frequency(b, shift)).collect();
        let coarse: Vec<i64> = hz
            .iter()
            .map(|&f| {
                let mel = |v: f32| (1. + v / 700.).ln();
                (1. + 254. * (mel(f) - mel(50.)) / (mel(1100.) - mel(50.)))
                    .round()
                    .clamp(1., 255.) as i64
            })
            .collect();
        let result = self.voice.run(ort::inputs![
            Tensor::from_array(([1, STEPS, 768], units))?,
            Tensor::from_array(([1], vec![STEPS as i64]))?,
            Tensor::from_array(([1, STEPS], coarse))?,
            Tensor::from_array(([1, STEPS], hz))?,
            Tensor::from_array(([1], vec![0i64]))?
        ])?;
        let (_, audio) = result[0].try_extract_tensor::<f32>()?;
        ensure!(
            audio.len() == STEPS * SOURCE && audio.iter().all(|s| s.is_finite()),
            "Invalid RVC audio"
        );
        let mut output = stitch(&audio[HISTORY * SOURCE..], &mut self.tail);
        // Preserve gated pauses. Models can otherwise invent breath noise in silent context.
        for (i, frame) in output.chunks_mut(FRAME).enumerate() {
            let gain = |j: usize| {
                let start = (HISTORY + j - 1) * HOP;
                let peak = x[start..start + 3 * HOP]
                    .iter()
                    .fold(0f32, |p, v| p.max(v.abs()));
                (peak * 300.).min(1.)
            };
            let (a, b) = (gain(i), gain(i + 1));
            for (j, sample) in frame.iter_mut().enumerate() {
                *sample *= a + (b - a) * j as f32 / FRAME as f32;
            }
        }
        Ok(output)
    }
}

// CREPE bins are spaced 20 cents apart. Average around the strongest voiced peak.
fn frequency(b: &[f32], shift: i32) -> f32 {
    let peak = (39..310).max_by(|&a, &c| b[a].total_cmp(&b[c])).unwrap();
    if b[peak] < 0.18 {
        return 0.;
    }
    let mut sum = 0.;
    let mut weight = 0.;
    for (i, &prob) in b.iter().enumerate().skip(peak - 4).take(9) {
        sum += prob * i as f32;
        weight += prob;
    }
    10. * 2f32.powf((1997.38 + 20. * sum / weight.max(1e-8) + shift as f32 * 100.) / 1200.)
}

// Align periodic speech across successive inferences before fading and resampling.
fn stitch(audio: &[f32], tail: &mut [f32]) -> Vec<f32> {
    let mut best = 0;
    let mut score = f32::NEG_INFINITY;
    for lag in 0..SOURCE {
        let w = &audio[lag..lag + FADE];
        let corr = w.iter().zip(tail.iter()).map(|(a, b)| a * b).sum::<f32>()
            / (1e-8 + w.iter().map(|v| v * v).sum::<f32>()).sqrt();
        if corr > score {
            best = lag;
            score = corr;
        }
    }
    let mut slice = audio[best..best + BLOCK * SOURCE + 1].to_vec();
    for i in 0..FADE {
        let w = 0.5 - 0.5 * (std::f32::consts::PI * i as f32 / FADE as f32).cos();
        slice[i] = tail[i] * (1. - w) + slice[i] * w;
    }
    let end = best + BLOCK * SOURCE;
    tail.copy_from_slice(&audio[end..end + FADE]);
    (0..BLOCK * FRAME)
        .map(|i| {
            let p = i * 5 / 6;
            let t = (i * 5 % 6) as f32 / 6.;
            (slice[p] * (1. - t) + slice[p + 1] * t).clamp(-1., 1.)
        })
        .collect()
}

use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
use std::{
    sync::{
        Arc,
        atomic::{AtomicI32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
type Frame = [f32; FRAME];
type Input = (u64, Instant, Frame);
type Output = (u64, Frame);

/// Preload the model once. Pauses invalidate both queues without waiting on inference.
pub struct Stream {
    input: Sender<Input>,
    output: Receiver<Output>,
    state: Arc<State>,
}
// Even epochs convert. Odd epochs pass through. Invalidating an in-flight
// block must advance the generation without undoing a concurrent mode change.
trait VoiceEpoch {
    fn change(&self, f: impl FnMut(u64) -> Option<u64>);
    fn current(&self) -> u64;
    fn set_pass(&self, pass: bool) {
        self.change(|e| ((e & 1 != 0) != pass).then(|| e.wrapping_add(1)));
    }
    fn invalidate(&self) {
        self.change(|e| Some(e.wrapping_add(2)));
    }
    fn accepts(&self, tag: u64) -> bool {
        tag & 1 == 0 && self.current() == tag
    }
}
impl VoiceEpoch for AtomicU64 {
    fn current(&self) -> u64 {
        self.load(Ordering::Acquire)
    }
    fn change(&self, f: impl FnMut(u64) -> Option<u64>) {
        let _ = self.try_update(Ordering::AcqRel, Ordering::Relaxed, f);
    }
}

struct State {
    epoch: AtomicU64, // low bit = pass-through
    shift: AtomicI32,
    status: Mutex<String>,
}
impl Stream {
    pub fn start(model: Model, gpu: bool, shift: i32, pass: bool) -> Self {
        let capacity = if model.natural {
            crate::meanvc::BLOCK
        } else {
            BLOCK
        } * 2;
        let (input, rx) = bounded(capacity);
        let (tx, output) = bounded(capacity);
        let state = Arc::new(State {
            epoch: AtomicU64::new(pass as u64),
            shift: AtomicI32::new(shift),
            status: Mutex::new(format!("Loading {}…", model.label)),
        });
        let worker = state.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("openmic-voice".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    worker.run(model, gpu, rx, tx)
                }));
                if let Err(e) = result.unwrap_or_else(|_| Err(anyhow::anyhow!("Inference stopped")))
                {
                    *worker.status.lock() = format!("Conversion unavailable · {e:#}");
                }
            })
        {
            *state.status.lock() = e.to_string()
        }
        Self {
            input,
            output,
            state,
        }
    }
    pub fn update(&self, pass: bool, shift: i32) {
        self.state.shift.store(shift, Ordering::Relaxed);
        self.state.epoch.set_pass(pass);
    }
    pub fn invalidate(&self) {
        self.state.epoch.invalidate();
    }
    pub fn status(&self) -> String {
        self.state.status.lock().clone()
    }
    pub fn process(&self, f: &mut Frame, muted: bool) {
        let epoch = self.state.epoch.current();
        if muted {
            f.fill(0.);
            return;
        }
        if epoch & 1 != 0 {
            return;
        }
        let _ = self.input.try_send((epoch, Instant::now(), *f));
        f.fill(0.);
        while let Ok((tag, out)) = self.output.try_recv() {
            if epoch == tag && self.state.epoch.accepts(tag) {
                *f = out;
                break;
            }
        }
    }
}
enum Processor {
    Rvc(Box<Converter>),
    Natural(Box<crate::meanvc::Natural>),
}
impl Processor {
    fn reset(&mut self) {
        match self {
            Self::Rvc(c) => c.reset(),
            Self::Natural(c) => c.reset(),
        }
    }
    fn process(&mut self, input: &[f32], shift: i32) -> Result<Vec<f32>> {
        match self {
            Self::Rvc(c) => c.process(input, shift),
            Self::Natural(c) => c.process(input),
        }
    }
}
impl State {
    fn run(&self, model: Model, gpu: bool, rx: Receiver<Input>, tx: Sender<Output>) -> Result<()> {
        let (mut converter, frames) = if model.natural {
            (
                Processor::Natural(Box::new(crate::meanvc::Natural::load(&model.path)?)),
                crate::meanvc::BLOCK,
            )
        } else {
            (
                Processor::Rvc(Box::new(Converter::load(&model, gpu)?)),
                BLOCK,
            )
        };
        let mut block = vec![0.0002; frames * FRAME];
        if model.natural {
            converter.process(&block, 0)?;
        }
        converter.process(&block, 0)?;
        converter.reset();
        block.clear();
        self.epoch.invalidate();
        *self.status.lock() = format!("{} ready", model.label);
        let mut current = 0;
        let mut silent_blocks = 0;
        while let Ok((tag, time, frame)) = rx.recv() {
            if !self.epoch.accepts(tag) {
                continue;
            }
            if current != tag || time.elapsed() > Duration::from_millis(100) {
                converter.reset();
                block.clear();
                current = tag;
                silent_blocks = 0;
                if time.elapsed() > Duration::from_millis(100) {
                    continue;
                }
            }
            block.extend(frame);
            if block.len() != frames * FRAME {
                continue;
            }
            if model.natural {
                // Flush trailing speech, then drop the inference history during gated pauses.
                if block.iter().all(|s| s.abs() < 1e-5) {
                    if silent_blocks == 3 {
                        block.clear();
                        continue;
                    }
                    silent_blocks += 1;
                } else {
                    if silent_blocks == 3 {
                        converter.reset();
                    }
                    silent_blocks = 0;
                }
            }
            let now = Instant::now();
            let converted = converter.process(&block, self.shift.load(Ordering::Relaxed))?;
            block.clear();
            let ms = now.elapsed().as_millis();
            if !self.epoch.accepts(tag) {
                continue;
            }
            for &f in converted.as_chunks::<FRAME>().0 {
                if tx.send((tag, f)).is_err() {
                    return Ok(());
                }
            }
            let state = if ms >= (frames * 10) as u128 {
                " · slower than real time"
            } else {
                ""
            };
            *self.status.lock() = format!(
                "{} · {ms} ms processing per {} ms block{state}",
                model.label,
                frames * 10
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_stream() -> (Stream, Receiver<Input>, Sender<Output>) {
        let (input, rx) = bounded(2);
        let (tx, output) = bounded(3);
        let stream = Stream {
            input,
            output,
            state: Arc::new(State {
                epoch: AtomicU64::new(0),
                shift: AtomicI32::new(0),
                status: Mutex::new(String::new()),
            }),
        };
        (stream, rx, tx)
    }

    proptest::proptest! {
        #[test]
        fn generated_voice_transitions(actions in proptest::collection::vec(0u8..8, 1..128)) {
            check_transitions(actions)?;
        }
    }

    fn check_transitions(actions: Vec<u8>) -> Result<(), proptest::test_runner::TestCaseError> {
        let (stream, rx, tx) = test_stream();
        let mut pending = std::collections::VecDeque::new();
        let (mut muted, mut pass, mut generation) = (false, false, 0u64);
        for (i, action) in actions.into_iter().enumerate() {
            match action {
                0 => {
                    muted = !muted;
                    generation += 2;
                    stream.invalidate();
                }
                1 | 2 => {
                    let next = action == 1;
                    generation += u64::from(next != pass);
                    pass = next;
                    stream.update(pass, i as i32);
                }
                3 => {
                    generation += 2;
                    stream.invalidate();
                }
                4 | 5 => {
                    // Simulate late inference, including a result delivered after a mode change.
                    if let Ok((tag, _, data)) = rx.try_recv() {
                        let sample = data[0] * 0.5;
                        if tx.try_send((tag, [sample; FRAME])).is_ok() {
                            pending.push_back((tag, sample));
                        }
                    }
                }
                _ => {}
            }
            let raw = (i + 1) as f32 / 128.;
            let mut data = [raw; FRAME];
            let before = rx.len();
            stream.process(&mut data, muted);
            let expected = if muted {
                0.
            } else if pass {
                raw
            } else {
                let mut sample = 0.;
                while let Some((tag, value)) = pending.pop_front() {
                    if tag == generation {
                        sample = value;
                        break;
                    }
                }
                sample
            };
            proptest::prop_assert_eq!(stream.state.epoch.current(), generation);
            proptest::prop_assert!(data.iter().all(|v| *v == expected));
            proptest::prop_assert_eq!(rx.len(), (before + usize::from(!pass && !muted)).min(2));
            proptest::prop_assert_eq!(tx.len(), pending.len());
        }
        Ok(())
    }

    impl VoiceEpoch for loom::sync::atomic::AtomicU64 {
        fn current(&self) -> u64 {
            self.load(Ordering::Acquire)
        }
        fn change(&self, f: impl FnMut(u64) -> Option<u64>) {
            let _ = self.fetch_update(Ordering::AcqRel, Ordering::Relaxed, f);
        }
    }

    #[test]
    fn concurrent_voice_transitions() {
        use loom::{
            sync::{Arc, atomic::AtomicU64},
            thread,
        };
        loom::model(|| {
            let epoch = Arc::new(AtomicU64::new(0));
            let mode = epoch.clone();
            let worker = thread::spawn(move || {
                mode.set_pass(true);
                assert!(!mode.accepts(0));
                mode.set_pass(false);
            });
            let previous = epoch.current();
            epoch.invalidate();
            assert!(!epoch.accepts(previous));
            worker.join().unwrap();
            assert_eq!(epoch.current(), 4);
            assert!(!epoch.accepts(0));
            assert!(epoch.accepts(4));
        });
    }

    #[test]
    fn pass_through_and_mute_never_replay_queued_voice() {
        let (stream, rx, tx) = test_stream();
        tx.send((0, [0.7; FRAME])).unwrap();
        stream.update(true, 3);
        let mut data = [0.25; FRAME];
        stream.process(&mut data, false);
        assert_eq!(data, [0.25; FRAME]);
        let pass_through = data[0];
        assert!(rx.is_empty());
        stream.process(&mut data, true);
        assert_eq!(data, [0.; FRAME]);
        let muted = data[0];
        stream.update(false, 3);
        data.fill(0.33);
        stream.process(&mut data, false);
        assert_eq!(data, [0.; FRAME]);
        let (tag, _, raw) = rx.recv().unwrap();
        assert_eq!(raw, [0.33; FRAME]);
        tx.send((tag, [0.6; FRAME])).unwrap();
        stream.invalidate();
        stream.process(&mut data, false);
        assert_eq!(data, [0.; FRAME]);
        assert_eq!(stream.state.shift.load(Ordering::Relaxed), 3);
        crate::evidence(
            "voice-isolation.json",
            serde_json::json!({
                "input":0.25,"queued":0.7,"pass_through":pass_through,"muted":muted,
                "after_resume_tag":tag,"after_invalidate":data[0],
                "final_epoch":stream.state.epoch.current()
            }),
        );
    }

    #[test]
    fn pitch_octave_and_unvoiced() {
        let mut bins = [0.; 360];
        assert_eq!(frequency(&bins, 0), 0.);
        bins[120] = 0.8;
        assert!((frequency(&bins, 12) / frequency(&bins, 0) - 2.).abs() < 0.001);
    }

    #[test]
    #[ignore = "requires local RVC assets and DirectML"]
    fn installed_models() {
        let voices: Vec<_> = models().into_iter().filter(|m| !m.natural).collect();
        assert!(!voices.is_empty());
        for voice in voices {
            let now = std::time::Instant::now();
            let mut c = Converter::load(&voice, true).unwrap();
            let source = std::env::var_os("OPENMIC_RVC_TEST_WAV").map(PathBuf::from);
            let mut input = if let Some(path) = &source {
                crate::decode::load_clip(path).unwrap()
            } else {
                (0..15 * BLOCK * FRAME)
                    .map(|i| 0.16 * (i as f32 * std::f32::consts::PI / 160.).sin())
                    .collect()
            };
            input.resize(input.len() + 2 * BLOCK * FRAME, 0.);
            let mut audio = vec![];
            let mut times = vec![];
            let mut peak = 0f32;
            for frame in input.as_chunks::<{ BLOCK * FRAME }>().0 {
                let t = std::time::Instant::now();
                let out = c.process(frame, 0).unwrap();
                audio.extend_from_slice(&out);
                times.push(t.elapsed().as_millis());
                assert_eq!(out.len(), BLOCK * FRAME);
                peak = out.iter().fold(peak, |p, x| p.max(x.abs()));
            }
            eprintln!(
                "{} {:?}, {:?} peak {}",
                voice.label,
                now.elapsed(),
                times,
                peak
            );
            assert!(peak > 0.0001);
            if let Some(source) = source {
                let out = source.with_file_name(format!("{}-converted.wav", voice.label));
                crate::record::export_pad(
                    &out,
                    &source,
                    &crate::dsp::Clip::new(0, Arc::new(audio), 1.),
                )
                .unwrap();
            }
            c.reset();
            assert_eq!(
                c.process(&vec![0.; BLOCK * FRAME], 0).unwrap(),
                vec![0.; BLOCK * FRAME]
            );
        }
    }
}
