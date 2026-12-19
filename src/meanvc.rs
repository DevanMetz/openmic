//! Streaming MeanVC2 (ASLP-lab), Moonbox 120 ms ONNX export.
//! 16 kHz Kaldi features -> causal content encoder -> three flow steps -> Vocos.
use crate::{dsp::FRAME, resample::LowPass, rvc};
use anyhow::{Context, Result, ensure};
use ort::{session::Session, value::Tensor};
use rand::{SeedableRng, rngs::StdRng};
use rand_distr::{Distribution, StandardNormal};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::{f32::consts::TAU, path::Path, sync::Arc};

pub const BLOCK: usize = 16;
const HOP: usize = 160;
const N: usize = 640;
const STEP: usize = 12;
const BANDS: usize = 80;
const WIDTH: usize = 256;
const FADE: usize = 320;
const KEEP: usize = 192;

pub(crate) const VOICES: &[(&str, &str)] = &[
    ("af_heart", "Heart · US English"),
    ("af_bella", "Bella · US English"),
    ("af_kore", "Kore · US English"),
    ("af_nova", "Nova · US English"),
    ("af_sarah", "Sarah · US English"),
    ("af_sky", "Sky · US English"),
    ("bf_alice", "Alice · UK English"),
    ("bf_emma", "Emma · UK English"),
    ("bf_isabella", "Isabella · UK English"),
    ("am_michael", "Michael · US English · Male"),
    ("am_echo", "Echo · US English · Male"),
    ("am_fenrir", "Fenrir · US English · Male"),
    ("am_puck", "Puck · US English · Male"),
    ("bm_daniel", "Daniel · UK English · Male"),
    ("bm_george", "George · UK English · Male"),
    ("bm_lewis", "Lewis · UK English · Male"),
];

pub fn models(dir: &Path) -> Vec<rvc::Model> {
    // Discovery runs on the GUI thread. Leave full digest checks to the
    // installer, but never advertise an empty model or reference as usable.
    let populated = |path: &Path| path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0);
    if ![
        "speaker.onnx",
        "content_160ms.onnx",
        "dit_120ms.onnx",
        "vocoder.onnx",
    ]
    .iter()
    .all(|p| populated(&dir.join(p)))
    {
        return vec![];
    }
    VOICES
        .iter()
        .filter_map(|(id, label)| {
            let path = dir.join(format!("{id}.wav"));
            populated(&path).then(|| rvc::Model {
                natural: true,
                path,
                label: (*label).into(),
            })
        })
        .collect()
}

fn downsample(input: &[f32], filter: &mut LowPass) -> Vec<f32> {
    input
        .as_chunks::<3>()
        .0
        .iter()
        .map(|a| {
            filter.sample(a[0]);
            filter.sample(a[1]);
            filter.sample(a[2])
        })
        .collect()
}

fn reference(dir: &Path, path: &Path) -> Result<Vec<f32>> {
    let raw = crate::decode::load_clip_cancellable(path, &false.into())?;
    let audio = downsample(
        &raw[..raw.len().min(48000 * 8)],
        &mut LowPass::new(48000, 16000).unwrap(),
    );
    ensure!(audio.len() >= 16000, "Reference too short");
    let mut session = rvc::session(&dir.join("speaker.onnx"), false)?;
    let y = session.run(ort::inputs![Tensor::from_array(([1, audio.len()], audio))?])?;
    let v = y[0].try_extract_tensor::<f32>()?.1;
    ensure!(
        v.len() == WIDTH && v.iter().all(|a| a.is_finite()),
        "Bad voice embedding"
    );
    Ok(v.to_vec())
}

struct Features {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    weights: Vec<Vec<(usize, f32)>>,
}
impl Features {
    fn new() -> Self {
        let mel = |f: f32| (1. + f / 700.).ln();
        let mut weights = vec![vec![]; BANDS];
        for i in 0..256 {
            let pos = (mel(i as f32 * 31.25) - mel(20.)) * 81. / (mel(8000.) - mel(20.));
            for (j, band) in weights.iter_mut().enumerate() {
                let w = 1. - (pos - (j + 1) as f32).abs();
                if w > 0. {
                    band.push((i, w))
                }
            }
        }
        Self {
            fft: FftPlanner::new().plan_fft_forward(512),
            window: (0..400)
                .map(|i| (0.5 - 0.5 * (TAU * i as f32 / 399.).cos()).powf(0.85))
                .collect(),
            weights,
        }
    }
    fn extract(&self, x: &[f32]) -> Vec<f32> {
        let mut data = Vec::with_capacity(19 * BANDS);
        let mut spectrum = [Complex32::default(); 512];
        for frame in x.windows(400).step_by(HOP).take(19) {
            let mean = frame.iter().sum::<f32>() / 400.;
            let mut prev = frame[0] - mean;
            spectrum.fill(Complex32::default());
            for (i, &v) in frame.iter().enumerate() {
                let cur = v - mean;
                spectrum[i].re = (cur - 0.97 * prev) * 32768. * self.window[i];
                prev = cur;
            }
            self.fft.process(&mut spectrum);
            for band in &self.weights {
                let energy = band
                    .iter()
                    .map(|&(i, w)| spectrum[i].norm_sqr() * w)
                    .sum::<f32>();
                data.push(energy.max(f32::EPSILON).ln());
            }
        }
        data
    }
}

struct History {
    filter: LowPass,
    samples: Vec<f32>,
    attention: Vec<f32>,
    cnn: Vec<f32>,
    offset: i64,
    prev: Vec<f32>,
    cond: Vec<f32>,
    noise: Vec<f32>,
    keys: Vec<f32>,
    values: Vec<f32>,
    position: i64,
    mel: Vec<f32>,
    cursor: usize,
    tail: Vec<f32>,
    rng: StdRng,
}
impl Default for History {
    fn default() -> Self {
        Self {
            filter: LowPass::new(48000, 16000).unwrap(),
            samples: vec![0.; 5 * HOP + 80],
            attention: vec![0.; 6 * 4 * 8 * 128],
            cnn: vec![0.; 6 * 256 * 8],
            offset: 8,
            prev: vec![],
            cond: vec![],
            noise: vec![],
            keys: vec![],
            values: vec![],
            position: 0,
            mel: vec![],
            cursor: 0,
            tail: vec![0.; FADE],
            rng: StdRng::seed_from_u64(103),
        }
    }
}

fn graph(dir: &Path, name: &str) -> Result<Session> {
    // Materializing constant int8 weights once avoids repeating dequantization
    // on every integration step with the Windows ONNX Runtime build.
    let fast = dir.join(format!("{name}.static.onnx"));
    if fast.is_file() {
        rvc::session(&fast, false)
    } else {
        rvc::session(&dir.join(format!("{name}.onnx")), false)
    }
}
pub struct Natural {
    speaker: Vec<f32>,
    feature: Features,
    encoder: Session,
    flow: Session,
    vocoder: Session,
    inverse: Arc<dyn Fft<f32>>,
    h: History,
}
impl Natural {
    pub fn load(path: &Path) -> Result<Self> {
        rvc::init()?;
        let dir = rvc::root().join("MeanVC2");
        let speaker = reference(&dir, path).context("Voice reference")?;
        Ok(Self {
            speaker,
            feature: Features::new(),
            encoder: rvc::session(&dir.join("content_160ms.onnx"), false)?,
            flow: graph(&dir, "dit_120ms")?,
            vocoder: graph(&dir, "vocoder")?,
            inverse: FftPlanner::new().plan_fft_inverse(N),
            h: History::default(),
        })
    }
    pub fn reset(&mut self) {
        self.h = History::default()
    }
    fn encode(&mut self, block: &[f32]) -> Result<()> {
        let h = &mut self.h;
        h.samples.extend(downsample(block, &mut h.filter));
        let bank = self.feature.extract(&h.samples);
        h.samples.drain(..BLOCK * HOP);
        let result = self.encoder.run(ort::inputs![
            Tensor::from_array(([1, 19, BANDS], bank))?,
            Tensor::from_array(((), vec![h.offset]))?,
            Tensor::from_array(([6, 4, 8, 128], std::mem::take(&mut h.attention)))?,
            Tensor::from_array(([6, 1, 256, 8], std::mem::take(&mut h.cnn)))?
        ])?;
        h.attention = result[1].try_extract_tensor::<f32>()?.1.to_vec();
        h.cnn = result[2].try_extract_tensor::<f32>()?.1.to_vec();
        h.offset = (h.offset + 4).min(4900);
        let units = result[0].try_extract_tensor::<f32>()?.1;
        ensure!(units.len() == 4 * WIDTH, "Unexpected content features");
        // Interpolate continuously across encoder boundaries, carrying one feature.
        for next in units.as_chunks::<WIDTH>().0 {
            if h.prev.is_empty() {
                h.prev = next.to_vec();
            }
            for i in 0..4 {
                let mix = (i + 1) as f32 / 4.;
                h.cond
                    .extend(h.prev.iter().zip(next).map(|(&a, &b)| a + (b - a) * mix));
                for _ in 0..BANDS {
                    h.noise.push(StandardNormal.sample(&mut h.rng));
                }
            }
            h.prev.copy_from_slice(next);
        }
        Ok(())
    }
    fn generate(&mut self) -> Result<()> {
        let h = &mut self.h;
        // The flow predicts twelve frames with four future frames. Preserve their
        // initial noise and only commit the last integration step's attention.
        while h.cond.len() >= 16 * WIDTH {
            let mut x = h.noise[..16 * BANDS].to_vec();
            for step in 0..3 {
                let out = self.flow.run(ort::inputs![
                    Tensor::from_array(([1, 16, BANDS], x.clone()))?,
                    Tensor::from_array(([1], vec![(3 - step) as f32 / 3.]))?,
                    Tensor::from_array(([1], vec![(2 - step) as f32 / 3.]))?,
                    Tensor::from_array(([1, 16, WIDTH], h.cond[..16 * WIDTH].to_vec()))?,
                    Tensor::from_array(([1, WIDTH], self.speaker.clone()))?,
                    Tensor::from_array(((), vec![h.position]))?,
                    cache(&h.keys)?,
                    cache(&h.values)?
                ])?;
                let velocity = out[0].try_extract_tensor::<f32>()?.1;
                ensure!(velocity.len() == x.len(), "Unexpected flow output");
                for (v, d) in x.iter_mut().zip(velocity) {
                    *v -= d / 3.;
                }
                if step == 2 {
                    h.keys = trim_cache(out[1].try_extract_tensor::<f32>()?.1)?;
                    h.values = trim_cache(out[2].try_extract_tensor::<f32>()?.1)?;
                }
            }
            h.mel
                .extend(x[..STEP * BANDS].iter().map(|v| (v + 1.) * 0.5));
            h.noise.drain(..STEP * BANDS);
            h.cond.drain(..STEP * WIDTH);
            h.position += STEP as i64;
        }
        Ok(())
    }
    pub fn process(&mut self, block: &[f32]) -> Result<Vec<f32>> {
        ensure!(block.len() == BLOCK * FRAME, "Invalid speech block");
        self.encode(block)?;
        self.generate()?;
        let h = &mut self.h;
        let frames = h.mel.len() / BANDS;
        // One block of pre-roll. Keep three additional frames for the fade and ISTFT.
        if frames < STEP * 2 {
            return Ok(vec![]);
        }
        ensure!(frames >= h.cursor + BLOCK + 3, "Short vocoder context");
        let mut mel = vec![0.; frames * BANDS];
        for (t, row) in h.mel.as_chunks::<BANDS>().0.iter().enumerate() {
            for (j, &v) in row.iter().enumerate() {
                mel[j * frames + t] = v;
            }
        }
        let y = self
            .vocoder
            .run(ort::inputs![Tensor::from_array(([1, BANDS, frames], mel))?])?;
        let real = y[0].try_extract_tensor::<f32>()?.1;
        let imag = y[1].try_extract_tensor::<f32>()?.1;
        ensure!(
            real.len() == 321 * frames && imag.len() == real.len(),
            "Unexpected vocoder output"
        );
        let mut pcm = vec![0.; (BLOCK + 2) * HOP];
        let mut spec = [Complex32::default(); N];
        let start = h.cursor * HOP + N / 2;
        for t in h.cursor.saturating_sub(1)..(h.cursor + BLOCK + 4).min(frames) {
            for k in 0..=N / 2 {
                spec[k] = Complex32::new(real[k * frames + t], imag[k * frames + t]);
                if k != 0 && k != N / 2 {
                    spec[N - k] = spec[k].conj();
                }
            }
            self.inverse.process(&mut spec);
            for (i, v) in spec.iter().enumerate() {
                let p = t * HOP + i;
                if p >= start
                    && let Some(dst) = pcm.get_mut(p - start)
                {
                    let w = 0.5 - 0.5 * (TAU * i as f32 / N as f32).cos();
                    *dst += v.re * w / (N as f32 * 1.5);
                }
            }
        }
        ensure!(pcm.iter().all(|v| v.is_finite()), "Non-finite voice output");
        for (i, sample) in pcm.iter_mut().take(FADE).enumerate() {
            let w = 0.5 - 0.5 * (TAU * 0.5 * i as f32 / FADE as f32).cos();
            *sample = h.tail[i] * (1. - w) + *sample * w;
        }
        h.tail.copy_from_slice(&pcm[BLOCK * HOP..]);
        h.cursor += BLOCK;
        let discard = h.cursor.saturating_sub(32);
        h.mel.drain(..discard * BANDS);
        h.cursor -= discard;
        Ok((0..BLOCK * FRAME)
            .map(|i| {
                let p = i / 3;
                let s = crate::resample::hermite(
                    pcm[p.saturating_sub(1)],
                    pcm[p],
                    pcm[p + 1],
                    pcm[p + 2],
                    (i % 3) as f32 / 3.,
                );
                s.clamp(-1., 1.)
            })
            .collect())
    }
}
fn cache(data: &[f32]) -> Result<Tensor<f32>> {
    // The first step has a genuine zero-length time dimension.
    let a = ort_array::Array5::from_shape_vec((4, 1, 2, data.len() / 512, 64), data.to_vec())?;
    Ok(Tensor::from_array(a)?)
}
fn trim_cache(data: &[f32]) -> Result<Vec<f32>> {
    ensure!(
        !data.is_empty() && data.len().is_multiple_of(512),
        "Invalid attention cache"
    );
    let stride = data.len() / 8;
    Ok(data
        .chunks_exact(stride)
        .flat_map(|row| row[stride.saturating_sub(KEEP * 64)..].iter().copied())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires the locally installed Heart pack"]
    fn paced_stream() {
        use std::time::{Duration, Instant};
        let model = rvc::models().into_iter().find(|m| m.natural).unwrap();
        let stream = rvc::Stream::start(model, false, 0, false);
        let deadline = Instant::now() + Duration::from_secs(30);
        while !stream.status().ends_with(" ready") {
            assert!(
                Instant::now() < deadline && !stream.status().contains("unavailable"),
                "{}",
                stream.status()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let source = std::path::PathBuf::from(std::env::var_os("OPENMIC_RVC_TEST_WAV").unwrap());
        let input = crate::decode::load_clip(&source).unwrap();
        let mut speech = input.clone();
        speech.extend_from_slice(&input);
        speech.resize(speech.len() + 48000, 0.);
        let mut audio = vec![];
        let start = Instant::now();
        for (i, &chunk) in speech.as_chunks::<FRAME>().0.iter().enumerate() {
            let mut out = chunk;
            stream.process(&mut out, false);
            audio.extend_from_slice(&out);
            std::thread::sleep(
                (start + Duration::from_millis((i + 1) as u64 * 10))
                    .saturating_duration_since(Instant::now()),
            );
        }
        let onset = |x: &[f32]| x.iter().position(|s| s.abs() > 0.015).unwrap() / 48;
        eprintln!(
            "speech onset delay {} ms, {}",
            onset(&audio) as i64 - onset(&speech) as i64,
            stream.status()
        );
        assert!(audio[audio.len() - 10000..].iter().all(|v| *v == 0.));
        crate::record::export_pad(
            &source.with_file_name("Heart-stream.wav"),
            &source,
            &crate::dsp::Clip::new(0, Arc::new(audio), 1.),
        )
        .unwrap();
    }
    #[test]
    fn discover_installed_references_without_requiring_heart() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for file in [
            "speaker.onnx",
            "content_160ms.onnx",
            "dit_120ms.onnx",
            "vocoder.onnx",
            "af_nova.wav",
            "bf_emma.wav",
            "am_michael.wav",
            "bm_george.wav",
            "other.wav",
        ] {
            std::fs::write(dir.join(file), [1]).unwrap();
        }
        let found = models(dir);
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].path, dir.join("af_nova.wav"));
        assert_eq!(found[1].label, "Emma · UK English");
        assert_eq!(found[2].label, "Michael · US English · Male");
        assert_eq!(found[3].label, "George · UK English · Male");
        std::fs::write(dir.join("af_heart.wav"), []).unwrap();
        assert_eq!(models(dir), found);
        std::fs::write(dir.join("af_heart.wav"), [1]).unwrap();
        assert_eq!(models(dir)[0].path, dir.join("af_heart.wav"));
        std::fs::write(dir.join("speaker.onnx"), []).unwrap();
        assert!(models(dir).is_empty());
    }

    #[test]
    #[ignore = "requires the installed English voices and a speech test WAV"]
    fn render_voice_previews() {
        let source = std::path::PathBuf::from(std::env::var_os("OPENMIC_RVC_TEST_WAV").unwrap());
        let mut input = crate::decode::load_clip(&source).unwrap();
        input.resize(input.len() + BLOCK * FRAME * 3, 0.);
        let installed = models(&rvc::root().join("MeanVC2"));
        assert!(!installed.is_empty());
        let mut previous = vec![];
        for model in installed {
            let mut voice = Natural::load(&model.path).unwrap();
            let mut audio = vec![];
            for frame in input.as_chunks::<{ BLOCK * FRAME }>().0 {
                audio.extend(voice.process(frame).unwrap());
            }
            let level = audio.iter().map(|v| v * v).sum::<f32>() / audio.len() as f32;
            assert!(level.is_finite() && level > 1e-6);
            assert_ne!(audio, previous);
            let name = model.path.file_name().unwrap();
            let path = source.with_file_name("voice-previews").join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            eprintln!("{} RMS {:.4}", model.label, level.sqrt());
            crate::record::export_pad(
                &path,
                &source,
                &crate::dsp::Clip::new(0, Arc::new(audio.clone()), 1.),
            )
            .unwrap();
            previous = audio;
        }
    }

    #[test]
    fn keeps_recent_attention_per_head() {
        let data: Vec<f32> = (0..(KEEP + 12) * 512).map(|i| i as f32).collect();
        let out = trim_cache(&data).unwrap();
        assert_eq!(out.len(), KEEP * 512);
        for i in 0..8 {
            assert_eq!(out[i * KEEP * 64], data[i * (KEEP + 12) * 64 + 12 * 64]);
        }
    }
    #[test]
    #[ignore = "requires installed MeanVC2 and synthetic reference"]
    fn english_speech() {
        let mut voice = Natural::load(&rvc::root().join("MeanVC2/af_heart.wav")).unwrap();
        let source = std::path::PathBuf::from(std::env::var_os("OPENMIC_RVC_TEST_WAV").unwrap());
        let mut input = crate::decode::load_clip(&source).unwrap();
        input.resize(input.len() + BLOCK * FRAME * 4, 0.);
        let mut audio = vec![];
        let mut times = vec![];
        for (i, chunk) in input.as_chunks::<{ BLOCK * FRAME }>().0.iter().enumerate() {
            let start = std::time::Instant::now();
            let out = voice.process(chunk).unwrap();
            times.push(start.elapsed().as_millis());
            assert_eq!(out.len(), if i == 0 { 0 } else { BLOCK * FRAME });
            audio.extend(out);
        }
        eprintln!("processing ms {times:?}");
        assert!(audio.iter().any(|x| x.abs() > 0.01));
        crate::record::export_pad(
            &source.with_file_name("Heart-preview.wav"),
            &source,
            &crate::dsp::Clip::new(0, Arc::new(audio), 1.),
        )
        .unwrap();
        voice.reset();
        assert!(voice.process(&[0.; BLOCK * FRAME]).unwrap().is_empty());
    }
}
