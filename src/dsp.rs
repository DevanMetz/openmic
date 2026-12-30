//! Frame DSP: parameter blending, gates, high-pass, soundboard mixing. Pure logic, no I/O.

use serde::{Deserialize, Serialize};

pub mod effects;
pub mod loudness;

pub const SR: u32 = 48_000;
pub const FRAME: usize = 480; // 10 ms at 48 kHz, the RNNoise frame size

/// Decibel limits shared by the voice controls and loaded DSP parameters.
pub const INPUT_GAIN_RANGE: std::ops::RangeInclusive<f32> = -12.0..=24.0;
pub const OUTPUT_GAIN_RANGE: std::ops::RangeInclusive<f32> = -24.0..=12.0;
pub const GATE_THRESHOLD_RANGE: std::ops::RangeInclusive<f32> = -80.0..=-20.0;

/// Which neural denoiser cleans the voice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    /// RNNoise: tiny and fast; handles steady noise (fans, hum).
    Rnnoise,
    /// DeepFilterNet 3: much stronger on transient noise (keys, clicks).
    #[default]
    DeepFilter,
}

/// Live per-frame controls shared between the GUI and the processing thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub effects: effects::VoiceEffects,
    pub model: Model,
    pub strength: f32,
    pub input_gain: f32,
    pub output_gain: f32,
    pub monitor_gain: f32,
    pub sound_gain: f32,
    pub clip_monitor_gain: f32,
    /// Lower clips while the microphone picks up speech.
    pub duck_clips: bool,
    /// Play clips at a similar loudness.
    pub match_clips: bool,
    /// Keep speech near this level, dBFS.
    pub level_target_db: Option<f32>,
    pub gate_enabled: bool,
    pub gate_threshold_db: f32,
    pub highpass: bool,
    pub highpass_hz: f32,
    pub voice_gate: bool,
    pub voice_threshold: f32,
    pub bypass: bool,
    pub mute: bool,
    /// A push-to-talk key is set, so a muted microphone stays ready to open.
    pub push_to_talk: bool,
    /// The push-to-talk key is down.
    pub talk_held: bool,
    /// The push-to-mute key is down.
    pub mute_held: bool,
    pub monitor_on: bool,
    pub monitor_clips: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            effects: effects::VoiceEffects::default(),
            model: Model::default(),
            strength: 1.0,
            input_gain: 1.0,
            output_gain: 1.0,
            monitor_gain: 1.0,
            sound_gain: 1.0,
            clip_monitor_gain: 1.0,
            duck_clips: false,
            match_clips: false,
            level_target_db: None,
            gate_enabled: false,
            gate_threshold_db: -50.0,
            highpass: true,
            highpass_hz: HIGHPASS_HZ,
            voice_gate: true,
            voice_threshold: VOICE_THRESHOLD,
            bypass: false,
            mute: false,
            push_to_talk: false,
            talk_held: false,
            mute_held: false,
            monitor_on: false,
            monitor_clips: false,
        }
    }
}

impl Params {
    /// Whether others can't hear the microphone right now.
    pub fn silenced(&self) -> bool {
        self.mute_held || (self.mute && !(self.push_to_talk && self.talk_held))
    }

    /// Voice probability that counts as speech: the voice gate's own threshold
    /// while it is on, so everything that reacts to speech agrees with it.
    pub fn speech_threshold(&self) -> f32 {
        if self.voice_gate && !self.bypass {
            self.voice_threshold
        } else {
            VOICE_THRESHOLD
        }
    }

    /// Muted with no key that could open the microphone at any moment, so the
    /// voice chain can rest.
    pub fn resting(&self) -> bool {
        self.mute && !self.push_to_talk
    }
}

pub fn db_to_gain(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// Gate release coefficient per 10 ms frame for a 150 ms release time.
pub fn gate_release() -> f32 {
    (-(FRAME as f32) / (SR as f32 * 0.15)).exp()
}

/// Process one frame: wet/dry blend, gate, output gain, mute.
///
/// `x` is the input-gained mic signal, `denoised` the RNNoise output.
/// `gate_gain` carries smoothing state across frames.
pub fn apply_processing(
    x: &[f32; FRAME],
    denoised: &[f32; FRAME],
    p: &Params,
    gate_gain: &mut f32,
) -> [f32; FRAME] {
    let mut z = if p.bypass {
        *gate_gain = 1.0;
        *x
    } else {
        let mut z = std::array::from_fn(|i| x[i] * (1.0 - p.strength) + denoised[i] * p.strength);
        if p.gate_enabled {
            let rms = (x.iter().map(|s| s * s).sum::<f32>() / FRAME as f32).sqrt();
            let level_db = 20.0 * rms.max(1e-6).log10();
            *gate_gain = if level_db >= p.gate_threshold_db {
                1.0
            } else {
                *gate_gain * gate_release()
            };
            for s in &mut z {
                *s *= *gate_gain;
            }
        } else {
            *gate_gain = 1.0;
        }
        z
    };
    for s in &mut z {
        *s *= p.output_gain;
    }
    if p.resting() {
        z.fill(0.0);
    }
    z
}

/// Default rumble/handling-noise cutoff; below the lowest fundamental of speech.
pub const HIGHPASS_HZ: f32 = 80.0;
/// Range the rumble cutoff can be dragged over.
pub const HIGHPASS_RANGE: std::ops::RangeInclusive<f32> = 40.0..=200.0;

/// Fourth-order Butterworth high-pass: two cascaded RBJ biquads
/// (transposed direct form II), 24 dB/octave so hum an octave below the
/// cutoff drops ~24 dB while the voice band is untouched.
pub struct HighPass {
    stages: [Biquad; 2],
    cutoff_hz: f32,
}

struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    fn highpass(cutoff_hz: f32, q: f32) -> Self {
        let w = std::f32::consts::TAU * cutoff_hz / SR as f32;
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let cos = w.cos();
        let b0 = (1.0 + cos) / 2.0 / a0;
        Self {
            b: [b0, -2.0 * b0, b0],
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    fn process(&mut self, frame: &mut [f32]) {
        let (b, a) = (self.b, self.a);
        for s in frame {
            let x = *s;
            let y = b[0] * x + self.z[0];
            self.z[0] = b[1] * x - a[0] * y + self.z[1];
            self.z[1] = b[2] * x - a[1] * y;
            *s = y;
        }
    }
}

impl HighPass {
    // Butterworth pole-pair Qs for order 4.
    const QS: [f32; 2] = [0.541_196, 1.306_563];

    pub fn new(cutoff_hz: f32) -> Self {
        Self {
            stages: Self::QS.map(|q| Biquad::highpass(cutoff_hz, q)),
            cutoff_hz,
        }
    }

    /// Retune without clearing the filter state, so dragging the cutoff
    /// while talking doesn't click.
    pub fn set_cutoff(&mut self, cutoff_hz: f32) {
        if cutoff_hz == self.cutoff_hz {
            return;
        }
        self.cutoff_hz = cutoff_hz;
        for (stage, q) in self.stages.iter_mut().zip(Self::QS) {
            let tuned = Biquad::highpass(cutoff_hz, q);
            stage.b = tuned.b;
            stage.a = tuned.a;
        }
    }

    pub fn process(&mut self, frame: &mut [f32]) {
        for stage in &mut self.stages {
            stage.process(frame);
        }
    }
}

/// Rumble filter gain at `freq_hz` for `cutoff_hz`, dB (4th-order
/// Butterworth magnitude).
#[cfg(test)]
fn highpass_response_db(freq_hz: f32, cutoff_hz: f32) -> f32 {
    -10.0 * (1.0 + (cutoff_hz / freq_hz).powi(8)).log10()
}

/// Default voice-probability threshold for the voice gate.
pub const VOICE_THRESHOLD: f32 = 0.6;
/// Keep the gate open this long after the last voiced frame so word endings
/// and short pauses survive (the denoisers' 20-30 ms delay also lands here).
const VOICE_HOLD_FRAMES: u32 = 30; // 300 ms
/// Open over 5 ms (click-free); the models' latency means the gate starts
/// opening before the voiced audio reaches it, so onsets are kept.
const VOICE_ATTACK_SAMPLES: f32 = 240.0;
/// Close with a 50 ms time constant, snapping to silence below -60 dB so
/// loud non-voice sounds are removed rather than just attenuated.
const VOICE_RELEASE_SECONDS: f32 = 0.05;
const VOICE_CLOSED_GAIN: f32 = 1e-3;

/// Gate driven by the model's voice probability instead of level: mutes
/// everything that is not speech (keys, clicks, breathing) however loud.
pub struct VoiceGate {
    gain: f32,
    hold: u32,
    release: f32,
}

impl Default for VoiceGate {
    /// Starts closed: nothing passes until the first voiced frame.
    fn default() -> Self {
        Self {
            gain: 0.0,
            hold: 0,
            release: (-1.0 / (SR as f32 * VOICE_RELEASE_SECONDS)).exp(),
        }
    }
}

impl VoiceGate {
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Back to closed, e.g. while bypassed.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn process(&mut self, frame: &mut [f32], prob: f32, threshold: f32) {
        if prob >= threshold {
            self.hold = VOICE_HOLD_FRAMES;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let open = self.hold > 0;
        for s in frame {
            self.gain = if open {
                (self.gain + 1.0 / VOICE_ATTACK_SAMPLES).min(1.0)
            } else if self.gain > VOICE_CLOSED_GAIN {
                self.gain * self.release
            } else {
                0.0
            };
            *s *= self.gain;
        }
    }
}

/// Clip gain while the user talks (-12 dB).
pub const DUCKED_GAIN: f32 = 0.25;
/// Stay lowered through pauses between words and short sentences.
pub const DUCK_HOLD_FRAMES: u32 = 50; // 500 ms
/// Converted speech leaves about half a second after it was detected.
pub const DUCK_HOLD_FRAMES_AI: u32 = 100; // 1 s
/// Full-range fade times: down before the first word ends, back up gently.
const DUCK_ATTACK_FRAMES: f32 = 8.0; // 80 ms
const DUCK_RELEASE_FRAMES: f32 = 50.0; // 500 ms

/// Clip gain across one frame, faded linearly so ducking never clicks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub from: f32,
    pub to: f32,
}

impl Fade {
    #[cfg(test)]
    pub const NONE: Self = Self { from: 1.0, to: 1.0 };

    fn at(self, i: usize, len: usize) -> f32 {
        self.from + (self.to - self.from) * i as f32 / len as f32
    }
}

/// Lowers the soundboard while the user talks.
pub struct Ducker {
    gain: f32,
    hold: u32,
}

impl Default for Ducker {
    fn default() -> Self {
        Self { gain: 1.0, hold: 0 }
    }
}

impl Ducker {
    /// Advance one frame. `talking` restarts the hold; with `enabled` off the
    /// clips fade back to full volume without waiting for it.
    pub fn next(&mut self, enabled: bool, talking: bool, hold_frames: u32) -> Fade {
        self.hold = match (enabled, talking) {
            (false, _) => 0,
            (true, true) => hold_frames,
            (true, false) => self.hold.saturating_sub(1),
        };
        let from = self.gain;
        let range = 1.0 - DUCKED_GAIN;
        self.gain = if self.hold > 0 {
            (from - range / DUCK_ATTACK_FRAMES).max(DUCKED_GAIN)
        } else {
            (from + range / DUCK_RELEASE_FRAMES).min(1.0)
        };
        Fade {
            from,
            to: self.gain,
        }
    }
}

/// Most clips that can sound at once; the oldest is cut to make room.
pub const MAX_VOICES: usize = 16;

/// One playing or paused soundboard clip and its playhead.
#[derive(Clone)]
pub struct Clip {
    /// Identifies the pad, so a pad restarts rather than stacking on itself.
    pub key: u64,
    samples: std::sync::Arc<Vec<f32>>,
    /// The selected part of the shared source audio.
    range: std::ops::Range<usize>,
    /// Position within the selected range, including while paused.
    pub pos: usize,
    pub paused: bool,
    pub looping: bool,
    /// The pad's own volume, on top of the soundboard volume.
    pub gain: f32,
    /// Brings the clip to the common loudness while clips are matched.
    pub match_gain: f32,
}

impl Clip {
    pub fn new(key: u64, samples: std::sync::Arc<Vec<f32>>, gain: f32) -> Self {
        let end = samples.len();
        Self {
            key,
            samples,
            range: 0..end,
            pos: 0,
            paused: false,
            looping: false,
            gain,
            match_gain: 1.0,
        }
    }

    /// Select trim points in seconds without copying the cached audio.
    pub fn with_trim(mut self, start: f32, end: Option<f32>) -> Self {
        let at = |seconds: f32| ((seconds.max(0.0) * SR as f32) as usize).min(self.samples.len());
        let from = at(start);
        self.range = from..end.map_or(self.samples.len(), at).max(from);
        self.pos = 0;
        self.paused = false;
        self
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples[self.range.clone()]
    }
}

/// Soundboard mixer state; voice-independent by design (mute silences only the mic).
#[derive(Default)]
pub struct Mixer {
    voices: Vec<Clip>,
}

/// A loaded clip's playback state, independent of later pad or file edits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipProgress {
    pub key: u64,
    /// Position within the selected audio, from 0 to 1.
    pub fraction: f32,
    pub paused: bool,
    /// Duration of the loaded selection in seconds.
    pub duration: f32,
}

impl Mixer {
    /// Keys of the clips currently sounding.
    #[cfg(test)]
    pub fn playing_keys(&self) -> Vec<u64> {
        self.voices
            .iter()
            .filter(|v| !v.paused)
            .map(|v| v.key)
            .collect()
    }

    /// Each loaded clip's progress, paused state, and selected duration.
    #[cfg(test)]
    pub fn progress(&self) -> Vec<ClipProgress> {
        let mut out = Vec::with_capacity(self.voices.len());
        self.progress_into(&mut out);
        out
    }

    /// Append each loaded clip's progress into `out` without allocating when
    /// `out` already has capacity (or no clips are active).
    pub fn progress_into(&self, out: &mut Vec<ClipProgress>) {
        out.extend(self.voices.iter().map(|v| ClipProgress {
            key: v.key,
            fraction: v.pos as f32 / v.samples().len().max(1) as f32,
            paused: v.paused,
            duration: v.samples().len() as f32 / SR as f32,
        }));
    }

    /// Start `clip`. With `overlap` it layers over other pads (the same pad
    /// restarts); without it, it replaces whatever was playing.
    pub fn play(&mut self, clip: Clip, overlap: bool) {
        if clip.samples().is_empty() {
            return;
        }
        if overlap {
            self.voices.retain(|v| v.key != clip.key);
            if self.voices.len() >= MAX_VOICES {
                self.voices.remove(0);
            }
        } else {
            self.voices.clear();
        }
        self.voices.push(clip);
    }

    /// Pause or resume a loaded clip without moving its playhead. Returns
    /// its new paused state, or None if it needs starting from the beginning.
    pub fn toggle_pause(&mut self, key: u64, overlap: bool) -> Option<bool> {
        let voice = self.voices.iter_mut().find(|v| v.key == key)?;
        voice.paused = !voice.paused;
        let paused = voice.paused;
        if !paused && !overlap {
            self.voices.retain(|v| v.key == key);
        }
        Some(paused)
    }

    pub fn stop(&mut self) {
        self.voices.clear();
    }

    /// Stop one pad's clip, leaving any others playing.
    pub fn stop_key(&mut self, key: u64) {
        self.voices.retain(|v| v.key != key);
    }

    pub fn set_looping(&mut self, key: u64, looping: bool) {
        if let Some(voice) = self.voices.iter_mut().find(|v| v.key == key) {
            voice.looping = looping;
        }
    }

    /// Change a playing pad's volume.
    pub fn set_gain(&mut self, key: u64, gain: f32) {
        for voice in self.voices.iter_mut().filter(|v| v.key == key) {
            voice.gain = gain;
        }
    }

    /// Mix the playing clips into `frame` in place, advancing/completing playback.
    #[cfg(test)]
    pub fn mix(&mut self, frame: &mut [f32], gain: f32) {
        self.mix_with_monitor(frame, None, gain, 1.0, Fade::NONE, false);
    }

    /// Advance clips once while optionally adding them to a separate monitor mix.
    pub fn mix_with_monitor(
        &mut self,
        frame: &mut [f32],
        mut monitor: Option<&mut [f32]>,
        gain: f32,
        clip_monitor_gain: f32,
        duck: Fade,
        match_clips: bool,
    ) {
        if self.voices.is_empty() {
            return;
        }
        let frame_len = frame.len();
        for clip in self.voices.iter_mut().filter(|v| !v.paused) {
            let g = gain * clip.gain * if match_clips { clip.match_gain } else { 1.0 };
            let mut offset = 0;
            // A trim can end anywhere in the output buffer, even multiple times.
            let len = clip.samples().len();
            while offset < frame.len() && clip.pos < len {
                let count = (len - clip.pos).min(frame.len() - offset);
                let samples = &clip.samples()[clip.pos..clip.pos + count];
                for (i, (s, src)) in (offset..).zip(frame[offset..].iter_mut().zip(samples)) {
                    *s += src * g * duck.at(i, frame_len);
                }
                if let Some(local) = monitor.as_deref_mut().and_then(|m| m.get_mut(offset..)) {
                    let local_gain = g * clip_monitor_gain;
                    for (i, (s, src)) in (offset..).zip(local.iter_mut().zip(samples)) {
                        *s += src * local_gain * duck.at(i, frame_len);
                    }
                }
                clip.pos += count;
                offset += count;
                if clip.looping && clip.pos == len {
                    clip.pos = 0;
                }
            }
        }
        self.voices.retain(|v| v.pos < v.samples().len());
    }

    /// Playing and paused clips with their playheads (route-switch handoff).
    pub fn take_remaining(&mut self) -> Vec<Clip> {
        std::mem::take(&mut self.voices)
    }

    /// Resume clips handed over by [`Self::take_remaining`].
    pub fn resume(&mut self, clips: Vec<Clip>) {
        self.voices = clips;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from test_controls.py: gate close/reopen, bypass, gain, mute.
    #[test]
    fn gate_closes_on_quiet_and_reopens_immediately() {
        let mut params = Params {
            strength: 1.0,
            gate_enabled: true,
            gate_threshold_db: -40.0,
            ..Default::default()
        };
        params.gate_enabled = true;
        let quiet = [0.001_f32; FRAME]; // -60 dBFS
        let clean = [0.25_f32; FRAME];
        let mut gate_gain = 1.0;
        let mut gated = [0.0; FRAME];
        for _ in 0..40 {
            gated = apply_processing(&quiet, &clean, &params, &mut gate_gain);
        }
        assert!(gate_gain < 0.13, "gate gain {gate_gain}");
        assert!(gated.iter().cloned().fold(0.0f32, f32::max) < 0.04);

        let loud = [0.1_f32; FRAME]; // -20 dBFS
        let reopened = apply_processing(&loud, &clean, &params, &mut gate_gain);
        assert_eq!(gate_gain, 1.0);
        assert!(
            reopened
                .iter()
                .zip(&clean)
                .all(|(a, b)| (a - b).abs() < 1e-6)
        );
    }

    #[test]
    fn bypass_keeps_dry_signal_and_applies_output_gain() {
        let params = Params {
            bypass: true,
            output_gain: 2.0,
            ..Default::default()
        };
        let loud = [0.1_f32; FRAME];
        let silence = [0.0; FRAME];
        let out = apply_processing(&loud, &silence, &params, &mut 1.0f32);
        assert!(out.iter().all(|&s| (s - 0.2).abs() < 1e-5));
    }

    #[test]
    fn mute_silences_frame() {
        let params = Params {
            mute: true,
            ..Default::default()
        };
        let ones = [1.0_f32; FRAME];
        assert!(
            apply_processing(&ones, &ones, &params, &mut 1.0f32)
                .iter()
                .all(|&s| s == 0.0)
        );
    }

    fn clip(key: u64, samples: Vec<f32>) -> Clip {
        Clip::new(key, std::sync::Arc::new(samples), 1.0)
    }

    #[test]
    fn trim_points_select_shared_audio_and_clamp_to_the_source() {
        let source = std::sync::Arc::new((0..SR).map(|i| i as f32).collect::<Vec<_>>());
        for (start, end, range) in [
            (0.0, None, 0..48_000),
            (0.25, Some(0.5), 12_000..24_000),
            (0.5, None, 24_000..48_000),
            (-2.0, Some(2.0), 0..48_000),
            (2.0, None, 48_000..48_000),
            (0.5, Some(0.25), 24_000..24_000),
            (0.0, Some(-1.0), 0..0),
            (f32::NAN, Some(f32::INFINITY), 0..48_000),
        ] {
            let clip = Clip::new(7, std::sync::Arc::clone(&source), 0.5).with_trim(start, end);
            assert_eq!(clip.samples(), &source[range.clone()]);
            assert_eq!(
                clip.samples().as_ptr(),
                source[range.clone()].as_ptr(),
                "even a trimmed clip shares its source buffer"
            );
            let mut mixer = Mixer::default();
            mixer.play(clip, false);
            assert_eq!(mixer.playing_keys().is_empty(), range.is_empty());
        }
        let empty = Clip::new(7, std::sync::Arc::new(Vec::new()), 1.0).with_trim(0.25, Some(0.5));
        assert!(empty.samples().is_empty());
    }

    #[test]
    fn trimmed_playback_preserves_boundaries_progress_and_paused_route_handoffs() {
        let mut samples = vec![0.9; 12_000];
        for level in [0.1, 0.2, 0.3, 0.4] {
            samples.extend(vec![level; 6_000]);
        }
        samples.extend(vec![-0.9; 12_000]);
        let source = std::sync::Arc::new(samples);
        let mut mixer = Mixer::default();
        mixer.play(
            Clip::new(7, std::sync::Arc::clone(&source), 0.5).with_trim(0.25, Some(0.75)),
            false,
        );
        let mut first = vec![0.0; 6_000];
        mixer.mix(&mut first, 1.0);
        assert_eq!(
            first,
            vec![0.05; 6_000],
            "skip the prefix and apply per-pad gain"
        );
        assert_eq!(
            mixer.progress(),
            [ClipProgress {
                key: 7,
                fraction: 0.25,
                paused: false,
                duration: 0.5
            }],
            "progress is relative to the selected duration"
        );
        mixer.toggle_pause(7, false);
        let mut routed = Mixer::default();
        routed.resume(mixer.take_remaining());
        assert_eq!(
            routed.progress(),
            [ClipProgress {
                key: 7,
                fraction: 0.25,
                paused: true,
                duration: 0.5
            }]
        );
        let mut paused = [0.01; 32];
        routed.mix(&mut paused, 1.0);
        assert_eq!(paused, [0.01; 32]);
        // The cache can release its copy while a playing clip keeps the source alive.
        drop(source);
        routed.toggle_pause(7, false);
        let mut rest = vec![0.0; 18_001];
        routed.mix(&mut rest, 1.0);
        assert_eq!(&rest[..6_000], &vec![0.1; 6_000]);
        assert_eq!(&rest[6_000..12_000], &vec![0.15; 6_000]);
        assert_eq!(&rest[12_000..18_000], &vec![0.2; 6_000]);
        assert_eq!(rest[18_000], 0.0, "do not leak audio past the trim end");
        assert!(routed.progress().is_empty());
    }

    #[test]
    fn local_clip_changes_preserve_transmission_and_monitored_voice() {
        let mut mixer = Mixer::default();
        mixer.play(clip(1, vec![0.5; 6]), false);
        for (level, expected) in [(1., 0.375), (0.25, 0.1875), (0., 0.125)] {
            let mut output = [0.125; 2];
            let mut headphones = output;
            mixer.mix_with_monitor(
                &mut output,
                Some(&mut headphones),
                0.5,
                level,
                Fade::NONE,
                false,
            );
            assert_eq!(output, [0.375; 2]);
            assert_eq!(headphones, [expected; 2]);
        }
        assert!(mixer.playing_keys().is_empty());
    }

    #[test]
    fn clips_monitor_independently_without_advancing_twice() {
        let mut mixer = Mixer::default();
        mixer.play(clip(1, vec![0.4; 4]), false);
        let mut output = [0.2; 2];
        let mut monitor = [0.0; 2];
        mixer.mix_with_monitor(&mut output, Some(&mut monitor), 0.5, 1.0, Fade::NONE, false);
        assert_eq!(output, [0.4; 2]);
        assert_eq!(monitor, [0.2; 2]);
        let mut output = [0.2; 2];
        let mut voice_monitor = [0.2; 2];
        mixer.mix_with_monitor(
            &mut output,
            Some(&mut voice_monitor),
            0.5,
            1.0,
            Fade::NONE,
            false,
        );
        assert_eq!(output, [0.4; 2]);
        assert_eq!(voice_monitor, [0.4; 2]);
        assert!(mixer.playing_keys().is_empty());
    }

    // Ported from test_soundboard.py mixing section.
    #[test]
    fn looping_trim_wraps_without_gaps_and_stops_at_the_next_end_when_disabled() {
        let mut mixer = Mixer::default();
        let mut clip = Clip::new(7, vec![0.9, 0.25, -0.5, 0.9].into(), 1.)
            .with_trim(1. / SR as f32, Some(3. / SR as f32));
        clip.looping = true;
        mixer.play(clip, false);
        let mut main = [0.; 5];
        let mut headphones = [0.; 5];
        mixer.mix_with_monitor(&mut main, Some(&mut headphones), 1., 0.5, Fade::NONE, false);
        assert_eq!(main, [0.25, -0.5, 0.25, -0.5, 0.25]);
        assert_eq!(headphones, main.map(|x| x * 0.5));
        assert_eq!(mixer.progress()[0].fraction, 0.5);
        let mut next = Mixer::default();
        next.resume(mixer.take_remaining());
        let mut boundary = [0.; 3];
        next.mix(&mut boundary, 1.);
        assert_eq!(boundary, [-0.5, 0.25, -0.5]);
        assert_eq!(next.progress()[0].fraction, 0.);
        next.set_looping(7, false);
        let mut tail = [0.; 3];
        next.mix(&mut tail, 1.);
        assert_eq!(tail, [0.25, -0.5, 0.]);
        assert!(next.progress().is_empty());
    }

    #[test]
    fn ducking_fades_clips_under_speech_holds_through_pauses_and_recovers() {
        let mut ducker = Ducker::default();
        let mut mixer = Mixer::default();
        let mut tone = Clip::new(9, vec![0.8; 7].into(), 1.0);
        tone.looping = true;
        mixer.play(tone, false);
        let mut last = 0.8;
        let mut frame = |fade: Fade| {
            let mut main = [0.0; FRAME];
            let mut headphones = [0.0; FRAME];
            mixer.mix_with_monitor(&mut main, Some(&mut headphones), 1.0, 0.5, fade, false);
            for (s, local) in main.iter().zip(&headphones) {
                assert!((s - last).abs() < 1e-3, "fades never click: {last} to {s}");
                assert!((local - s * 0.5).abs() < 1e-6);
                last = *s;
            }
            last
        };
        // Off or silent: untouched.
        assert_eq!(frame(ducker.next(false, true, 50)), 0.8);
        assert_eq!(frame(ducker.next(true, false, 50)), 0.8);
        for _ in 0..9 {
            frame(ducker.next(true, true, 50));
        }
        assert!((frame(ducker.next(true, true, 50)) - 0.2).abs() < 1e-6);
        // A pause shorter than the hold stays lowered.
        for _ in 0..49 {
            assert!((frame(ducker.next(true, false, 50)) - 0.2).abs() < 1e-6);
        }
        for _ in 0..60 {
            frame(ducker.next(true, false, 50));
        }
        assert_eq!(frame(ducker.next(true, false, 50)), 0.8);
        // Turning it off mid-sentence recovers without waiting for the hold.
        for _ in 0..10 {
            frame(ducker.next(true, true, 100));
        }
        let lowered = frame(ducker.next(true, true, 100));
        assert!(frame(ducker.next(false, true, 100)) > lowered);
    }

    #[test]
    fn mixer_plays_completes_and_outlives_mic_mute() {
        let mut mixer = Mixer::default();
        mixer.play(clip(1, vec![0.4; FRAME + 120]), false);
        let mut first = [0.0; FRAME];
        mixer.mix(&mut first, 0.5);
        assert!(first.iter().all(|&s| (s - 0.2).abs() < 1e-6));
        assert!(!mixer.playing_keys().is_empty());

        let mut second = [0.0; FRAME];
        mixer.mix(&mut second, 0.5);
        assert!(second[..120].iter().all(|&s| (s - 0.2).abs() < 1e-6));
        assert!(second[120..].iter().all(|&s| s == 0.0));
        assert!(mixer.playing_keys().is_empty());

        // Mute must not silence the soundboard.
        let params = Params {
            mute: true,
            ..Default::default()
        };
        let muted_mic = apply_processing(&[1.0; FRAME], &[1.0; FRAME], &params, &mut 1.0f32);
        mixer.play(clip(1, vec![0.25; FRAME]), false);
        let mut mixed = muted_mic;
        mixer.mix(&mut mixed, 0.5);
        assert!(mixed.iter().all(|&s| (s - 0.125).abs() < 1e-6));
        assert!(
            mixer.playing_keys().is_empty(),
            "a clip ends on its last sample"
        );
    }

    #[test]
    fn overlapping_pads_layer_and_the_same_pad_restarts() {
        let mut mixer = Mixer::default();
        mixer.play(clip(1, vec![0.1; FRAME * 4]), true);
        mixer.mix(&mut [0.0; FRAME], 1.0);
        mixer.play(
            Clip::new(2, std::sync::Arc::new(vec![0.2; FRAME * 4]), 0.5),
            true,
        );
        let mut frame = [0.0; FRAME];
        mixer.mix(&mut frame, 1.0);
        assert!(
            frame.iter().all(|&s| (s - 0.2).abs() < 1e-6),
            "0.1 + 0.2 * 0.5"
        );
        assert_eq!(mixer.playing_keys(), vec![1, 2]);

        mixer.play(clip(1, vec![0.1; FRAME * 4]), true);
        assert_eq!(
            mixer.playing_keys(),
            vec![2, 1],
            "pad 1 restarted, not doubled"
        );

        mixer.set_gain(2, 0.0);
        let mut frame = [0.0; FRAME];
        mixer.mix(&mut frame, 1.0);
        assert!(frame.iter().all(|&s| (s - 0.1).abs() < 1e-6));

        mixer.play(clip(3, vec![0.1; FRAME]), false);
        assert_eq!(
            mixer.playing_keys(),
            vec![3],
            "without overlap a pad replaces the rest"
        );
    }

    #[test]
    fn pausing_freezes_the_playhead_and_resumes_the_next_sample() {
        let samples = vec![0.1, 0.2, 0.3, 0.4];
        let mut mixer = Mixer::default();
        mixer.play(clip(1, samples.clone()), false);
        mixer.mix(&mut [0.0; 1], 1.0);
        assert_eq!(mixer.toggle_pause(1, false), Some(true));
        assert!(mixer.playing_keys().is_empty());
        let mut mic = [0.05; 8];
        mixer.mix(&mut mic, 1.0);
        assert_eq!(
            mic, [0.05; 8],
            "paused audio contributes nothing to the mic"
        );
        assert_eq!(
            mixer.progress(),
            [ClipProgress {
                key: 1,
                fraction: 0.25,
                paused: true,
                duration: 4.0 / SR as f32
            }],
            "the playhead stays put"
        );

        assert_eq!(mixer.toggle_pause(1, false), Some(false));
        let mut rest = [0.0; 3];
        mixer.mix(&mut rest, 1.0);
        assert_eq!(rest, [0.2, 0.3, 0.4], "resume does not replay the start");
        assert!(mixer.progress().is_empty());
        assert_eq!(
            mixer.toggle_pause(1, false),
            None,
            "a finished clip can start again"
        );

        mixer.play(clip(1, samples), false);
        assert_eq!(
            mixer.progress(),
            [ClipProgress {
                key: 1,
                fraction: 0.0,
                paused: false,
                duration: 4.0 / SR as f32
            }]
        );
        mixer.toggle_pause(1, false);
        mixer.stop();
        assert!(
            mixer.progress().is_empty(),
            "Stop clips also discards paused playheads"
        );
    }

    #[test]
    fn pausing_one_clip_leaves_other_clips_playing() {
        let mut mixer = Mixer::default();
        mixer.play(clip(1, vec![0.1; 8]), true);
        mixer.play(clip(2, vec![0.2; 8]), true);
        mixer.mix(&mut [0.0; 2], 1.0);
        mixer.toggle_pause(1, true);
        let mut frame = [0.0; 2];
        mixer.mix(&mut frame, 1.0);
        assert_eq!(frame, [0.2; 2]);
        assert_eq!(
            mixer.progress(),
            [
                ClipProgress {
                    key: 1,
                    fraction: 0.25,
                    paused: true,
                    duration: 8.0 / SR as f32
                },
                ClipProgress {
                    key: 2,
                    fraction: 0.5,
                    paused: false,
                    duration: 8.0 / SR as f32
                },
            ]
        );

        mixer.toggle_pause(1, true);
        assert_eq!(mixer.playing_keys(), [1, 2], "resuming respects overlap");
        mixer.toggle_pause(1, true);
        mixer.toggle_pause(1, false);
        assert_eq!(
            mixer.progress(),
            [ClipProgress {
                key: 1,
                fraction: 0.25,
                paused: false,
                duration: 8.0 / SR as f32
            }],
            "without overlap, resuming replaces other clips"
        );
        mixer.toggle_pause(1, false);
        mixer.stop_key(1);
        assert_eq!(
            mixer.toggle_pause(1, false),
            None,
            "removing a paused pad discards its playhead"
        );
    }

    #[test]
    fn overlap_caps_the_voice_count() {
        let mut mixer = Mixer::default();
        for key in 0..MAX_VOICES as u64 + 3 {
            mixer.play(clip(key, vec![0.0; FRAME]), true);
        }
        let keys = mixer.playing_keys();
        assert_eq!(keys.len(), MAX_VOICES);
        assert_eq!(keys[0], 3, "the oldest clips make room");
    }

    #[test]
    fn take_remaining_hands_off_playheads() {
        let mut mixer = Mixer::default();
        mixer.play(clip(7, (0..8).map(|i| i as f32 * 0.1).collect()), false);
        let mut frame = [0.0; 3];
        mixer.mix(&mut frame, 1.0);
        let handed = mixer.take_remaining();
        assert!(mixer.playing_keys().is_empty());
        assert_eq!(handed.len(), 1);
        assert_eq!((handed[0].key, handed[0].pos), (7, 3));

        let mut resumed = Mixer::default();
        resumed.resume(handed);
        let mut next = [0.0f32; 2];
        resumed.mix(&mut next, 1.0);
        assert!(
            (next[0] - 0.3).abs() < 1e-6 && (next[1] - 0.4).abs() < 1e-6,
            "{next:?}"
        );

        resumed.toggle_pause(7, false);
        let mut switched = Mixer::default();
        switched.resume(resumed.take_remaining());
        let mut silence = [0.0; 2];
        switched.mix(&mut silence, 1.0);
        assert_eq!(silence, [0.0; 2]);
        assert_eq!(
            switched.progress(),
            [ClipProgress {
                key: 7,
                fraction: 0.625,
                paused: true,
                duration: 8.0 / SR as f32
            }],
            "a route change preserves pause and position"
        );
        switched.toggle_pause(7, false);
        switched.mix(&mut silence, 1.0);
        assert!((silence[0] - 0.5).abs() < 1e-6 && (silence[1] - 0.6).abs() < 1e-6);
    }

    fn tone(freq: f32) -> Vec<f32> {
        (0..SR as usize)
            .map(|i| (std::f32::consts::TAU * freq * i as f32 / SR as f32).sin())
            .collect()
    }

    fn tail_peak(x: &[f32]) -> f32 {
        x[x.len() / 2..].iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn highpass_cuts_rumble_and_keeps_voice_band() {
        let mut rumble = tone(30.0);
        HighPass::new(HIGHPASS_HZ).process(&mut rumble);
        assert!(
            tail_peak(&rumble) < 0.03,
            "30 Hz peak {}",
            tail_peak(&rumble)
        );

        let mut voice = tone(300.0);
        HighPass::new(HIGHPASS_HZ).process(&mut voice);
        assert!(
            tail_peak(&voice) > 0.95,
            "300 Hz peak {}",
            tail_peak(&voice)
        );
    }

    #[test]
    fn highpass_response_matches_the_filter() {
        for (freq, cutoff) in [
            (30.0, 80.0),
            (50.0, 80.0),
            (80.0, 80.0),
            (150.0, 80.0),
            (150.0, 160.0),
        ] {
            let mut x = tone(freq);
            let mut hp = HighPass::new(HIGHPASS_HZ);
            hp.set_cutoff(cutoff); // retuning must give the same filter
            hp.process(&mut x);
            let measured = 20.0 * tail_peak(&x).log10();
            let predicted = highpass_response_db(freq, cutoff);
            assert!(
                (measured - predicted).abs() < 1.0,
                "{freq} Hz @ {cutoff} Hz: filter {measured:.1} dB vs curve {predicted:.1} dB"
            );
        }
    }

    #[test]
    fn voice_gate_holds_through_pauses_then_closes() {
        let mut gate = VoiceGate::default();
        let mut before_voice = [1.0f32; FRAME];
        gate.process(&mut before_voice, 0.1, VOICE_THRESHOLD);
        assert!(before_voice.iter().all(|&s| s == 0.0), "starts closed");

        let mut frame = [1.0f32; FRAME];
        gate.process(&mut frame, 0.9, VOICE_THRESHOLD);
        assert_eq!(gate.gain(), 1.0);

        // A 200 ms pause between words stays fully open.
        for _ in 0..20 {
            let mut frame = [1.0f32; FRAME];
            gate.process(&mut frame, 0.1, VOICE_THRESHOLD);
            assert_eq!(frame[FRAME - 1], 1.0);
        }
        // Past the hold, non-voice is muted however loud it is.
        for _ in 0..60 {
            gate.process(&mut [1.0f32; FRAME], 0.1, VOICE_THRESHOLD);
        }
        let mut loud_click = [1.0f32; FRAME];
        gate.process(&mut loud_click, 0.1, VOICE_THRESHOLD);
        assert!(loud_click.iter().all(|&s| s == 0.0), "gain {}", gate.gain());

        // Voice reopens it within one frame, without a click (ramped).
        let mut onset = [1.0f32; FRAME];
        gate.process(&mut onset, 0.9, VOICE_THRESHOLD);
        assert!(onset[0] > 0.0 && onset[0] < 0.01);
        assert_eq!(onset[FRAME - 1], 1.0);
    }
}
