//! Loudness: even out the voice, match soundboard clips, and keep the final
//! mix below full scale without cutting its peaks flat.

use super::{Biquad, FRAME, SR, db_to_gain};

/// Speech level "Keep my voice even" aims for, dBFS.
pub const LEVEL_TARGET_DB: f32 = -20.0;
pub const LEVEL_TARGET_RANGE: std::ops::RangeInclusive<f32> = -30.0..=-12.0;

/// How far speech can be raised or lowered.
const LEVEL_MAX_DB: f32 = 18.0;
/// Leave small differences alone, so ordinary emphasis survives.
const LEVEL_SLACK_DB: f32 = 1.0;
/// Fastest changes per 10 ms frame: down before a shout is over, up gently.
const LEVEL_DOWN_DB: f32 = 0.4;
const LEVEL_UP_DB: f32 = 0.12;
/// The level estimate follows louder syllables quickly and fades slowly, so
/// the gaps between syllables don't read as quiet speech.
const LEVEL_RISE: f32 = 0.2;
const LEVEL_FALL: f32 = 0.02;
/// Quieter frames say nothing about how loud the voice is.
const LEVEL_FLOOR: f32 = 1e-6; // -60 dBFS, mean square

/// Slow automatic gain for speech. The gain only moves while someone talks and
/// holds through pauses, so room noise never swells up between sentences.
#[derive(Default)]
pub struct Leveler {
    gain_db: f32,
    /// Smoothed mean square of recent speech; zero before any was heard.
    power: f32,
}

impl Leveler {
    /// Nothing to undo: the voice passes through untouched.
    pub fn is_neutral(&self) -> bool {
        self.gain_db == 0.0
    }

    /// Level one frame. Without a `target` the gain glides back to neutral.
    pub fn process(&mut self, frame: &mut [f32], target: Option<f32>, speaking: bool) {
        let from = self.gain_db;
        match target {
            Some(target) => {
                let power = mean_square(frame);
                if speaking && power > LEVEL_FLOOR {
                    let rate = if self.power == 0.0 {
                        1.0
                    } else if power > self.power {
                        LEVEL_RISE
                    } else {
                        LEVEL_FALL
                    };
                    self.power += (power - self.power) * rate;
                    let wanted = (target - power_db(self.power)).clamp(-LEVEL_MAX_DB, LEVEL_MAX_DB);
                    let error = wanted - from;
                    if error.abs() > LEVEL_SLACK_DB {
                        self.gain_db += error.clamp(-LEVEL_DOWN_DB, LEVEL_UP_DB);
                    }
                }
            }
            None => {
                self.power = 0.0;
                self.gain_db -= from.clamp(-LEVEL_DOWN_DB, LEVEL_DOWN_DB);
            }
        }
        let (from, to) = (db_to_gain(from), db_to_gain(self.gain_db));
        let step = (to - from) / frame.len() as f32;
        for (i, s) in frame.iter_mut().enumerate() {
            *s *= from + step * (i + 1) as f32;
        }
    }
}

/// How far the limiter looks ahead (2 ms), which is also the delay it adds.
const AHEAD: usize = SR as usize / 500;
/// Time constant for returning to full volume after a peak.
const LIMIT_RELEASE_SECONDS: f32 = 0.15;

/// Look-ahead peak limiter. Audio within full scale passes unchanged, just
/// later; louder peaks are turned down smoothly before they arrive.
pub struct Limiter {
    audio: [f32; AHEAD],
    /// The gain each waiting sample needs to stay within full scale.
    needed: [f32; AHEAD],
    /// Recent gains, averaged into a click-free ramp.
    recent: [f32; AHEAD],
    sum: f64,
    gain: f32,
    at: usize,
    /// Samples until the ramp is certainly over, so quiet audio is exact.
    active: usize,
    release: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            audio: [0.0; AHEAD],
            needed: [1.0; AHEAD],
            recent: [1.0; AHEAD],
            sum: AHEAD as f64,
            gain: 1.0,
            at: 0,
            active: 0,
            release: 1.0 - (-1.0 / (SR as f32 * LIMIT_RELEASE_SECONDS)).exp(),
        }
    }
}

impl Limiter {
    pub const DELAY: usize = AHEAD - 1;

    pub fn process(&mut self, frame: &mut [f32]) {
        for s in frame {
            let needed = 1.0 / s.abs().max(1.0);
            self.audio[self.at] = *s;
            self.needed[self.at] = needed;
            if needed < 1.0 {
                self.active = 2 * AHEAD;
            }
            let gain = if self.active == 0 {
                1.0
            } else {
                let lowest = self.needed.iter().copied().fold(1.0, f32::min);
                self.gain = (self.gain + (1.0 - self.gain) * self.release).min(lowest);
                // Close enough to be inaudible; f32 steps stall before 1.
                if self.gain > 0.999 {
                    self.gain = 1.0;
                    self.active -= 1;
                }
                self.sum += f64::from(self.gain - self.recent[self.at]);
                self.recent[self.at] = self.gain;
                if self.active == 0 {
                    self.sum = AHEAD as f64; // drop accumulated rounding
                }
                (self.sum / AHEAD as f64) as f32
            };
            self.at = (self.at + 1) % AHEAD;
            // The oldest sample: every averaged gain already accounts for it.
            *s = (self.audio[self.at] * gain).clamp(-1.0, 1.0);
        }
    }

    /// Limit a finished recording in place, without the look-ahead delay.
    pub fn process_recording(samples: &mut Vec<f32>) {
        let len = samples.len();
        samples.resize(len + Self::DELAY, 0.0);
        Self::default().process(samples);
        samples.drain(..Self::DELAY);
    }
}

/// Loudness clips are matched to, LUFS.
const CLIP_TARGET: f32 = -18.0;
const CLIP_MAX_BOOST_DB: f32 = 18.0;
const CLIP_MAX_CUT_DB: f32 = -24.0;
/// How far a boost may push brief peaks into the limiter.
const CLIP_PEAK_DB: f32 = 6.0;
const BLOCK: usize = SR as usize / 10;

/// A clip's loudness over time, measured once when it is decoded.
pub struct Loudness {
    /// Weighted mean square and plain peak of each 100 ms.
    blocks: Vec<(f32, f32)>,
}

impl Loudness {
    /// Measure `samples`, or `None` if `cancelled` says to stop.
    pub fn measure(samples: &[f32], cancelled: impl Fn() -> bool) -> Option<Self> {
        // The ITU-R BS.1770 "K" weighting at 48 kHz: how loud it sounds
        // rather than how much bass it holds.
        let mut shelf = Biquad {
            b: [1.535_124_9, -2.691_696_2, 1.198_392_8],
            a: [-1.690_659_3, 0.732_480_8],
            z: [0.0; 2],
        };
        let mut highpass = Biquad {
            b: [1.0, -2.0, 1.0],
            a: [-1.990_047_5, 0.990_072_25],
            z: [0.0; 2],
        };
        let mut weighted = [0.0; BLOCK];
        let mut blocks = Vec::with_capacity(samples.len().div_ceil(BLOCK));
        for block in samples.chunks(BLOCK) {
            if cancelled() {
                return None;
            }
            let weighted = &mut weighted[..block.len()];
            weighted.copy_from_slice(block);
            shelf.process(weighted);
            highpass.process(weighted);
            let peak = block.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
            blocks.push((mean_square(weighted), peak));
        }
        Some(Self { blocks })
    }

    /// The gain that brings the part from `start` to `end` seconds to the
    /// common loudness. Pauses and fades don't count; silence stays as it is.
    pub fn match_gain(&self, start: f32, end: Option<f32>) -> f32 {
        let at = |seconds: f32| (seconds.max(0.0) * SR as f32) as usize;
        let from = (at(start) / BLOCK).min(self.blocks.len());
        let to = end.map_or(self.blocks.len(), |end| {
            at(end).div_ceil(BLOCK).clamp(from, self.blocks.len())
        });
        let blocks = &self.blocks[from..to];
        let above = |floor: f32| {
            let (count, sum) = blocks
                .iter()
                .filter(|(power, _)| *power > floor)
                .fold((0, 0.0), |(n, sum), (power, _)| (n + 1, sum + power));
            (count > 0).then_some(sum / count as f32)
        };
        let Some(mean) = above(1e-7).and_then(|mean| above(mean * 0.1)) else {
            return 1.0;
        };
        let peak = blocks.iter().fold(0.0f32, |peak, block| peak.max(block.1));
        let headroom = (CLIP_PEAK_DB - power_db(peak * peak)).max(0.0);
        let wanted = CLIP_TARGET - (power_db(mean) - 0.691);
        db_to_gain(wanted.clamp(CLIP_MAX_CUT_DB, CLIP_MAX_BOOST_DB.min(headroom)))
    }
}

/// Opens and closes the microphone for push-to-talk and push-to-mute while the
/// voice chain keeps running, so talking starts at once instead of after the
/// noise remover and speech gate have warmed up again.
pub struct PushGate {
    /// One bit per frame, newest lowest: was the microphone silenced?
    history: u32,
    gain: f32,
}

impl PushGate {
    pub fn new(silenced: bool) -> Self {
        Self {
            history: if silenced { u32::MAX } else { 0 },
            gain: if silenced { 0.0 } else { 1.0 },
        }
    }

    /// `delay` is how many frames ago the audio in `frame` was captured, so
    /// nothing said before the press or after the release gets through.
    pub fn process(&mut self, frame: &mut [f32; FRAME], silenced: bool, delay: usize) {
        self.history = self.history << 1 | u32::from(silenced);
        // Close a frame early, so the fade is over before anything captured
        // after the release arrives.
        let closed = (self.history >> delay | self.history >> delay.saturating_sub(1)) & 1 == 1;
        let to = if closed { 0.0 } else { 1.0 };
        let from = std::mem::replace(&mut self.gain, to);
        if (from, to) == (1.0, 1.0) {
            return;
        }
        let step = (to - from) / FRAME as f32;
        for (i, s) in frame.iter_mut().enumerate() {
            *s *= from + step * (i + 1) as f32;
        }
    }
}

fn mean_square(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32
}

fn power_db(power: f32) -> f32 {
    10.0 * power.max(1e-12).log10()
}

#[cfg(test)]
mod tests;
