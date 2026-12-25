//! Speech denoisers: RNNoise (light, also our voice detector) and DeepFilterNet 3.

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError, TrySendError};

use crate::dsp::effects::EffectChain;
use crate::dsp::loudness::{Leveler, Limiter, PushGate};
use crate::dsp::{FRAME, HIGHPASS_HZ, HighPass, Model, Params, VoiceGate, apply_processing};

/// What the cleaner is actually running, for the GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelState {
    Rnnoise = 0,
    DeepFilterLoading = 1,
    DeepFilter = 2,
    DeepFilterFailed = 3,
    Deferred = 4,
}

/// Cleaned mono samples and the model state that produced the preview.
pub type ProcessedRecording = (Vec<f32>, ModelState);

impl ModelState {
    pub fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::DeepFilterLoading,
            2 => Self::DeepFilter,
            3 => Self::DeepFilterFailed,
            4 => Self::Deferred,
            _ => Self::Rnnoise,
        }
    }
}

/// RNNoise's output lags its input by two frames (measured: 958 samples,
/// the rest is its internal high-pass); the dry blend must lag equally or
/// partial strength comb-filters the voice.
const RNNOISE_DELAY_FRAMES: usize = 2;

/// RNNoise reports high voice probability for its first few frames while its
/// state settles, which would open the voice gate at every stream start.
const VAD_WARMUP_FRAMES: u32 = 20; // 200 ms

/// The full voice chain for one 10 ms frame:
/// input gain -> high-pass -> RNNoise (always: it is the voice detector)
/// -> DeepFilterNet when selected -> blend/level gate/output gain -> voice gate
/// -> voice leveling -> push-to-talk -> voice effects. Soundboard mixing and
/// peak limiting happen separately in the engine.
pub struct Cleaner {
    effects: EffectChain,
    rnn: rnn::Denoiser,
    deep: Option<DeepFilterWorker>,
    deep_failed: bool,
    deep_timeout: Duration,
    highpass: HighPass,
    dry_history: [[f32; FRAME]; RNNOISE_DELAY_FRAMES],
    level_gate: f32,
    voice_gate: VoiceGate,
    leveler: Leveler,
    push_gate: PushGate,
    was_muted: bool,
    frames_seen: u32,
    last_mode: Option<(bool, bool, Model)>,
}

impl Cleaner {
    pub fn new() -> Self {
        Self {
            effects: EffectChain::new(),
            rnn: rnn::Denoiser::new(),
            deep: None,
            deep_failed: false,
            deep_timeout: DEEP_FRAME_TIMEOUT,
            highpass: HighPass::new(HIGHPASS_HZ),
            dry_history: [[0.0; FRAME]; RNNOISE_DELAY_FRAMES],
            level_gate: 1.0,
            voice_gate: VoiceGate::default(),
            leveler: Leveler::default(),
            push_gate: PushGate::new(false),
            was_muted: false,
            frames_seen: 0,
            last_mode: None,
        }
    }

    /// Current (voice gate, level gate) gains, for the scope.
    pub fn gate_gains(&self, p: &Params) -> (f32, f32) {
        let voice = if p.voice_gate && !p.bypass {
            self.voice_gate.gain()
        } else {
            1.0
        };
        (voice, self.level_gate)
    }

    pub fn state(&self, p: &Params) -> ModelState {
        match p.model {
            Model::Rnnoise => ModelState::Rnnoise,
            Model::DeepFilter if self.deep.as_ref().is_some_and(|d| d.ready) => {
                ModelState::DeepFilter
            }
            Model::DeepFilter if self.deep_failed => ModelState::DeepFilterFailed,
            Model::DeepFilter if p.resting() || p.bypass => ModelState::Deferred,
            Model::DeepFilter => ModelState::DeepFilterLoading,
        }
    }

    /// Returns the processed frame and the voice probability.
    pub fn process(&mut self, mic: &[f32; FRAME], p: &Params) -> ([f32; FRAME], f32) {
        // A delayed frame belongs to the mode in which it was captured.
        // Reset on an edge only. Keep monitoring voice probability while muted.
        let mode = (p.resting(), p.bypass, p.model);
        let previous = self.last_mode.replace(mode);
        if previous != Some(mode) || p.mute && !self.was_muted {
            // The Mute button also cuts echoes; push-to-talk lets them ring out.
            self.effects.reset();
            self.push_gate = PushGate::new(p.silenced());
        }
        self.was_muted = p.mute;
        if previous.is_some_and(|previous| previous != mode) {
            self.highpass = HighPass::new(p.highpass_hz);
            self.dry_history.fill([0.0; FRAME]);
            self.level_gate = 1.0;
            self.voice_gate.reset();
            self.rnn.reset();
            self.frames_seen = 0;
            // The worker owns both recurrent state and pending replies. Disconnect
            // it without waiting on the audio thread. RNNoise covers the new load.
            if p.resting() || p.bypass || p.model != Model::DeepFilter {
                self.deep = None;
            }
        }
        let mut dry: [f32; FRAME] =
            std::array::from_fn(|i| (mic[i] * p.input_gain).clamp(-1.0, 1.0));
        if p.highpass {
            self.highpass.set_cutoff(p.highpass_hz);
            self.highpass.process(&mut dry);
        }

        // RNNoise operates on int16-scaled samples, on its own copy.
        let mut rnn_out = [0.0f32; FRAME];
        for (dst, &src) in rnn_out.iter_mut().zip(&dry) {
            *dst = src * 32768.0;
        }
        let prob = self.rnn.process_frame(&mut rnn_out);
        const INV_I16_SCALE: f32 = 1.0 / 32768.0;
        for s in &mut rnn_out {
            *s *= INV_I16_SCALE;
        }
        let rnn_dry = self.dry_history[0];
        self.dry_history.rotate_left(1);
        self.dry_history[RNNOISE_DELAY_FRAMES - 1] = dry;

        // Skip DeepFilterNet inference while bypassed or muted: its output
        // would be discarded, while RNNoise stays active for live VAD feedback.
        let deep_out = if p.model == Model::DeepFilter && !p.bypass && !p.resting() {
            self.deep_filter(&dry, p.strength)
        } else {
            None
        };

        // Leveling aims for a fixed loudness, so the output gain comes after it.
        let leveling = !p.bypass && (p.level_target_db.is_some() || !self.leveler.is_neutral());
        let output_gain = p.output_gain;
        let p = &Params {
            output_gain: if leveling { 1.0 } else { output_gain },
            ..*p
        };
        let delay = match &deep_out {
            Some(_) => DEEP_DELAY_FRAMES,
            None if p.bypass => 0,
            None => RNNOISE_DELAY_FRAMES,
        };
        let mut z = match deep_out {
            // DeepFilterNet applies strength itself (time-aligned); the dry
            // input is only used by bypass and the level gate.
            Some(wet) => apply_processing(
                &dry,
                &wet,
                &Params {
                    strength: 1.0,
                    ..*p
                },
                &mut self.level_gate,
            ),
            None if p.bypass => apply_processing(&dry, &rnn_out, p, &mut self.level_gate),
            None => apply_processing(&rnn_dry, &rnn_out, p, &mut self.level_gate),
        };
        if self.frames_seen < VAD_WARMUP_FRAMES {
            self.frames_seen += 1;
        }
        if p.voice_gate && !p.bypass {
            let gate_prob = if self.frames_seen < VAD_WARMUP_FRAMES {
                0.0
            } else {
                prob
            };
            self.voice_gate
                .process(&mut z, gate_prob, p.voice_threshold);
        } else {
            self.voice_gate.reset();
        }
        if leveling {
            let speaking = self.frames_seen == VAD_WARMUP_FRAMES
                && prob >= p.speech_threshold()
                && self.level_gate > 0.5;
            self.leveler.process(&mut z, p.level_target_db, speaking);
            for s in &mut z {
                *s *= output_gain;
            }
        }
        self.push_gate.process(&mut z, p.silenced(), delay);
        if !p.resting() && !p.bypass {
            self.effects.process(&mut z, p.effects);
        }
        (z, prob)
    }

    /// Run DeepFilterNet on its worker, starting it on first use. `None`
    /// (use RNNoise) while it loads, if it failed, or if a frame is late.
    fn deep_filter(&mut self, dry: &[f32; FRAME], strength: f32) -> Option<[f32; FRAME]> {
        if self.deep_failed {
            return None;
        }
        let deep = match &mut self.deep {
            Some(deep) => deep,
            None => match DeepFilterWorker::spawn() {
                Ok(worker) => self.deep.insert(worker),
                Err(_) => {
                    self.deep_failed = true;
                    return None;
                }
            },
        };
        match deep.process(dry, strength, self.deep_timeout) {
            Ok(out) => out,
            Err(_) => {
                self.deep = None;
                self.deep_failed = true;
                None
            }
        }
    }

    /// For processing a recording rather than a live stream: wait for
    /// DeepFilterNet to load, and never skip its frames, so the result is
    /// what the model produces. Returns whether DeepFilterNet is ready.
    pub fn prepare_offline(&mut self) -> bool {
        self.deep_timeout = Duration::from_secs(10);
        let p = Params::default();
        while self.state(&p) == ModelState::DeepFilterLoading {
            self.deep_filter(&[0.0; FRAME], 1.0);
            std::thread::sleep(Duration::from_millis(5));
        }
        self.state(&p) == ModelState::DeepFilter
    }

    /// [`Self::prepare_offline`], requiring DeepFilterNet.
    #[cfg(test)]
    pub fn wait_for_deep_filter(&mut self) {
        assert!(self.prepare_offline(), "DeepFilterNet failed to load");
    }

    /// Run a whole recording (mono, DSP rate) through the chain with `p`,
    /// retaining the actual model state so a fallback preview can be labeled.
    pub fn process_recording(samples: &[f32], p: &Params) -> ProcessedRecording {
        let mut cleaner = Self::new();
        if p.model == Model::DeepFilter {
            cleaner.prepare_offline();
        }
        let mut out = Vec::with_capacity(samples.len() + FRAME);
        for chunk in samples.chunks(FRAME) {
            let mut frame = [0.0; FRAME];
            frame[..chunk.len()].copy_from_slice(chunk);
            out.extend_from_slice(&cleaner.process(&frame, p).0);
        }
        out.truncate(samples.len());
        Limiter::process_recording(&mut out);
        (out, cleaner.state(p))
    }
}

/// FFI to the vendored xiph RNNoise compiled by build.rs.
/// Frames are 480 int16-scaled f32 samples at 48 kHz; processing is in place.
pub mod rnn {
    use std::os::raw::c_float;

    #[repr(C)]
    pub struct DenoiseState {
        _opaque: [u8; 0],
    }

    unsafe extern "C" {
        fn rnnoise_create(model: *const std::ffi::c_void) -> *mut DenoiseState;
        fn rnnoise_init(st: *mut DenoiseState, model: *const std::ffi::c_void) -> i32;
        fn rnnoise_destroy(st: *mut DenoiseState);
        fn rnnoise_process_frame(
            st: *mut DenoiseState,
            out: *mut c_float,
            input: *const c_float,
        ) -> c_float;
    }

    pub struct Denoiser {
        st: *mut DenoiseState,
    }

    // The C state is only touched from the dedicated DSP thread, but the
    // handle must cross into it once at startup.
    unsafe impl Send for Denoiser {}

    impl Denoiser {
        pub fn new() -> Self {
            // NULL model = the library's built-in trained weights.
            unsafe {
                Self {
                    st: rnnoise_create(std::ptr::null()),
                }
            }
        }

        pub fn reset(&mut self) {
            // SAFETY: st is exclusively owned and initialized with the same built-in model.
            let ret = unsafe { rnnoise_init(self.st, std::ptr::null()) };
            assert_eq!(ret, 0, "could not reset RNNoise");
        }

        /// Process `frame` in place; returns voice probability.
        pub fn process_frame(&mut self, frame: &mut [f32]) -> f32 {
            unsafe { rnnoise_process_frame(self.st, frame.as_mut_ptr(), frame.as_ptr()) }
        }
    }

    impl Drop for Denoiser {
        fn drop(&mut self) {
            if !self.st.is_null() {
                unsafe { rnnoise_destroy(self.st) }
            }
        }
    }
}

/// DeepFilterNet treats quiet input as silence: speech averaging below about
/// -55 dBFS came out ~45 dB down, while RNNoise kept it. The model therefore
/// sees the voice normalised towards this level, and the same gain is taken
/// back off its output, so what Discord hears keeps the real level.
const DEEP_TARGET_DB: f32 = -25.0;
/// At most this much boost (room noise between words must not be blown up
/// into something the model mistakes for speech).
const DEEP_MAX_BOOST_DB: f32 = 30.0;
/// Gain slew per 10 ms frame: raise slowly (no pumping between words),
/// lower fast when a loud voice arrives after a quiet stretch. The level
/// estimate itself sinks 6 dB/s, so after a loud burst quiet speech is
/// boosted again within a few seconds.
const DEEP_GAIN_UP_DB: f32 = 0.2;
const DEEP_GAIN_DOWN_DB: f32 = 3.0;
/// DeepFilterNet's output lags its input by exactly three frames.
const DEEP_DELAY_FRAMES: usize = 3;

/// DeepFilterNet 3 (embedded model, pure-Rust tract runtime) on 10 ms frames.
pub struct DeepFilter {
    model: df::tract::DfTract,
    strength: f32,
    /// Peak-following estimate of the voice level, dBFS.
    level_db: f32,
    gain_db: f32,
    /// Linear gains applied to the last frames, oldest first, so the output
    /// is undone with the gain its input actually had.
    applied: [f32; DEEP_DELAY_FRAMES],
}

impl DeepFilter {
    /// Build the model. Slow (graph optimisation), so call off the audio thread.
    pub fn new() -> Result<Self> {
        // The library skips stages on frames it judges clean (local SNR above
        // 20 dB skips deep filtering, above 30 dB skips everything). The
        // gains-only path comes out ~10 dB quiet, so a voice in a fairly quiet
        // room kept ducking; always run both stages. Frames below -15 dB SNR
        // are still zeroed (as the upstream realtime plugin API does).
        let runtime = df::tract::RuntimeParams::default_with_ch(1)
            .with_thresholds(-15.0, 1000.0, 1000.0)
            .with_mask_reduce(df::tract::ReduceMask::MAX);
        let model = df::tract::DfTract::new(df::tract::DfParams::default(), &runtime)
            .map_err(|e| anyhow!("load DeepFilterNet: {e:#}"))?;
        if model.hop_size != FRAME || model.sr != crate::dsp::SR as usize {
            return Err(anyhow!(
                "DeepFilterNet model is {} Hz / {} hop, expected 48 kHz / {FRAME}",
                model.sr,
                model.hop_size
            ));
        }
        Ok(Self {
            model,
            strength: 1.0,
            // Start fully boosted: a quiet voice is right from the first word,
            // and a loud one pulls the gain down within a few frames.
            level_db: DEEP_TARGET_DB - DEEP_MAX_BOOST_DB,
            gain_db: DEEP_MAX_BOOST_DB,
            applied: [crate::dsp::db_to_gain(DEEP_MAX_BOOST_DB); DEEP_DELAY_FRAMES],
        })
    }

    /// Map the 0..1 reduction strength to DeepFilterNet's attenuation limit,
    /// which blends in the time-aligned noisy signal internally. Same noise
    /// floor as a dry/wet mix: 50% -> 6 dB, 90% -> 20 dB, 100% -> unlimited.
    pub fn set_strength(&mut self, strength: f32) {
        if strength == self.strength {
            return;
        }
        self.strength = strength;
        let limit_db = if strength >= 0.99999 {
            100.0
        } else {
            (-20.0 * (1.0 - strength).log10()).clamp(0.01, 100.0)
        };
        self.model.set_atten_lim(limit_db);
    }

    /// Enhance one frame of [-1, 1] samples.
    pub fn process(&mut self, input: &[f32; FRAME], out: &mut [f32; FRAME]) -> Result<()> {
        let mean_square = input.iter().map(|s| s * s).sum::<f32>() / FRAME as f32;
        let frame_db = 10.0 * mean_square.max(1e-12).log10();
        // Follow voice peaks quickly, let the estimate sink 6 dB/s in pauses.
        self.level_db = if frame_db > self.level_db {
            self.level_db + (frame_db - self.level_db) * 0.3
        } else {
            (self.level_db - 0.06).max(-100.0)
        };
        let target = (DEEP_TARGET_DB - self.level_db).clamp(0.0, DEEP_MAX_BOOST_DB);
        self.gain_db += (target - self.gain_db).clamp(-DEEP_GAIN_DOWN_DB, DEEP_GAIN_UP_DB);
        let gain = crate::dsp::db_to_gain(self.gain_db);

        let boosted = input.map(|s| s * gain);
        let noisy = ndarray::ArrayView2::from_shape((1, FRAME), &boosted[..])?;
        let enh = ndarray::ArrayViewMut2::from_shape((1, FRAME), &mut out[..])?;
        self.model
            .process(noisy, enh)
            .map_err(|e| anyhow!("DeepFilterNet: {e:#}"))?;

        let undo = 1.0 / self.applied[0];
        self.applied.rotate_left(1);
        self.applied[DEEP_DELAY_FRAMES - 1] = gain;
        for s in out.iter_mut() {
            *s *= undo;
        }
        Ok(())
    }
}

/// How long the audio thread waits for a DeepFilterNet frame (~0.2 ms of
/// work) before covering that frame with RNNoise.
const DEEP_FRAME_TIMEOUT: Duration = Duration::from_millis(6);

// Frames travel by value: boxing them would allocate on the audio path.
#[allow(clippy::large_enum_variant)]
enum DeepReply {
    Ready,
    Frame(u64, [f32; FRAME]),
    Failed(String),
}

/// DeepFilterNet on its own thread: the tract runtime is `Rc`-based, so the
/// model must be built and run on a single thread, and the slow build must
/// stay off the audio thread.
struct DeepFilterWorker {
    requests: Sender<(u64, [f32; FRAME], f32)>,
    replies: Receiver<DeepReply>,
    seq: u64,
    ready: bool,
}

impl DeepFilterWorker {
    fn spawn() -> Result<Self> {
        let (requests, request_rx) = crossbeam_channel::bounded::<(u64, [f32; FRAME], f32)>(4);
        let (reply_tx, replies) = crossbeam_channel::bounded(8);
        std::thread::Builder::new()
            .name("openmic-deepfilter".into())
            .spawn(move || {
                let mut deep = match DeepFilter::new() {
                    Ok(deep) => deep,
                    Err(e) => {
                        let _ = reply_tx.send(DeepReply::Failed(format!("{e:#}")));
                        return;
                    }
                };
                if reply_tx.send(DeepReply::Ready).is_err() {
                    return;
                }
                // Exits when the cleaner (request sender) is dropped.
                for (seq, frame, strength) in request_rx {
                    deep.set_strength(strength);
                    let mut out = [0.0; FRAME];
                    let reply = match deep.process(&frame, &mut out) {
                        Ok(()) => DeepReply::Frame(seq, out),
                        Err(e) => DeepReply::Failed(format!("{e:#}")),
                    };
                    if reply_tx.send(reply).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            requests,
            replies,
            seq: 0,
            ready: false,
        })
    }

    /// `Ok(None)` while loading or when the frame is late; `Err` is fatal.
    fn process(
        &mut self,
        dry: &[f32; FRAME],
        strength: f32,
        timeout: Duration,
    ) -> Result<Option<[f32; FRAME]>, String> {
        if !self.ready {
            return match self.replies.try_recv() {
                Ok(DeepReply::Ready) => {
                    self.ready = true;
                    Ok(None)
                }
                Ok(DeepReply::Failed(e)) => Err(e),
                Ok(DeepReply::Frame(..)) | Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err("DeepFilterNet worker exited".into()),
            };
        }
        self.seq += 1;
        match self.requests.try_send((self.seq, *dry, strength)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => return Ok(None), // worker backed up; skip rather than block
            Err(TrySendError::Disconnected(_)) => return Err("DeepFilterNet worker exited".into()),
        }
        // One deadline per frame: stale replies must not renew the wait.
        let deadline = Instant::now() + timeout;
        loop {
            match self.replies.recv_deadline(deadline) {
                Ok(DeepReply::Frame(seq, out)) if seq == self.seq => return Ok(Some(out)),
                Ok(DeepReply::Frame(..)) | Ok(DeepReply::Ready) => continue, // stale late frame
                Ok(DeepReply::Failed(e)) => return Err(e),
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("DeepFilterNet worker exited".into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::SR;

    #[test]
    fn an_exited_deepfilter_worker_marks_the_rnnoise_fallback() {
        let (requests, request_rx) = crossbeam_channel::bounded(1);
        let (_reply_tx, replies) = crossbeam_channel::bounded(1);
        drop(request_rx);
        let mut cleaner = Cleaner::new();
        cleaner.deep = Some(DeepFilterWorker {
            requests,
            replies,
            seq: 0,
            ready: true,
        });

        assert!(cleaner.deep_filter(&[0.0; FRAME], 1.0).is_none());
        assert!(cleaner.deep_failed);
        assert!(cleaner.deep.is_none(), "discard the unusable worker");
        assert_eq!(
            cleaner.state(&Params {
                model: Model::DeepFilter,
                ..Params::default()
            }),
            ModelState::DeepFilterFailed
        );
        assert!(
            cleaner.deep_filter(&[0.0; FRAME], 1.0).is_none(),
            "keep fallback stable without spawning another worker"
        );
    }

    #[test]
    fn pause_edges_never_replay_delayed_mic_samples() {
        let tone = std::array::from_fn(|i| 0.25 * (std::f32::consts::TAU * i as f32 / 48.).sin());
        for model in [Model::Rnnoise, Model::DeepFilter] {
            for bypass in [false, true] {
                let mut c = Cleaner::new();
                let p = Params {
                    model,
                    strength: 0.7,
                    voice_gate: false,
                    ..Default::default()
                };
                if model == Model::DeepFilter {
                    c.wait_for_deep_filter();
                }
                for _ in 0..40 {
                    c.process(&tone, &p);
                }
                for _ in 0..10 {
                    let (frame, _) = c.process(
                        &tone,
                        &Params {
                            mute: !bypass,
                            bypass,
                            ..p
                        },
                    );
                    if !bypass {
                        assert_eq!(frame, [0.; FRAME]);
                    }
                }
                if model == Model::DeepFilter {
                    c.wait_for_deep_filter();
                }
                for _ in 0..8 {
                    let (frame, _) = c.process(&[0.; FRAME], &p);
                    assert!(
                        frame.iter().all(|x| x.abs() < 1e-6),
                        "{model:?} bypass={bypass}"
                    );
                }
            }
        }
    }

    #[test]
    fn paused_start_defers_loading() {
        for mute in [true, false] {
            let p = Params {
                mute,
                bypass: !mute,
                ..Params::default()
            };
            let mut c = Cleaner::new();
            c.process(&[0.; FRAME], &p);
            assert!(c.deep.is_none());
            assert_eq!(c.state(&p), ModelState::Deferred);
        }
    }

    #[test]
    fn bypass_and_mute_skip_deepfilter_inference() {
        let (requests, request_rx) = crossbeam_channel::bounded(2);
        let (_reply_tx, replies) = crossbeam_channel::bounded(2);
        let mut cleaner = Cleaner::new();
        cleaner.deep = Some(DeepFilterWorker {
            requests,
            replies,
            seq: 0,
            ready: true,
        });

        let (bypassed, _) = cleaner.process(
            &[0.25; FRAME],
            &Params {
                model: Model::DeepFilter,
                bypass: true,
                highpass: false,
                voice_gate: false,
                ..Params::default()
            },
        );
        assert!(bypassed.iter().all(|&s| (s - 0.25).abs() < 1e-6));
        assert!(
            request_rx.try_recv().is_err(),
            "bypass must not invoke DeepFilterNet"
        );

        let (muted, _) = cleaner.process(
            &[0.25; FRAME],
            &Params {
                model: Model::DeepFilter,
                mute: true,
                highpass: false,
                voice_gate: false,
                ..Params::default()
            },
        );
        assert!(muted.iter().all(|&s| s == 0.0));
        assert!(
            request_rx.try_recv().is_err(),
            "mute must not invoke DeepFilterNet"
        );
    }

    #[test]
    fn deepfilter_skips_stale_replies_and_accepts_the_current_frame() {
        let (requests, request_rx) = crossbeam_channel::bounded(1);
        let (reply_tx, replies) = crossbeam_channel::bounded(2);
        let mut worker = DeepFilterWorker {
            requests,
            replies,
            seq: 0,
            ready: true,
        };
        reply_tx.send(DeepReply::Frame(0, [0.1; FRAME])).unwrap();
        reply_tx.send(DeepReply::Frame(1, [0.5; FRAME])).unwrap();

        // A current reply already in the queue needs no waiting allowance.
        assert_eq!(
            worker.process(&[0.25; FRAME], 0.8, Duration::ZERO).unwrap(),
            Some([0.5; FRAME])
        );
        assert_eq!(request_rx.try_recv().unwrap(), (1, [0.25; FRAME], 0.8));

        reply_tx.send(DeepReply::Frame(1, [0.5; FRAME])).unwrap();
        reply_tx.send(DeepReply::Ready).unwrap();
        assert_eq!(
            worker.process(&[0.0; FRAME], 1.0, Duration::ZERO).unwrap(),
            None,
            "stale replies cannot substitute for the new frame or keep the caller waiting"
        );
        assert_eq!(request_rx.try_recv().unwrap().0, 2);
        assert!(
            worker.ready,
            "a missed deadline keeps the worker available for later frames"
        );
    }

    #[test]
    fn a_full_deepfilter_queue_is_temporary_backpressure() {
        let (requests, request_rx) = crossbeam_channel::bounded(1);
        let (_reply_tx, replies) = crossbeam_channel::bounded(1);
        requests.send((0, [0.0; FRAME], 1.0)).unwrap();
        let mut worker = DeepFilterWorker {
            requests,
            replies,
            seq: 0,
            ready: true,
        };

        assert!(matches!(
            worker.process(&[0.0; FRAME], 1.0, Duration::ZERO),
            Ok(None)
        ));
        assert!(worker.ready, "a busy worker remains usable");
        assert_eq!(
            request_rx.try_recv().unwrap().0,
            0,
            "keep the earlier queued frame when skipping the new one"
        );
    }

    // Deterministic xorshift RNG so the test needs no rand dependency.
    struct XorShift(u64);
    impl XorShift {
        fn next_uniform(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 ^= self.0 >> 43;
            ((self.0 >> 43) as f32 / (1u32 << 21) as f32) * 2.0 - 1.0
        }
    }

    fn run_frames(input: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut denoiser = rnn::Denoiser::new();
        let mut out = Vec::with_capacity(input.len());
        let mut probs = Vec::new();
        for chunk in input.as_chunks::<FRAME>().0 {
            let mut frame = [0.0f32; FRAME];
            frame.copy_from_slice(chunk);
            probs.push(denoiser.process_frame(&mut frame));
            out.extend_from_slice(&frame);
        }
        (out, probs)
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    // Regression: RNNoise used to denoise the dry buffer in place, so bypass
    // emitted clipped int16-scaled audio and the gate measured a signal ~90 dB
    // too hot and never closed.
    #[test]
    fn cleaner_keeps_dry_signal_for_bypass_and_gate() {
        let base = Params {
            model: Model::Rnnoise,
            highpass: false,
            voice_gate: false,
            ..Default::default()
        };
        let mut cleaner = Cleaner::new();
        let bypass = Params {
            bypass: true,
            ..base
        };
        let (out, _) = cleaner.process(&[0.1f32; FRAME], &bypass);
        assert!(
            out.iter().all(|&s| (s - 0.1).abs() < 1e-6),
            "bypass must pass mic through"
        );

        let gated = Params {
            gate_enabled: true,
            gate_threshold_db: -40.0,
            ..base
        };
        let quiet = [0.001f32; FRAME]; // -60 dBFS
        for _ in 0..40 {
            cleaner.process(&quiet, &gated);
        }
        assert!(
            cleaner.level_gate < 0.13,
            "gate should close on -60 dBFS input: {}",
            cleaner.level_gate
        );
    }

    // Ported from test_denoise.py: RNNoise crushes stationary noise and
    // raises speech probability on a tone. Inputs are int16-scaled like the
    // realtime path feeds them.
    #[test]
    fn denoiser_crushes_noise_and_flags_tone() {
        const SCALE: f32 = 32768.0;
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        let noise: Vec<f32> = (0..SR as usize * 2)
            .map(|_| rng.next_uniform() * 0.1 * SCALE)
            .collect();
        let (out, probs) = run_frames(&noise);
        let (rms_in, rms_out) = (rms(&noise), rms(&out));
        eprintln!("reduction {rms_in} -> {rms_out} ratio={}", rms_out / rms_in);
        for amp in [0.003f32, 0.01, 0.1] {
            let n: Vec<f32> = (0..SR as usize)
                .map(|_| rng.next_uniform() * amp * SCALE)
                .collect();
            let (o, _) = run_frames(&n);
            eprintln!("amp={amp} ratio={}", rms(&o) / rms(&n));
        }
        assert!(rms_out < rms_in * 0.3, "reduction {rms_in} -> {rms_out}");

        let tone: Vec<f32> = (0..SR as usize)
            .map(|i| {
                use std::f32::consts::PI;
                0.3 * SCALE * (2.0 * PI * 220.0 * i as f32 / SR as f32).sin()
            })
            .collect();
        let (_, tone_probs) = run_frames(&tone);
        let prob_tone = tone_probs.iter().cloned().fold(0.0f32, f32::max);
        let prob_noise = probs.last().unwrap();
        eprintln!("prob noise={prob_noise} tone={prob_tone}");
        // The current xiph model reads stationary noise as fairly speech-like,
        // but still separates a pure tone decisively.
        assert!(prob_tone > 0.9, "speech prob on tone: {prob_tone}");
        assert!(
            prob_tone > prob_noise * 1.5,
            "tone should read as more speech-like than noise"
        );
    }

    /// Non-periodic voiced-ish test signal: harmonics over a wandering pitch.
    fn wandering_voice(seconds: f32) -> Vec<f32> {
        use std::f32::consts::TAU;
        let n = (SR as f32 * seconds) as usize / FRAME * FRAME;
        let mut phase = 0.0f32;
        (0..n)
            .map(|i| {
                let t = i as f32 / SR as f32;
                let f0 = 140.0 + 60.0 * (t * 1.3).sin() + 25.0 * (t * 4.7).sin();
                phase += TAU * f0 / SR as f32;
                let env = 0.5 + 0.5 * (t * 3.1).sin().abs();
                0.15 * env
                    * (1..=8)
                        .map(|h| (phase * h as f32).sin() / h as f32)
                        .sum::<f32>()
            })
            .collect()
    }

    fn best_lag(input: &[f32], output: &[f32], max_lag: usize) -> usize {
        let corr = |lag: usize| -> f32 {
            (max_lag..input.len())
                .map(|i| input[i - lag] * output[i])
                .sum()
        };
        (0..max_lag)
            .max_by(|&a, &b| corr(a).total_cmp(&corr(b)))
            .unwrap()
    }

    fn db(x: f32) -> f32 {
        10.0 * x.max(1e-12).log10()
    }

    fn energy(x: &[f32]) -> f32 {
        x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32
    }

    /// Run the whole chain offline; returns output with the model delay removed.
    fn run_cleaner(mix: &[f32], p: &Params) -> Vec<f32> {
        let mut cleaner = Cleaner::new();
        let delay = if p.model == Model::DeepFilter {
            cleaner.wait_for_deep_filter();
            DEEP_DELAY_FRAMES
        } else {
            RNNOISE_DELAY_FRAMES
        };
        let mut out = Vec::with_capacity(mix.len());
        for chunk in mix.as_chunks::<FRAME>().0 {
            out.extend_from_slice(&cleaner.process(chunk, p).0);
        }
        out.drain(..delay * FRAME);
        out.extend(std::iter::repeat_n(0.0, delay * FRAME));
        out
    }

    #[test]
    fn model_delays_match_alignment_constants() {
        let voice = wandering_voice(0.6);
        let p = Params {
            highpass: false,
            voice_gate: false,
            ..Default::default()
        };
        for (model, frames) in [
            (Model::Rnnoise, RNNOISE_DELAY_FRAMES),
            (Model::DeepFilter, DEEP_DELAY_FRAMES),
        ] {
            // run_cleaner already removes the expected delay.
            let out = run_cleaner(&voice, &Params { model, ..p });
            let lag = best_lag(&voice, &out, 200);
            let lead = best_lag(&out, &voice, 200);
            assert!(
                lag.max(lead) < 40,
                "{model:?}: expected {frames} frames, off by +{lag}/-{lead}"
            );
        }
    }

    // Regression: with the library's default thresholds DeepFilterNet skipped
    // its deep-filter stage on frames above 20 dB local SNR, and that path
    // came out ~10 dB quiet, so a voice in a quiet room kept ducking (seen
    // on real speech with light fan noise: 279 of 630 frames dropped).
    #[test]
    fn deep_filter_runs_both_stages_whenever_it_hears_signal() {
        let deep = DeepFilter::new().unwrap();
        for lsnr in [-14.0, 0.0, 15.0, 25.0, 35.0, 60.0] {
            assert_eq!(
                deep.model.apply_stages(lsnr),
                (true, false, true),
                "lsnr {lsnr} dB must apply gains and deep filtering"
            );
        }
        // Only frames judged pure noise are zeroed.
        assert_eq!(deep.model.apply_stages(-20.0), (false, true, false));
    }

    // Regression: DeepFilterNet silenced quiet voices (speech averaging below
    // about -55 dBFS came out ~45 dB down; a Yeti at 0 dB gain sits there).
    #[test]
    fn deep_filter_keeps_quiet_voices() {
        // Real microphones always have a noise floor; keep it 30 dB under the voice.
        let mut rng = XorShift(3);
        let voice: Vec<f32> = wandering_voice(2.0)
            .iter()
            .map(|s| s + 0.003 * rng.next_uniform())
            .collect();
        let p = Params {
            highpass: false,
            voice_gate: false,
            ..Default::default()
        };
        let settled = SR as usize..voice.len() - SR as usize / 10;
        let change = |scale: f32| {
            let x: Vec<f32> = voice.iter().map(|s| s * scale).collect();
            let out = run_cleaner(&x, &p);
            db(energy(&out[settled.clone()])) - db(energy(&x[settled.clone()]))
        };
        let loud = change(1.0);
        // Down to -34 dB: a voice averaging about -55 dBFS, as quiet as real
        // setups get (a Yeti at 0 dB gain sits around -40 dBFS).
        for scale in [0.05, 0.02] {
            let quiet = change(scale);
            assert!(
                (quiet - loud).abs() < 3.0,
                "at {:.0} dB quieter the voice changed by {quiet:.1} dB vs {loud:.1} dB loud",
                -20.0 * scale.log10()
            );
        }
    }

    #[test]
    fn deep_filter_restores_original_levels_when_boost_changes() {
        let mut voice = wandering_voice(1.0);
        for (i, sample) in voice.iter_mut().enumerate() {
            *sample *= if i < SR as usize / 3 || i >= 2 * SR as usize / 3 {
                0.02
            } else {
                1.0
            };
        }
        // With reduction at zero, normalization must cancel itself even as
        // the voice jumps between quiet and loud. Compare aligned samples.
        let p = Params {
            strength: 0.0,
            highpass: false,
            voice_gate: false,
            ..Default::default()
        };
        let out = run_cleaner(&voice, &p);
        let end = voice.len() - DEEP_DELAY_FRAMES * FRAME;
        let error: Vec<f32> = voice[..end].iter().zip(&out).map(|(x, y)| x - y).collect();
        let relative_error = energy(&error) / energy(&voice[..end]);
        assert!(out.iter().all(|s| s.is_finite()));
        assert!(
            relative_error < 0.001,
            "gain compensation changed the signal: {relative_error}"
        );
    }

    #[test]
    fn voice_gate_mutes_clicks_but_passes_voice() {
        // Key clicks alone for a second, then voice.
        let mut rng = XorShift(11);
        let mut mix = vec![0.0f32; SR as usize];
        for start in (2_000..SR as usize - 288).step_by(7_000) {
            for k in 0..288 {
                mix[start + k] += 0.3 * rng.next_uniform() * (-(k as f32) / 60.0).exp();
            }
        }
        let voice = wandering_voice(1.0);
        mix.extend_from_slice(&voice);

        let out = run_cleaner(&mix, &Params::default());
        // The gate opens a few frames ahead of the (model-delayed) voice.
        let clicks = &out[..SR as usize - 5 * FRAME];
        assert!(
            clicks.iter().all(|&s| s == 0.0),
            "clicks leaked: {:.1} dB",
            db(energy(clicks))
        );
        // The gate itself must not cost the voice anything. (Level vs. the
        // input is the model's business, and this buzz is not real speech.)
        let ungated = run_cleaner(
            &mix,
            &Params {
                voice_gate: false,
                ..Default::default()
            },
        );
        let voiced = SR as usize + SR as usize / 5..mix.len();
        let kept = db(energy(&out[voiced.clone()])) - db(energy(&ungated[voiced]));
        assert!(kept > -0.5, "voice gate cost the voice {kept:.1} dB");
    }

    /// Speech with fan hiss, rumble and key clicks around and over it,
    /// padded with 1 s of noise. Returns (clean, mix).
    fn noisy_speech(
        speech: &[f32],
        hiss: f32,
        rumble: f32,
        click: f32,
        click_every: usize,
    ) -> (Vec<f32>, Vec<f32>) {
        let pad = SR as usize;
        let mut clean = vec![0.0f32; pad];
        clean.extend_from_slice(speech);
        clean.extend(std::iter::repeat_n(0.0, pad));
        clean.truncate(clean.len() / FRAME * FRAME);

        let mut rng = XorShift(0x2545_F491_4F6C_DD1D);
        let mut mix = clean.clone();
        for (i, s) in mix.iter_mut().enumerate() {
            let t = i as f32 / SR as f32;
            *s += hiss * rng.next_uniform();
            *s += rumble * (std::f32::consts::TAU * 35.0 * t).sin();
        }
        if click > 0.0 {
            // 6 ms decaying noise bursts at irregular intervals.
            let mut i = 0;
            while i < mix.len() {
                let amp = click * (1.0 + 0.66 * rng.next_uniform().abs());
                for k in 0..288.min(mix.len() - i) {
                    mix[i + k] += amp * rng.next_uniform() * (-(k as f32) / 60.0).exp();
                }
                i += click_every + ((rng.next_uniform() + 1.0) * click_every as f32 / 2.0) as usize;
            }
        }
        (clean, mix)
    }

    /// (residual in the noise-only pads dBFS, residual between words dBFS,
    /// speech-frame SDR dB). `clean` must carry the same high-pass as the
    /// output, or its phase shift scores as distortion.
    fn score(clean: &[f32], out: &[f32]) -> (f32, f32, f32) {
        let pad_frames = SR as usize / FRAME;
        let n = clean.len() / FRAME;
        let (mut pad, mut pad_n, mut gap, mut gap_n, mut sig, mut err) = (0.0, 0, 0.0, 0, 0.0, 0.0);
        for (i, (c, o)) in clean
            .as_chunks::<FRAME>()
            .0
            .iter()
            .zip(out.as_chunks::<FRAME>().0)
            .enumerate()
        {
            if i + 10 < pad_frames || i > n - pad_frames + 40 {
                pad += energy(o);
                pad_n += 1;
            } else if energy(c) < 1e-6 {
                gap += energy(o);
                gap_n += 1;
            } else {
                sig += c.iter().map(|s| s * s).sum::<f32>();
                err += c.iter().zip(o).map(|(c, o)| (c - o) * (c - o)).sum::<f32>();
            }
        }
        (
            db(pad / pad_n as f32),
            db(gap / gap_n.max(1) as f32),
            db(sig / err),
        )
    }

    /// Compare configurations on a real speech recording (any format
    /// symphonia reads; e.g. one made with Windows text-to-speech):
    /// OPENMIC_SPEECH_WAV=speech.wav cargo test --release evaluate -- --ignored --nocapture
    #[test]
    #[ignore = "needs OPENMIC_SPEECH_WAV"]
    fn evaluate_on_speech() {
        let path = std::env::var("OPENMIC_SPEECH_WAV").expect("set OPENMIC_SPEECH_WAV");
        let speech = crate::decode::load_clip(std::path::Path::new(&path)).unwrap();
        let peak = speech.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let speech: Vec<f32> = speech.iter().map(|s| s * 0.5 / peak).collect();

        let off = Params {
            highpass: false,
            voice_gate: false,
            ..Default::default()
        };
        let configs = [
            (
                "rnnoise",
                Params {
                    model: Model::Rnnoise,
                    ..off
                },
            ),
            (
                "rnnoise+hp+gate",
                Params {
                    model: Model::Rnnoise,
                    ..Default::default()
                },
            ),
            (
                "deepfilter",
                Params {
                    model: Model::DeepFilter,
                    ..off
                },
            ),
            ("deepfilter+hp+gate", Params::default()),
        ];
        eprintln!("silence / between words (dBFS) / speech SDR (dB, higher is better)");
        for (scene, hiss, rumble, click, every) in [
            ("fan hiss", 0.006, 0.0, 0.0, 4_800),
            ("loud fan", 0.03, 0.0, 0.0, 4_800),
            ("light typing", 0.006, 0.0, 0.04, 9_600),
            ("hard clicks + rumble", 0.006, 0.03, 0.15, 4_800),
        ] {
            let (clean, mix) = noisy_speech(&speech, hiss, rumble, click, every);
            let mut clean_hp = clean.clone();
            HighPass::new(HIGHPASS_HZ).process(&mut clean_hp);
            let (pad, gap, sdr) = score(&clean, &mix);
            eprintln!("\n{scene} (unprocessed {pad:.0} / {gap:.0} / {sdr:.1})");
            for (name, p) in configs {
                let out = run_cleaner(&mix, &p);
                let (pad, gap, sdr) = score(if p.highpass { &clean_hp } else { &clean }, &out);
                eprintln!("  {name:<20} {pad:>6.0} {gap:>6.0} {sdr:>6.1}");
            }
        }
    }
}
