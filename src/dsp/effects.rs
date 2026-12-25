//! Live, mono microphone effects. Delay storage is allocated once per cleaner.
use super::{Biquad, FRAME, SR, db_to_gain};
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Voice {
    #[default]
    Natural,
    Deep,
    Helium,
    Robot,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Filter {
    #[default]
    Flat,
    Warm,
    Bright,
    Radio,
    Telephone,
    Muffled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Space {
    #[default]
    Dry,
    Room,
    Echo,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceEffects {
    pub voice: Voice,
    pub filter: Filter,
    pub space: Space,
    pub mix: f32,
}

impl Default for VoiceEffects {
    fn default() -> Self {
        Self {
            voice: Voice::Natural,
            filter: Filter::Flat,
            space: Space::Dry,
            mix: 1.0,
        }
    }
}

impl VoiceEffects {
    pub fn bounded(self) -> Self {
        Self {
            mix: self.mix.clamp(0.0, 1.0),
            ..self
        }
    }

    pub fn active(self) -> bool {
        self.mix > 0.0
            && (self.voice != Voice::Natural
                || self.filter != Filter::Flat
                || self.space != Space::Dry)
    }
}

// The history cursor counts valid samples so resetting never needs to zero a
// large buffer on the processing thread. A tap of 1 reads the last input.
struct Delay {
    samples: Box<[f32]>,
    cursor: usize,
    valid: usize,
}

impl Delay {
    fn new(size: usize) -> Self {
        Self {
            samples: vec![0.0; size].into_boxed_slice(),
            cursor: 0,
            valid: 0,
        }
    }

    fn push(&mut self, sample: f32) {
        self.samples[self.cursor] = sample;
        self.cursor = (self.cursor + 1) % self.samples.len();
        self.valid = (self.valid + 1).min(self.samples.len());
    }

    fn tap(&self, delay: usize) -> f32 {
        if delay > self.valid {
            return 0.0;
        }
        let len = self.samples.len();
        self.samples[(self.cursor + len - delay) % len]
    }

    fn interpolated(&self, delay: f32) -> f32 {
        let i = delay as usize;
        let a = self.tap(i);
        a + (self.tap(i + 1) - a) * (delay - i as f32)
    }
}

impl Biquad {
    fn lowpass(hz: f32) -> Self {
        let w = TAU * hz / SR as f32;
        let alpha = w.sin() * FRAC_1_SQRT_2;
        let scale = 1.0 / (1.0 + alpha);
        let b = 0.5 * (1.0 - w.cos()) * scale;
        Self {
            b: [b, 2.0 * b, b],
            a: [-2.0 * w.cos() * scale, (1.0 - alpha) * scale],
            z: [0.0; 2],
        }
    }

    fn peak(hz: f32, gain_db: f32) -> Self {
        let w = TAU * hz / SR as f32;
        let gain = db_to_gain(gain_db * 0.5);
        let alpha = w.sin() / 1.6;
        let scale = 1.0 / (1.0 + alpha / gain);
        let a1 = -2.0 * w.cos() * scale;
        Self {
            b: [
                (1.0 + alpha * gain) * scale,
                a1,
                (1.0 - alpha * gain) * scale,
            ],
            a: [a1, (1.0 - alpha / gain) * scale],
            z: [0.0; 2],
        }
    }
}

impl Filter {
    fn stages(self) -> [Option<Biquad>; 2] {
        let band = |lo, hi| {
            [
                Some(Biquad::highpass(lo, FRAC_1_SQRT_2)),
                Some(Biquad::lowpass(hi)),
            ]
        };
        match self {
            Self::Flat => [None, None],
            Self::Warm => [Some(Biquad::peak(210., 4.)), Some(Biquad::peak(4300., -2.))],
            Self::Bright => [Some(Biquad::peak(270., -2.)), Some(Biquad::peak(3400., 4.))],
            Self::Radio => band(240., 4200.),
            Self::Telephone => band(500., 2800.),
            Self::Muffled => [Some(Biquad::lowpass(950.)), Some(Biquad::lowpass(1250.))],
        }
    }
}

const WINDOW: usize = SR as usize * 32 / 1000;
const ECHO: usize = SR as usize / 4;

pub struct EffectChain {
    current: VoiceEffects,
    stages: [Option<Biquad>; 2],
    pitch: Delay,
    phase: f32,
    space: Delay,
}

impl EffectChain {
    pub fn new() -> Self {
        Self {
            current: VoiceEffects::default(),
            stages: [None, None],
            pitch: Delay::new(WINDOW + 2),
            phase: 0.,
            space: Delay::new(ECHO),
        }
    }

    pub fn reset(&mut self) {
        self.current = VoiceEffects::default();
        self.stages = [None, None];
        self.pitch.valid = 0;
        self.space.valid = 0;
        self.phase = 0.;
    }

    pub fn process(&mut self, frame: &mut [f32; FRAME], settings: VoiceEffects) {
        let settings = settings.bounded();
        let was_active = self.current.active();
        let active = settings.active();
        if !was_active && !active {
            return;
        }
        let changed = was_active != active
            || self.current.voice != settings.voice
            || self.current.filter != settings.filter
            || self.current.space != settings.space;
        if changed {
            // Fade through the clean signal over a single frame. Mute and
            // bypass reset directly, without playing any part of the old tail.
            let (end, start) = frame.split_at_mut(FRAME / 2);
            if was_active {
                self.render(end, self.current.mix, 0.);
            }
            self.reset();
            if active {
                self.current = settings;
                self.stages = settings.filter.stages();
                self.render(start, 0., settings.mix);
            }
        } else {
            self.render(frame, self.current.mix, settings.mix);
            self.current = settings;
        }
    }

    fn render(&mut self, dry: &mut [f32], from: f32, to: f32) {
        let mut scratch = [0.; FRAME];
        let wet = &mut scratch[..dry.len()];
        wet.copy_from_slice(dry);
        match self.current.voice {
            Voice::Natural => {}
            Voice::Deep => self.shift(wet, 0.75),
            Voice::Helium => self.shift(wet, 1.5),
            Voice::Robot => {
                for x in wet.iter_mut() {
                    // Ring modulation only transforms the microphone signal.
                    *x *= 1.4 * (TAU * self.phase).sin();
                    self.phase = (self.phase + 82. / SR as f32).fract();
                }
            }
        }
        for stage in self.stages.iter_mut().flatten() {
            stage.process(wet);
        }
        let step = (to - from) / wet.len() as f32;
        for (index, (sample, &x)) in dry.iter_mut().zip(wet.iter()).enumerate() {
            let x = if self.current.filter == Filter::Radio {
                (2.4 * x).tanh() * 0.7
            } else {
                x
            };
            let y = match self.current.space {
                Space::Dry => x,
                Space::Echo => {
                    let delayed = self.space.tap(ECHO);
                    self.space.push(x + 0.32 * delayed);
                    x + 0.46 * delayed
                }
                Space::Room => {
                    // Uneven early reflections plus a diffusing feedback path.
                    let reflections = 0.40 * self.space.tap(823) + 0.32 * self.space.tap(1327)
                        - 0.28 * self.space.tap(1879)
                        + 0.24 * self.space.tap(2683);
                    self.space.push(x + 0.48 * reflections);
                    x + 0.53 * reflections
                }
            };
            let mix = from + step * (index + 1) as f32;
            *sample += (y - *sample) * mix;
        }
    }

    // Two moving read heads, half a window apart. Complementary raised
    // cosine windows hide each head's wrap without changing the frame rate.
    fn shift(&mut self, audio: &mut [f32], ratio: f32) {
        let step = (1. - ratio) / WINDOW as f32;
        for x in audio {
            self.pitch.push(*x);
            let head = |phase: f32| self.pitch.interpolated(1. + phase * WINDOW as f32);
            let weight = 0.5 - 0.5 * (TAU * self.phase).cos();
            *x = head(self.phase) * weight + head((self.phase + 0.5).fract()) * (1. - weight);
            self.phase = (self.phase + step).rem_euclid(1.);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::denoise::Cleaner;
    use crate::dsp::{Model, Params};

    fn probe(frequency: f32, settings: VoiceEffects) -> Vec<f32> {
        let mut chain = EffectChain::new();
        let mut samples = Vec::new();
        for n in 0..60 {
            let mut frame = std::array::from_fn(|i| {
                0.1 * (TAU * frequency * (n * FRAME + i) as f32 / SR as f32).sin()
            });
            chain.process(&mut frame, settings);
            if n >= 20 {
                samples.extend_from_slice(&frame);
            }
        }
        samples
    }

    #[test]
    fn pitch_changes_frequency_and_robot_modulates_only_input() {
        let measure = |voice| {
            probe(
                250.,
                VoiceEffects {
                    voice,
                    ..Default::default()
                },
            )
        };
        for (voice, expected) in [
            (Voice::Natural, 250.),
            (Voice::Deep, 187.5),
            (Voice::Helium, 375.),
        ] {
            let samples = measure(voice);
            let crossings = samples
                .windows(2)
                .filter(|w| w[0] <= 0. && w[1] > 0.)
                .count();
            let hz = crossings as f32 * SR as f32 / samples.len() as f32;
            assert!((hz - expected).abs() <= 3., "{voice:?} measured {hz} Hz");
        }
        let robot = measure(Voice::Robot);
        let strength = |hz: f32| {
            let mut re = 0.;
            let mut im = 0.;
            for (i, sample) in robot.iter().enumerate() {
                let phase = TAU * hz * i as f32 / SR as f32;
                re += phase.cos() * sample;
                im += phase.sin() * sample;
            }
            re.hypot(im) / robot.len() as f32
        };
        assert!(strength(168.) > 0.03 && strength(332.) > 0.03 && strength(250.) < 0.002);
    }

    #[test]
    fn tone_filters_shape_the_intended_bands() {
        let level = |filter, hz| {
            let audio = probe(
                hz,
                VoiceEffects {
                    filter,
                    ..Default::default()
                },
            );
            (audio.iter().map(|x| x * x).sum::<f32>() / audio.len() as f32).sqrt()
        };
        assert!(level(Filter::Warm, 210.) > level(Filter::Flat, 210.) * 1.4);
        assert!(level(Filter::Bright, 3400.) > level(Filter::Flat, 3400.) * 1.4);
        assert!(level(Filter::Muffled, 5000.) < level(Filter::Muffled, 300.) * 0.02);
        for filter in [Filter::Telephone, Filter::Radio] {
            let mid = level(filter, 1000.);
            assert!(level(filter, 80.) < mid * 0.15);
            assert!(level(filter, 11000.) < mid * 0.15);
        }
    }

    #[test]
    fn echoes_decay_and_dry_mix_discards_old_history() {
        let mut chain = EffectChain::new();
        let fx = VoiceEffects {
            space: Space::Echo,
            ..Default::default()
        };
        let silence = [0.; FRAME];
        chain.process(&mut [0.; FRAME], fx);
        let mut pulse = silence;
        pulse[0] = 1.;
        chain.process(&mut pulse, fx);
        for frame in 1..=50 {
            let mut data = silence;
            chain.process(&mut data, fx);
            match frame {
                25 => assert!((data[0] - 0.46).abs() < 1e-6),
                50 => assert!((data[0] - 0.46 * 0.32).abs() < 1e-6),
                _ => assert_eq!(data, silence),
            }
        }
        chain.process(&mut [0.; FRAME], VoiceEffects { mix: 0., ..fx });
        for _ in 0..30 {
            let mut data = silence;
            chain.process(&mut data, fx);
            assert_eq!(data, silence);
        }
    }

    #[test]
    fn neutral_processing_is_exact_and_every_combination_stays_within_the_limiters_reach() {
        let mut chain = EffectChain::new();
        let input = std::array::from_fn(|i| (i as f32 * 0.035).sin());
        let mut dry = input;
        chain.process(&mut dry, VoiceEffects::default());
        assert_eq!(dry, input);
        for voice in [Voice::Natural, Voice::Deep, Voice::Helium, Voice::Robot] {
            for filter in [
                Filter::Flat,
                Filter::Warm,
                Filter::Bright,
                Filter::Radio,
                Filter::Telephone,
                Filter::Muffled,
            ] {
                for space in [Space::Dry, Space::Room, Space::Echo] {
                    for _ in 0..32 {
                        let mut frame = input;
                        chain.process(
                            &mut frame,
                            VoiceEffects {
                                voice,
                                filter,
                                space,
                                mix: 1.,
                            },
                        );
                        // Full-scale input can build up a little; the final limiter
                        // brings that back under full scale.
                        assert!(frame.iter().all(|s| s.is_finite() && s.abs() <= 3.));
                    }
                }
            }
        }
    }

    #[test]
    fn muting_or_bypassing_prevents_buffered_speech_returning() {
        let live = Params {
            model: Model::Rnnoise,
            strength: 0.,
            highpass: false,
            voice_gate: false,
            effects: VoiceEffects {
                space: Space::Echo,
                ..Default::default()
            },
            ..Default::default()
        };
        for mode in [
            Params { mute: true, ..live },
            Params {
                bypass: true,
                ..live
            },
        ] {
            let mut cleaner = Cleaner::new();
            for _ in 0..10 {
                cleaner.process(&[0.2; FRAME], &live);
            }
            let (out, _) = cleaner.process(&[0.4; FRAME], &mode);
            assert_eq!(out, if mode.mute { [0.; FRAME] } else { [0.4; FRAME] });
            for _ in 0..40 {
                assert_eq!(cleaner.process(&[0.; FRAME], &live).0, [0.; FRAME]);
            }
        }
    }
}
