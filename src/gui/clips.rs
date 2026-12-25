//! Shared, cancellable background loads for soundboard playback and trimming.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Context;
use crossbeam_channel::{Receiver, TryRecvError};
use eframe::egui::{self, Color32};

use super::{AMBER, App, CYAN, CachedClip, GREEN, MUTED, RED, clip_key, short};
use crate::config::Pad;
use crate::dsp::{self, Clip};
#[cfg(test)]
use crate::engine::Engine;

struct ClipRequest {
    path: PathBuf,
    play: bool,
}

#[derive(Default)]
pub(super) struct ClipLoads {
    /// The front request belongs to the running decoder unless it was cancelled.
    requests: VecDeque<ClipRequest>,
    job: Option<Receiver<anyhow::Result<CachedClip>>>,
    cancel: Arc<AtomicBool>,
}

impl ClipLoads {
    fn retain(&mut self, keep: impl Fn(&ClipRequest) -> bool) {
        if self.job.is_some()
            && !self.cancel.load(Ordering::Relaxed)
            && self.requests.front().is_some_and(|request| !keep(request))
        {
            self.cancel.store(true, Ordering::Relaxed);
        }
        self.requests.retain(keep);
    }
}

impl Drop for ClipLoads {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl CachedClip {
    pub(super) fn read(path: &Path, cancel: &AtomicBool) -> anyhow::Result<Self> {
        let metadata =
            std::fs::metadata(path).with_context(|| format!("read {}", path.display()))?;
        let samples = crate::decode::load_clip_cancellable(path, cancel)?;
        // Scanning long recordings for a waveform must also stay off the UI thread.
        let mut peaks = Vec::with_capacity(240);
        for chunk in samples.chunks(samples.len().div_ceil(240).max(1)) {
            anyhow::ensure!(!cancel.load(Ordering::Relaxed), "Clip load cancelled");
            peaks.push(
                chunk
                    .iter()
                    .fold(0.0f32, |peak, sample| peak.max(sample.abs())),
            );
        }
        let loudness =
            dsp::loudness::Loudness::measure(&samples, || cancel.load(Ordering::Relaxed))
                .context("Clip load cancelled")?;
        Ok(Self {
            samples: Arc::new(samples),
            loudness,
            peaks: Arc::new(peaks),
            bytes: metadata.len(),
            modified: metadata.modified().ok(),
            last_used: 0,
        })
    }

    /// The clip `pad` plays: its trim, volume, looping and matched loudness.
    fn playable(&self, pad: &Pad) -> Clip {
        let mut clip = Clip::new(clip_key(&pad.path), Arc::clone(&self.samples), pad.volume)
            .with_trim(pad.start, pad.end);
        clip.looping = pad.looping;
        clip.match_gain = self.loudness.match_gain(pad.start, pad.end);
        clip
    }

    /// A queued decode must still describe the file when the UI accepts it.
    pub(super) fn validate_source(&self, path: &Path) -> anyhow::Result<()> {
        let metadata =
            std::fs::metadata(path).with_context(|| format!("read {}", path.display()))?;
        anyhow::ensure!(
            self.bytes == metadata.len() && self.modified == metadata.modified().ok(),
            "Clip changed while loading; try again",
        );
        Ok(())
    }
}

impl App {
    pub(super) fn sync_clip_progress(&mut self) {
        if let Some(engine) = &self.engine {
            engine.clip_progress_into(&mut self.clip_progress_buf);
        } else {
            self.clip_progress_buf.clear();
        }
        self.playing.clear();
        self.pad_progress.clear();
        for clip in &self.clip_progress_buf {
            if !clip.paused {
                self.playing.push(clip.key);
            }
            self.pad_progress.insert(clip.key, *clip);
        }
        if self.pad_progress.is_empty()
            && (self.sound_status.0.starts_with("Playing")
                || self.sound_status.0.starts_with("Paused"))
        {
            self.sound_status = ("Ready".into(), Color32::WHITE);
        }
    }

    pub(super) fn cached_clip(&mut self, path: &Path) -> Option<&CachedClip> {
        let valid = self
            .clip_cache
            .get(path)
            .map(|cached| cached.validate_source(path).is_ok())?;
        if !valid {
            self.forget_clip(path);
            return None;
        }
        self.clip_cache_tick = self.clip_cache_tick.wrapping_add(1);
        let tick = self.clip_cache_tick;
        let cached = self.clip_cache.get_mut(path)?;
        cached.last_used = tick;
        Some(cached)
    }

    pub(super) fn trim_waveform(
        &mut self,
        path: &Path,
        ctx: &egui::Context,
    ) -> Option<(f32, Arc<Vec<f32>>)> {
        if self.trim_clip.as_deref() != Some(path) {
            self.close_trim_editor();
            self.trim_clip = Some(path.to_owned());
        }
        if let Some(clip) = self.cached_clip(path) {
            return Some((
                clip.samples.len() as f32 / dsp::SR as f32,
                Arc::clone(&clip.peaks),
            ));
        }
        if !self.clip_errors.contains_key(path) {
            self.queue_clip(path, false);
            self.poll_clip_loads(ctx);
        }
        None
    }

    pub(super) fn toggle_trim_preview(&mut self, index: usize) {
        if matches!(self.trim_preview.take(), Some(Ok(_))) {
            return;
        }
        let pad = &self.settings.sounds[index];
        let Some(cached) = self.clip_cache.get(&pad.path) else {
            return;
        };
        let mut gain = pad.volume * self.settings.sound_volume * self.settings.monitor_volume;
        if self.settings.match_clips {
            gain *= cached.loudness.match_gain(pad.start, pad.end);
        }
        let clip = Clip::new(clip_key(&pad.path), Arc::clone(&cached.samples), gain)
            .with_trim(pad.start, pad.end);
        self.trim_preview = Some(
            crate::playback::Player::play(&self.preview_output(), &self.settings.output, clip)
                .map_err(|error| format!("{error:#}")),
        );
    }

    pub(super) fn close_trim_editor(&mut self) {
        self.trim_clip = None;
        self.trim_preview = None;
        self.prune_clip_loads();
    }

    pub(super) fn cache_clip(&mut self, path: PathBuf, mut clip: CachedClip) {
        use crate::decode::MAX_CACHED_SAMPLES;
        if clip.samples.len() > MAX_CACHED_SAMPLES {
            return;
        }
        self.forget_clip(&path);
        // Keep the cache to about ten minutes of audio (~110 MB) via LRU eviction
        // instead of discarding every hot clip at once.
        let mut cached: usize = self
            .clip_cache
            .values()
            .map(|entry| entry.samples.len())
            .sum();
        while cached + clip.samples.len() > MAX_CACHED_SAMPLES && !self.clip_cache.is_empty() {
            let Some(oldest) = self
                .clip_cache
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(removed) = self.clip_cache.remove(&oldest) {
                cached = cached.saturating_sub(removed.samples.len());
            }
        }
        self.clip_cache_tick = self.clip_cache_tick.wrapping_add(1);
        clip.last_used = self.clip_cache_tick;
        self.clip_cache.insert(path, clip);
    }

    pub(super) fn forget_clip(&mut self, path: &Path) {
        if self.trim_clip.as_deref() == Some(path) {
            self.trim_preview = None;
        }
        self.clip_cache.remove(path);
        self.clip_errors.remove(path);
        self.pad_durations.forget(path);
    }

    pub(super) fn clip_loading(&self, path: &Path) -> bool {
        self.clip_loads
            .as_ref()
            .is_some_and(|pending| pending.requests.iter().any(|r| r.play && r.path == path))
    }

    pub(super) fn has_pending_playback(&self) -> bool {
        self.clip_loads
            .as_ref()
            .is_some_and(|pending| pending.requests.iter().any(|r| r.play))
    }

    fn queue_clip(&mut self, path: &Path, play: bool) {
        self.clip_errors.remove(path);
        let pending = self.clip_loads.get_or_insert_with(ClipLoads::default);
        if let Some(request) = pending.requests.iter_mut().find(|r| r.path == path) {
            request.play |= play;
        } else {
            pending.requests.push_back(ClipRequest {
                path: path.to_owned(),
                play,
            });
        }
    }

    /// Cancel unneeded work, but keep tracking its decoder until it finishes.
    fn prune_clip_loads(&mut self) {
        let Some(pending) = &mut self.clip_loads else {
            return;
        };
        pending.retain(|request| request.play || self.trim_clip.as_ref() == Some(&request.path));
        if pending.requests.is_empty() && pending.job.is_none() {
            self.clip_loads = None;
        }
    }

    pub(super) fn cancel_pending_playback(&mut self, except: Option<&Path>) {
        if let Some(pending) = &mut self.clip_loads {
            for request in &mut pending.requests {
                if Some(request.path.as_path()) != except {
                    request.play = false;
                }
            }
        }
        self.prune_clip_loads();
    }

    pub(super) fn cancel_clip_loading(&mut self, path: &Path) {
        if self.trim_clip.as_deref() == Some(path) {
            self.close_trim_editor();
        }
        if let Some(pending) = &mut self.clip_loads {
            pending.retain(|r| r.path != path);
        }
        self.prune_clip_loads();
    }

    fn cancel_pad_playback(&mut self, path: &Path) {
        if let Some(pending) = &mut self.clip_loads {
            for request in &mut pending.requests {
                if request.path == path {
                    request.play = false;
                }
            }
        }
        self.prune_clip_loads();
    }

    /// Cancel a pending load, stop a loop or pause/resume a one-shot.
    pub(super) fn toggle_clip(&mut self, index: usize, ctx: &egui::Context) {
        let Some(pad) = self.settings.sounds.get(index).cloned() else {
            return;
        };
        if self.clip_loading(&pad.path) {
            self.cancel_pad_playback(&pad.path);
            self.sound_status = (format!("Cancelled · {}", pad.display_name()), MUTED);
            return;
        }
        if pad.looping && self.playing.contains(&clip_key(&pad.path)) {
            self.stop_pad(&pad.path);
            return;
        }
        let paused = self.engine.as_ref().and_then(|engine| {
            engine.toggle_sound_pause(clip_key(&pad.path), self.settings.overlap_clips)
        });
        if let Some(paused) = paused {
            if !paused && !self.settings.overlap_clips {
                self.cancel_pending_playback(None);
            }
            let (label, color) = if paused {
                ("Paused", AMBER)
            } else {
                ("Playing", GREEN)
            };
            self.sound_status = (format!("{label} · {}", pad.display_name()), color);
            self.sync_clip_progress();
        } else {
            self.play_clip(index, ctx);
        }
    }

    pub(super) fn play_clip(&mut self, index: usize, ctx: &egui::Context) {
        let Some(pad) = self.settings.sounds.get(index).cloned() else {
            return;
        };
        if self.engine.is_none() {
            self.sound_status = ("Start OpenMic before playing a clip".into(), AMBER);
            return;
        }
        if !self.settings.overlap_clips {
            self.cancel_pending_playback(Some(&pad.path));
        }
        if self.clip_loading(&pad.path) {
            return; // repeated hotkeys reuse the same pending load
        }
        if let Some(clip) = self.cached_clip(&pad.path).map(|clip| clip.playable(&pad)) {
            self.play_decoded_clip(&pad, clip);
            return;
        }
        self.queue_clip(&pad.path, true);
        self.poll_clip_loads(ctx);
    }

    fn play_decoded_clip(&mut self, pad: &Pad, clip: Clip) {
        let Some(engine) = &self.engine else { return };
        if clip.samples().is_empty() {
            self.sound_status = (
                format!(
                    "No audio in the trim for {}. Right-click the pad to adjust it.",
                    pad.display_name()
                ),
                AMBER,
            );
            return;
        }
        engine.play_sound(clip, self.settings.overlap_clips);
        self.sound_status = (format!("Playing · {}", pad.display_name()), GREEN);
        self.sync_clip_progress();
    }

    fn clip_load_failed(&mut self, request: &ClipRequest, error: &anyhow::Error) {
        crate::logfile::error(format_args!(
            "could not load {}: {error:#}",
            request.path.display()
        ));
        let message = format!("{error:#}");
        if request.play {
            self.sound_status = (short(&message), RED);
        }
        self.clip_errors.insert(request.path.clone(), message);
    }

    pub(super) fn poll_clip_loads(&mut self, ctx: &egui::Context) {
        if self.engine.is_none() {
            self.cancel_pending_playback(None);
        }
        let Some(mut pending) = self.clip_loads.take() else {
            return;
        };
        let result = pending.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!(
                "Clip decoder stopped unexpectedly; try again"
            ))),
        });
        if let Some(result) = result {
            pending.job = None;
            if pending.cancel.load(Ordering::Relaxed) {
                // Its request was removed. Do not consume the next queued request
                // or let a late success/failure replace the current playback state.
                pending.cancel = Arc::default();
            } else {
                let request = pending
                    .requests
                    .pop_front()
                    .expect("a decoder has a clip request");
                let result = result.and_then(|clip| {
                    clip.validate_source(&request.path)?;
                    Ok(clip)
                });
                match result {
                    Ok(clip) => {
                        let pad = self
                            .settings
                            .sounds
                            .iter()
                            .find(|pad| request.play && pad.path == request.path)
                            .cloned();
                        let play = pad.map(|pad| (clip.playable(&pad), pad));
                        self.cache_clip(request.path.clone(), clip);
                        if let Some((clip, pad)) = play {
                            self.play_decoded_clip(&pad, clip);
                        }
                    }
                    Err(error) => self.clip_load_failed(&request, &error),
                }
            }
        }
        while pending.job.is_none()
            && let Some(request) = pending.requests.front()
        {
            let Some(pad) = self
                .settings
                .sounds
                .iter()
                .find(|pad| pad.path == request.path)
            else {
                pending.requests.pop_front();
                continue;
            };
            if request.play {
                self.sound_status = (format!("Loading · {}", pad.display_name()), CYAN);
            }
            let (done, job) = crossbeam_channel::bounded(1);
            let (cancel, wake) = (Arc::clone(&pending.cancel), ctx.clone());
            let path = request.path.clone();
            let spawned = std::thread::Builder::new()
                .name("openmic-clip-loader".into())
                .spawn(move || {
                    let _ = done.send(CachedClip::read(&path, &cancel));
                    wake.request_repaint();
                });
            match spawned {
                Ok(_) => pending.job = Some(job),
                Err(error) => {
                    let request = pending.requests.pop_front().unwrap();
                    self.clip_load_failed(
                        &request,
                        &anyhow::Error::new(error).context("Could not load clip"),
                    );
                }
            }
        }
        if pending.job.is_some() {
            self.clip_loads = Some(pending);
        }
    }

    /// A pad may still be decoding a replacement while its previous take plays.
    /// Cancel just that play request and preserve the trim editor's decoder.
    pub(super) fn stop_pad(&mut self, path: &Path) {
        self.cancel_pad_playback(path);
        if let Some(engine) = &self.engine {
            engine.stop_sound(clip_key(path));
        }
        self.sync_clip_progress();
        self.sound_status = ("Ready".into(), MUTED);
    }

    pub(super) fn stop_clips(&mut self) {
        self.cancel_pending_playback(None);
        if let Some(engine) = &self.engine {
            engine.stop_sounds();
        }
        self.playing.clear();
        self.pad_progress.clear();
        self.sound_status = ("Ready".into(), Color32::WHITE);
    }
}

#[cfg(test)]
mod tests;
