use super::*;
use crate::gui::driver::{self, MONITOR_GAIN, PLAYBACK};
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(not(windows))]
#[test]
fn a_translated_monitor_name_still_offers_computer_audio() {
    let speakers = "Monitor von Lautsprecher".to_owned();
    let inputs = [speakers.clone(), "USB-Mikrofon".into()];
    assert!(
        !computer_audio_available(&inputs, &[]),
        "the translated description is not an English monitor label"
    );
    assert!(computer_audio_available(
        &inputs,
        std::slice::from_ref(&speakers)
    ));
    assert!(computer_audio_available(
        &["Monitor of Speakers".into()],
        &[]
    ));
    assert!(computer_audio_available(
        &["alsa_output.pci.analog-stereo.monitor".into()],
        &[]
    ));
    assert!(!computer_audio_available(
        &["Studio Monitor".into(), "USB-Mikrofon".into()],
        &[]
    ));
}

#[test]
fn recording_and_take_labels_keep_the_device_that_was_opened() {
    for source in [Source::Microphone, Source::Computer] {
        let mut app = App::stopped(Default::default());
        app.page = super::super::Page::Record;
        app.record_source = source;
        let recorder = Recorder::from_samples_for_test(&[0.25; 480]);
        let recorded_device = recorder.device_name().to_owned();
        app.recorder = Some(recorder);
        app.settings.microphone = "Next microphone".into();
        app.record_output = "Next playback device".into();
        let next_device = match source {
            Source::Microphone => app.settings.microphone.clone(),
            Source::Computer => app.record_output.clone(),
        };
        let ctx = egui::Context::default();

        for finished in [false, true] {
            if finished {
                app.stop_recording();
                assert_eq!(app.take.as_ref().unwrap().device_name(), recorded_device);
            }
            let texts = board(&mut app, &ctx, Vec::new());
            assert!(
                texts.contains(&recorded_device),
                "show the captured device while recording and after stopping"
            );
            assert!(
                !texts.contains(&next_device),
                "a new routing choice belongs to the next take"
            );
        }
        app.take = None;
        let texts = board(&mut app, &ctx, Vec::new());
        assert!(
            texts.contains(&next_device),
            "return to the selected route once the take is discarded"
        );
        assert!(!texts.contains(&recorded_device));
    }
}

#[test]
fn stopping_after_an_audio_gap_keeps_the_take_and_its_warning() {
    let mut app = App::stopped(Default::default());
    let recorder = Recorder::from_samples_for_test(&[0.25; 480]);
    recorder.report_skipped_for_test();
    app.recorder = Some(recorder);
    app.poll_recording();
    assert!(
        app.recorder.is_some(),
        "an overrun warns without ending capture"
    );
    assert!(app.record_status.0.contains("skipped"));
    app.stop_recording();
    assert!(app.recorder.is_none());
    assert!(app.record_status.0.starts_with("Partial take ready"));
    assert!(app.record_status.0.contains("audio was skipped"));
    assert_eq!(app.record_status.1, AMBER);
    assert_eq!(app.take.as_ref().unwrap().samples().unwrap().len(), 240);
}

fn finish_recording(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while app.recorder.is_some() {
        app.poll_recording();
        assert!(
            std::time::Instant::now() < deadline,
            "recording finalization did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn stopping_a_slow_writer_keeps_controls_responsive_and_protects_the_take() {
    let (recorder, release) = Recorder::delayed_writer_for_test(&[0.25; 480]);
    let device = recorder.device_name().to_owned();
    let mut app = App::stopped(Default::default());
    app.page = super::super::Page::Record;
    app.recorder = Some(recorder);
    app.stop_recording();
    for _ in 0..10 {
        app.poll_recording();
    }
    assert!(app.recorder.as_ref().unwrap().is_stopping());
    assert!(
        app.take.is_none(),
        "a take cannot be saved before its WAV is complete"
    );
    assert!(app.record_status.0.contains("Finishing"));
    assert!(app.update_blocker().unwrap().contains("finish"));
    let ctx = egui::Context::default();
    let texts = board(&mut app, &ctx, Vec::new());
    assert!(texts.iter().any(|text| text == "Finishing"));
    assert!(texts.contains(&device));
    assert!(
        !texts
            .iter()
            .any(|text| text == "Stop recording" || text == "Save WAV…")
    );
    app.run_command(&ctx, super::super::Command::ToggleMute);
    assert!(
        app.settings.mute,
        "the microphone controls still work while the writer drains"
    );
    app.start_recording();
    assert!(
        app.recorder.as_ref().unwrap().is_stopping(),
        "recording again cannot replace an unfinished take"
    );
    release.send(()).unwrap();
    finish_recording(&mut app);
    let take = app.take.as_ref().unwrap();
    assert_eq!(take.samples().unwrap().len(), 240);
    assert_eq!(take.device_name(), device);
    assert!(
        take.warning().is_none(),
        "normal writer completion must not be reported as a crash"
    );
    assert!(app.record_status.0.starts_with("Take ready"));
}

#[test]
fn automatic_stops_keep_errors_and_size_limits_while_the_writer_finishes() {
    for reason in ["capture", "size", "skipped"] {
        let (recorder, release) = Recorder::delayed_writer_for_test(&[0.25; 480]);
        match reason {
            "capture" => recorder.report_error_for_test("Microphone disconnected"),
            "size" => recorder.report_full_for_test(),
            _ => recorder.report_skipped_for_test(),
        }
        let mut app = App::stopped(Default::default());
        app.recorder = Some(recorder);
        if reason == "skipped" {
            app.stop_recording();
        } else {
            app.poll_recording();
        }
        assert!(app.recorder.as_ref().unwrap().is_stopping());
        assert!(app.take.is_none());
        if reason == "capture" {
            assert!(app.record_status.0.contains("Microphone disconnected"));
        }
        if reason == "size" {
            assert!(app.record_status.0.contains("size limit"));
        }
        app.poll_recording();
        release.send(()).unwrap();
        finish_recording(&mut app);
        assert_eq!(app.take.as_ref().unwrap().samples().unwrap().len(), 240);
        assert_eq!(app.record_status.1, AMBER);
        match reason {
            "capture" => {
                assert!(app.record_status.0.starts_with("Partial take ready"));
                assert!(app.record_status.0.contains("Microphone disconnected"));
            }
            "size" => assert!(
                app.record_status
                    .0
                    .contains("4 GB WAV size limit; your take is ready")
            ),
            _ => assert!(app.record_status.0.contains("audio was skipped")),
        }
    }
}

#[test]
fn quitting_during_finalization_keeps_the_recording_available() {
    let (recorder, release) = Recorder::delayed_writer_for_test(&[0.25; 480]);
    let mut app = App::stopped(Default::default());
    app.page = super::super::Page::Record;
    app.recorder = Some(recorder);
    app.stop_recording();
    let ctx = egui::Context::default();
    app.run_command(&ctx, super::super::Command::Quit);
    assert!(app.confirm_quit && !app.quitting);
    board(&mut app, &ctx, Vec::new());
    let texts = board(&mut app, &ctx, Vec::new());
    assert!(
        texts
            .iter()
            .any(|text| text.contains("finishing your recording")),
        "{texts:?}"
    );
    assert!(texts.iter().any(|text| text == "Keep OpenMic open"));
    assert!(!texts.iter().any(|text| text == "Keep recording"));
    release.send(()).unwrap();
    finish_recording(&mut app);
    assert!(
        app.confirm_quit && !app.quitting,
        "completion must leave the unsaved take protected"
    );
    assert_eq!(app.take.as_ref().unwrap().samples().unwrap().len(), 240);
}

#[test]
fn failed_finalization_cancels_a_pending_quit_and_keeps_the_error_visible() {
    for failed in [false, true] {
        let (recorder, release) = Recorder::delayed_writer_for_test(&[]);
        if failed {
            recorder.report_error_for_test("Microphone disconnected");
        }
        let mut app = App::stopped(Default::default());
        app.page = super::super::Page::Record;
        app.recorder = Some(recorder);
        app.stop_recording();
        let ctx = egui::Context::default();
        app.run_command(&ctx, super::super::Command::Quit);
        assert!(app.confirm_quit && !app.quitting);
        release.send(()).unwrap();
        finish_recording(&mut app);
        assert!(app.recorder.is_none() && app.take.is_none());
        board(&mut app, &ctx, Vec::new());
        assert_eq!(
            app.quitting, !failed,
            "a capture error must not disappear behind automatic quitting"
        );
        if failed {
            assert!(!app.confirm_quit);
            assert_eq!(app.record_status.1, RED);
            assert!(app.record_status.0.contains("Microphone disconnected"));
        }
    }
}

#[test]
#[ignore = "writes recording-finalization screenshots"]
fn snapshot_recording_finalization() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let (recorder, release) = Recorder::delayed_writer_for_test(&vec![0.25; 96_000]);
        let mut app = App::stopped(Default::default());
        app.page = super::super::Page::Record;
        app.recorder = Some(recorder);
        app.stop_recording();
        super::super::snapshot::snapshot(
            &mut app,
            &format!("record-finishing-{theme}"),
            egui::vec2(700.0, 420.0),
            1.0,
            dark,
        );
        app.run_command(&egui::Context::default(), super::super::Command::Quit);
        super::super::snapshot::snapshot(
            &mut app,
            &format!("record-finishing-quit-{theme}"),
            egui::vec2(700.0, 420.0),
            1.0,
            dark,
        );
        release.send(()).unwrap();
        finish_recording(&mut app);
    }
}

#[test]
fn reaching_the_wav_limit_preserves_partial_and_empty_take_results() {
    for (count, skipped) in [(480, false), (480, true), (0, false)] {
        let mut app = App::stopped(Default::default());
        let recorder = Recorder::from_samples_for_test(&vec![0.25; count]);
        recorder.report_full_for_test();
        if skipped {
            recorder.report_skipped_for_test();
        }
        app.recorder = Some(recorder);
        app.poll_recording();
        assert!(app.recorder.is_none(), "the size limit must stop recording");
        if count == 0 {
            assert!(app.take.is_none());
            assert!(app.record_status.0.contains("No audio was captured"));
        } else {
            assert_eq!(
                app.take.as_ref().unwrap().samples().unwrap().len(),
                count / 2
            );
            if skipped {
                assert!(app.record_status.0.starts_with("Partial take ready"));
                assert!(app.record_status.0.contains("audio was skipped"));
            } else {
                assert!(
                    app.record_status
                        .0
                        .contains("4 GB WAV size limit; your take is ready")
                );
            }
        }
        assert_eq!(app.record_status.1, AMBER);
    }
}

#[test]
fn sound_pad_play_remove_and_strip_button_have_separate_hit_targets() {
    let ctx = egui::Context::default();
    let pad = Pad::new(PathBuf::from("airhorn.mp3"));
    let frame = |events| {
        let mut responses = None;
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(760.0, 880.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                responses = Some(clip_pad(ui, 0, &pad, 240.0, PadState::default(), (0, 0)));
            },
        );
        responses.unwrap()
    };
    let PadControls {
        play,
        remove,
        star,
        name,
        ..
    } = frame(Vec::new());
    assert!(play.rect.right() <= remove.rect.left());
    assert!(star.rect.top() >= play.rect.bottom() && star.rect.top() >= remove.rect.bottom());
    for (pos, expected) in [
        (
            egui::pos2(play.rect.left() + 28.0, play.rect.center().y),
            (true, false, false, false),
        ),
        (remove.rect.center(), (false, true, false, false)),
        (star.rect.center(), (false, false, true, false)),
        (name.rect.center(), (false, false, false, true)),
    ] {
        frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        let PadControls {
            play,
            remove,
            star,
            name,
            ..
        } = frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(
            (
                play.clicked(),
                remove.clicked(),
                star.clicked(),
                name.clicked()
            ),
            expected
        );
    }
}

/// A mono 16-bit WAV of `seconds` of a quiet tone.
fn wav(dir: &Path, name: &str, seconds: f32) -> PathBuf {
    let rate = 48_000u32;
    let frames = (seconds * rate as f32) as u32;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(frames * 2).to_le_bytes());
    for i in 0..frames {
        let s = ((i as f32 * 0.05).sin() * 3000.0) as i16;
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn trimmed_lengths_and_duration_labels_describe_the_kept_audio() {
    assert_eq!(trimmed_length(4.0, 1.0, Some(3.0)), 2.0);
    assert_eq!(trimmed_length(4.0, 0.0, None), 4.0);
    assert_eq!(clock_seconds(4.25), "4.2 s");
    assert_eq!(clock_seconds(75.0), "1:15");
}

#[test]
fn older_pads_load_untrimmed_and_trim_round_trips() {
    let pad: crate::config::Pad =
        serde_json::from_str(r#"{"path": "a.wav", "volume": 0.5}"#).unwrap();
    assert_eq!((pad.start, pad.end), (0.0, None));
    let trimmed = crate::config::Pad {
        start: 0.5,
        end: Some(2.0),
        ..pad
    };
    let again: crate::config::Pad =
        serde_json::from_str(&serde_json::to_string(&trimmed).unwrap()).unwrap();
    assert_eq!(again, trimmed);
}

#[test]
fn the_mixer_reports_how_far_each_clip_has_played() {
    let mut mixer = crate::dsp::Mixer::default();
    mixer.play(
        crate::dsp::Clip::new(7, Arc::new(vec![0.1; 1000]), 1.0),
        false,
    );
    mixer.mix(&mut [0.0; 250], 1.0);
    assert_eq!(
        mixer.progress(),
        [crate::dsp::ClipProgress {
            key: 7,
            fraction: 0.25,
            paused: false,
            duration: 1000.0 / crate::dsp::SR as f32
        }]
    );
}

/// Draw the whole app on the Soundboard tab, with `events` this frame.
fn board_frame(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    use eframe::App as _;
    let mut frame = eframe::Frame::_new_kittest();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(760.0, 1600.0),
        )),
        events,
        ..Default::default()
    };
    ctx.run_ui(input, |ui| app.ui(ui, &mut frame))
}

fn board(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<String> {
    let output = board_frame(app, ctx, events);
    let mut texts = Vec::new();
    fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    output
        .shapes
        .iter()
        .for_each(|c| collect(&c.shape, &mut texts));
    texts
}

fn pad_title_position(app: &mut App, ctx: &egui::Context, name: &str) -> egui::Pos2 {
    board_frame(app, ctx, Vec::new())
        .shapes
        .iter()
        .rev()
        .find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == name => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("{name} not drawn"))
}

fn finish_import(app: &mut App, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.clip_import.is_some() {
        app.poll_clip_import(ctx);
        assert!(
            std::time::Instant::now() < deadline,
            "clip import did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn board_keyboard_actions_follow_the_file_after_reordering_and_removal() {
    let dir = tempfile::tempdir().unwrap();
    for action in ["Play", "Remove", "Add to strip", "Rename"] {
        let sounds = (0..7)
            .map(|i| {
                let mut pad = Pad::new(wav(dir.path(), &format!("clip-{i}.wav"), 0.1));
                pad.name = Some(if i == 1 {
                    "target".into()
                } else {
                    format!("clip-{i}")
                });
                pad
            })
            .collect();
        let mut app = App::stopped(crate::config::Settings {
            sounds,
            ..Default::default()
        });
        app.page = super::super::Page::Soundboard;
        app.engine = Some(crate::engine::Engine::for_test());
        for pad in app.settings.sounds.clone() {
            app.cache_clip(
                pad.path.clone(),
                super::super::CachedClip::read(
                    &pad.path,
                    &std::sync::atomic::AtomicBool::new(false),
                )
                .unwrap(),
            );
        }
        let path = app.settings.sounds[1].path.clone();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let output = board_frame(&mut app, &ctx, Vec::new());
        let label = if action == "Add to strip" {
            "Add target to the strip".into()
        } else {
            format!("{action} target")
        };
        let target = *output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label.as_str()))
            .map(|(id, _)| id)
            .unwrap();
        let key = |key| {
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        let mut focused = false;
        for _ in 0..80 {
            let output = board_frame(&mut app, &ctx, key(egui::Key::Tab));
            if output.platform_output.accesskit_update.unwrap().focus == target {
                focused = true;
                break;
            }
        }
        assert!(focused, "keyboard navigation reaches {action}");
        app.move_pad(1, 6);
        app.remove_clip(0);
        app.settings.sounds[0].name = Some("same".into());
        app.settings.sounds.last_mut().unwrap().name = Some("same".into());
        let output = board_frame(&mut app, &ctx, Vec::new());
        assert_eq!(
            output.platform_output.accesskit_update.unwrap().focus,
            target,
            "{action} keeps its focused file"
        );
        assert!(app.playing.is_empty());
        assert_eq!(app.settings.sounds.len(), 6);
        assert!(app.settings.sounds.iter().all(|pad| !pad.starred));
        board_frame(&mut app, &ctx, key(egui::Key::Enter));
        match action {
            "Play" => {
                assert_eq!(
                    app.playing,
                    [clip_key(&path)],
                    "Enter plays the focused file, despite duplicate names"
                );
                assert_eq!(
                    app.engine.as_ref().unwrap().clip_progress()[0].key,
                    clip_key(&path)
                );
            }
            "Remove" => {
                assert_eq!(app.settings.sounds.len(), 5);
                assert!(
                    !app.settings.sounds.iter().any(|pad| pad.path == path),
                    "Enter removes the focused file"
                );
                board_frame(&mut app, &ctx, key(egui::Key::Enter));
                assert_eq!(
                    app.settings.sounds.len(),
                    5,
                    "removing a pad does not transfer Remove focus to its neighbor"
                );
            }
            "Add to strip" => {
                assert_eq!(
                    app.settings
                        .sounds
                        .iter()
                        .filter(|pad| pad.starred)
                        .map(|pad| &pad.path)
                        .collect::<Vec<_>>(),
                    [&path]
                );
            }
            _ => assert_eq!(
                app.renaming_pad.as_ref().unwrap().path,
                path,
                "Enter renames the same file"
            ),
        }
    }
}

fn finish_recording_save(app: &mut App) {
    finish_recording_save_with_context(app, &egui::Context::default());
}

fn finish_recording_save_with_context(app: &mut App, ctx: &egui::Context) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.recording_save.is_some() {
        app.poll_recording_save(ctx);
        assert!(
            std::time::Instant::now() < deadline,
            "recording save did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn recording_failure(stage: &str) -> (App, Option<crossbeam_channel::Sender<()>>, String) {
    let mut app = App::stopped(Default::default());
    app.page = super::super::Page::Record;
    let error = anyhow::anyhow!("The disk is full; free some space before trying again")
        .context("write C:\\Recordings\\Sessions\\Long recording names can hide the useful part of an error message.wav");
    let message = format!("{error:#}");
    let mut release = None;
    if stage == "save" {
        app.take = Recorder::from_samples_for_test(&[0.25; 480])
            .finish()
            .unwrap()
            .map(Arc::new);
        let (done, job) = crossbeam_channel::bounded(1);
        app.recording_save = Some(RecordingSave {
            job,
            add_to_board: false,
            page: None,
        });
        done.send(Err(error)).unwrap();
        app.poll_recording_save(&egui::Context::default());
    } else {
        let samples: &[f32] = if stage == "empty" { &[] } else { &[0.25; 480] };
        let recorder = if stage == "finishing" {
            let (recorder, finish) = Recorder::delayed_writer_for_test(samples);
            release = Some(finish);
            recorder
        } else {
            Recorder::from_samples_for_test(samples)
        };
        recorder.report_error_for_test(&message);
        app.recorder = Some(recorder);
        app.poll_recording();
    }
    (app, release, message)
}

fn short_record_frame(
    app: &mut App,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    record_frame_at_size(app, ctx, egui::vec2(700.0, 420.0), events)
}

use crate::gui::driver::draw as record_frame_at_size;

#[test]
fn recording_output_selector_fits_a_zoomed_window() {
    use egui::accesskit::Role;
    let zoom = 1.5;
    let size = egui::vec2(700.0, 420.0) / zoom;
    for dark in [true, false] {
        for passes in [1, 2] {
            for long_name in [false, true] {
                let mut app = App::stopped(Default::default());
                app.page = super::super::Page::Record;
                app.record_source = Source::Computer;
                if long_name {
                    app.record_output =
                        "USB speakers with a long manufacturer and device description".repeat(3);
                }
                let ctx = egui::Context::default();
                ctx.options_mut(|options| {
                    options.max_passes = passes.try_into().unwrap();
                    options.zoom_factor = zoom;
                });
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                widgets::configure_text_styles(&ctx);
                ctx.enable_accesskit();
                for _ in 0..3 {
                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                }
                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let node = &tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::ComboBox)
                    .unwrap()
                    .1;
                let bounds = node.bounds().unwrap();
                let rect = egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                );
                assert!(output.shapes.iter().any(|shape| shape.clip_rect.contains_rect(rect)
                    && matches!(&shape.shape, egui::Shape::Rect(shape) if shape.rect.intersects(rect))),
                    "the output selector fits the zoomed window; long_name={long_name}, passes={passes}: {rect:?}");
                let label = *tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::Label && node.value() == Some("Device"))
                    .map(|(id, _)| id)
                    .unwrap();
                assert!(
                    node.labelled_by().contains(&label),
                    "the recording output has an accessible device label"
                );
                assert!(app.recorder.is_none() && app.take.is_none() && app.dirty_since.is_none());
            }
        }
    }
}

#[test]
fn recording_output_menu_fits_and_keyboard_selection_only_changes_the_next_device() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for zoom in [1.0, 1.5] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for dark in [true, false] {
            for passes in [1, 2] {
                for default in [false, true] {
                    let mut app = App::stopped(Default::default());
                    app.page = super::super::Page::Record;
                    app.record_source = Source::Computer;
                    app.outputs = ["USB speakers", "Headphones"]
                        .map(|name| {
                            format!(
                                "{name}{}",
                                " with a long manufacturer and device description".repeat(3)
                            )
                        })
                        .into();
                    app.record_output = app.outputs[0].clone();
                    let before = app.record_output.clone();
                    let original = serde_json::to_value(&app.settings).unwrap();
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| {
                        options.max_passes = passes.try_into().unwrap();
                        options.zoom_factor = zoom;
                    });
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    widgets::configure_text_styles(&ctx);
                    ctx.enable_accesskit();
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.role() == Role::ComboBox)
                        .map(|(id, _)| id)
                        .unwrap();
                    let action = |action, target_node| {
                        egui::Event::AccessKitActionRequest(ActionRequest {
                            action,
                            target_tree: TreeId::ROOT,
                            target_node,
                            data: None,
                        })
                    };
                    let key = |key| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    };
                    record_frame_at_size(&mut app, &ctx, size, vec![action(Action::Focus, target)]);
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    let popup_id = ctx.memory(|memory| memory.focused()).unwrap().with("popup");
                    record_frame_at_size(&mut app, &ctx, size, vec![key(egui::Key::Enter)]);
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    assert!(egui::Popup::is_any_open(&ctx));
                    let menu = egui::AreaState::load(&ctx, popup_id).unwrap().rect();
                    assert!(
                        menu.left() >= 0.0 && menu.right() <= size.x,
                        "the output menu fits with long device names; zoom={zoom}, passes={passes}: {menu:?}"
                    );
                    record_frame_at_size(&mut app, &ctx, size, vec![key(egui::Key::Escape)]);
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    assert!(!egui::Popup::is_any_open(&ctx));
                    assert_eq!(app.record_output, before);
                    record_frame_at_size(
                        &mut app,
                        &ctx,
                        size,
                        vec![action(Action::Focus, target), key(egui::Key::Enter)],
                    );
                    for _ in 0..6 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    let name = if default {
                        default_output_label()
                    } else {
                        &app.outputs[1]
                    };
                    let choice = *output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some(name))
                        .map(|(id, _)| id)
                        .unwrap();
                    if passes == 1 {
                        let mut reached = false;
                        for _ in 0..8 {
                            let output = record_frame_at_size(
                                &mut app,
                                &ctx,
                                size,
                                vec![key(egui::Key::Tab)],
                            );
                            if output.platform_output.accesskit_update.unwrap().focus == choice {
                                reached = true;
                                break;
                            }
                        }
                        assert!(reached, "Tab reaches the requested output inside the menu");
                        record_frame_at_size(&mut app, &ctx, size, vec![key(egui::Key::Enter)]);
                    } else {
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![action(Action::Click, choice)],
                        );
                    }
                    for _ in 0..6 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    assert_eq!(
                        app.record_output,
                        if default { "" } else { &app.outputs[1] }
                    );
                    assert!(app.record_source == Source::Computer);
                    assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                    assert!(
                        app.recorder.is_none()
                            && app.take.is_none()
                            && app.recording_save.is_none()
                            && app.dirty_since.is_none()
                    );
                    assert!(!egui::Popup::is_any_open(&ctx));
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    assert_eq!(
                        output.platform_output.accesskit_update.unwrap().focus,
                        target
                    );
                    record_frame_at_size(&mut app, &ctx, size, vec![key(egui::Key::Enter)]);
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    record_frame_at_size(&mut app, &ctx, size, vec![action(Action::Click, choice)]);
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    assert!(!egui::Popup::is_any_open(&ctx));
                    assert_eq!(
                        app.record_output,
                        if default { "" } else { &app.outputs[1] }
                    );
                    assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                    assert!(
                        app.recorder.is_none() && app.take.is_none() && app.dirty_since.is_none()
                    );
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    assert_eq!(
                        output.platform_output.accesskit_update.unwrap().focus,
                        target
                    );
                }
            }
        }
    }
}

#[test]
fn navigation_reveals_recording_take_controls_in_a_zoomed_window() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let zoom = 1.5;
    let size = egui::vec2(700.0, 420.0) / zoom;
    let bounds = |output: &egui::FullOutput, target| {
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        let bounds = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == target)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        )
    };
    let visible =
        |output: &egui::FullOutput, target| {
            let rect = bounds(output, target);
            output.shapes.iter().any(|shape| shape.clip_rect.contains_rect(rect)
            && matches!(&shape.shape, egui::Shape::Rect(shape) if shape.rect.intersects(rect)))
        };
    let source_position = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Source" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap()
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            for assistive in [false, true] {
                for label in [
                    "Mic recording",
                    "Add to soundboard",
                    "Save WAV…",
                    "Discard take",
                ] {
                    let mut app = App::stopped(Default::default());
                    app.page = super::super::Page::Record;
                    let take = Arc::new(
                        Recorder::from_samples_for_test(&[0.0; 480])
                            .finish()
                            .unwrap()
                            .unwrap(),
                    );
                    app.take = Some(Arc::clone(&take));
                    let original = serde_json::to_value(&app.settings).unwrap();
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| {
                        options.max_passes = passes.try_into().unwrap();
                        options.zoom_factor = zoom;
                    });
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    widgets::configure_text_styles(&ctx);
                    ctx.enable_accesskit();
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    let source_top = source_position(&output);
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            (node.role() == Role::Button && node.label() == Some(label))
                                || (node.role() == Role::TextInput && node.value() == Some(label))
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    if label == "Discard take" {
                        assert!(
                            !visible(&output, target),
                            "this case starts below the viewport"
                        );
                    }
                    if assistive {
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                                action: Action::Focus,
                                target_tree: TreeId::ROOT,
                                target_node: target,
                                data: None,
                            })],
                        );
                    } else {
                        let mut reached = false;
                        for _ in 0..64 {
                            let output = record_frame_at_size(
                                &mut app,
                                &ctx,
                                size,
                                vec![egui::Event::Key {
                                    key: egui::Key::Tab,
                                    physical_key: None,
                                    pressed: true,
                                    repeat: false,
                                    modifiers: egui::Modifiers::NONE,
                                }],
                            );
                            if output.platform_output.accesskit_update.unwrap().focus == target {
                                reached = true;
                                break;
                            }
                        }
                        assert!(reached, "Tab reaches {label}");
                    }
                    for _ in 0..8 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    assert_eq!(
                        output
                            .platform_output
                            .accesskit_update
                            .as_ref()
                            .unwrap()
                            .focus,
                        target
                    );
                    assert!(
                        visible(&output, target),
                        "{label} is visible when focused; dark={dark}, passes={passes}, assistive={assistive}"
                    );
                    for modifiers in [egui::Modifiers::SHIFT, egui::Modifiers::NONE] {
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![egui::Event::Key {
                                key: egui::Key::Tab,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers,
                            }],
                        );
                        for _ in 0..8 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    assert_eq!(
                        output
                            .platform_output
                            .accesskit_update
                            .as_ref()
                            .unwrap()
                            .focus,
                        target
                    );
                    assert!(visible(&output, target));
                    for delta in [1000.0, -1000.0] {
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![
                                egui::Event::PointerMoved(egui::pos2(size.x - 14.0, size.y - 60.0)),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, delta),
                                    modifiers: egui::Modifiers::NONE,
                                    phase: egui::TouchPhase::Move,
                                },
                            ],
                        );
                        for _ in 0..8 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        assert_eq!(
                            output
                                .platform_output
                                .accesskit_update
                                .as_ref()
                                .unwrap()
                                .focus,
                            target
                        );
                        if delta > 0.0 {
                            assert_eq!(
                                source_position(&output),
                                source_top,
                                "focus allows manually scrolling back to the page top"
                            );
                        } else {
                            assert!(visible(&output, target));
                        }
                    }
                    assert!(Arc::ptr_eq(app.take.as_ref().unwrap(), &take));
                    assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                    assert!(
                        app.recorder.is_none()
                            && app.recording_save.is_none()
                            && app.dirty_since.is_none()
                    );
                    if label == "Discard take" {
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![egui::Event::Key {
                                key: egui::Key::Enter,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            }],
                        );
                        for _ in 0..3 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        assert!(
                            app.take.is_none()
                                && app.recorder.is_none()
                                && app.recording_save.is_none()
                        );
                        assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "writes Record keyboard focus screenshots"]
fn snapshot_recording_keyboard_focus() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for (zoom, size_label) in [(1.0, "standard"), (1.5, "zoomed")] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            let mut app = App::stopped(Default::default());
            app.page = super::super::Page::Record;
            app.record_source = Source::Computer;
            app.record_output =
                "USB speakers with a long manufacturer and device description".repeat(3);
            app.outputs = vec![
                app.record_output.clone(),
                "Headphones with a long manufacturer and device description".repeat(3),
            ];
            let image = super::super::snapshot::snapshot(
                &mut app,
                &format!("record-output-{size_label}-{theme}"),
                size,
                zoom,
                dark,
            );
            println!("SNAPSHOT {}", image.display());
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.zoom_factor = zoom);
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            widgets::configure_text_styles(&ctx);
            ctx.enable_accesskit();
            for _ in 0..3 {
                record_frame_at_size(&mut app, &ctx, size, Vec::new());
            }
            let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
            let target = *output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::ComboBox)
                .map(|(id, _)| id)
                .unwrap();
            let mut events = vec![Vec::new(); 3];
            events.push(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: target,
                data: None,
            })]);
            events.extend(vec![Vec::new(); 8]);
            events.push(vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            let image = super::super::snapshot::snapshot_with_events(
                &mut app,
                &format!("record-output-menu-{size_label}-{theme}"),
                size,
                zoom,
                dark,
                events,
            );
            println!("SNAPSHOT {}", image.display());
            assert!(app.recorder.is_none() && app.take.is_none() && app.dirty_since.is_none());
            for (control, label) in [("name", "Mic recording"), ("discard", "Discard take")] {
                let mut app = App::stopped(Default::default());
                app.page = super::super::Page::Record;
                app.take = Some(Arc::new(
                    Recorder::from_samples_for_test(&[0.0; 480])
                        .finish()
                        .unwrap()
                        .unwrap(),
                ));
                app.record_status = ("Take ready".into(), VIOLET);
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.zoom_factor = zoom);
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                widgets::configure_text_styles(&ctx);
                ctx.enable_accesskit();
                for _ in 0..3 {
                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                }
                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                let target = *output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        (node.role() == Role::Button && node.label() == Some(label))
                            || (node.role() == Role::TextInput && node.value() == Some(label))
                    })
                    .map(|(id, _)| id)
                    .unwrap();
                let mut events = vec![Vec::new(); 3];
                let mut reached = false;
                for _ in 0..64 {
                    let tab = vec![egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }];
                    let output = record_frame_at_size(&mut app, &ctx, size, tab.clone());
                    events.push(tab);
                    if output.platform_output.accesskit_update.unwrap().focus == target {
                        reached = true;
                        break;
                    }
                }
                assert!(reached);
                events.extend(vec![Vec::new(); 8]);
                let image = super::super::snapshot::snapshot_with_events(
                    &mut app,
                    &format!("record-keyboard-{control}-{size_label}-{theme}"),
                    size,
                    zoom,
                    dark,
                    events,
                );
                println!("SNAPSHOT {}", image.display());
                assert!(
                    app.take.is_some() && app.recording_save.is_none() && app.dirty_since.is_none()
                );
            }
        }
    }
}

#[test]
fn recording_name_has_an_accessible_label_and_preserves_the_take_while_editing() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for dark in [true, false] {
        for passes in [1, 2] {
            for saving in [false, true] {
                let mut app = App::stopped(Default::default());
                app.page = super::super::Page::Record;
                let take = Arc::new(
                    Recorder::from_samples_for_test(&[0.25; 480])
                        .finish()
                        .unwrap()
                        .unwrap(),
                );
                app.take = Some(Arc::clone(&take));
                let (_done, job) = crossbeam_channel::bounded(1);
                if saving {
                    app.recording_save = Some(RecordingSave {
                        job,
                        add_to_board: false,
                        page: None,
                    });
                }
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                ctx.enable_accesskit();
                for _ in 0..3 {
                    short_record_frame(&mut app, &ctx, Vec::new());
                }
                let output = short_record_frame(&mut app, &ctx, Vec::new());
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let (field, node) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::TextInput && node.value() == Some("Mic recording")
                    })
                    .unwrap();
                let field = *field;
                let label = *tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::Label && node.value() == Some("Name"))
                    .map(|(id, _)| id)
                    .unwrap();
                assert!(
                    node.labelled_by().contains(&label),
                    "screen readers identify the recording name field"
                );
                assert_eq!(node.is_disabled(), saving);
                if !saving {
                    short_record_frame(
                        &mut app,
                        &ctx,
                        vec![egui::Event::AccessKitActionRequest(ActionRequest {
                            action: Action::Focus,
                            target_tree: TreeId::ROOT,
                            target_node: field,
                            data: None,
                        })],
                    );
                    for _ in 0..3 {
                        short_record_frame(&mut app, &ctx, Vec::new());
                    }
                    short_record_frame(
                        &mut app,
                        &ctx,
                        vec![
                            egui::Event::Key {
                                key: egui::Key::A,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::COMMAND,
                            },
                            egui::Event::Text("Studio take café".into()),
                        ],
                    );
                    let output = short_record_frame(&mut app, &ctx, Vec::new());
                    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                    let node = &tree.nodes.iter().find(|(id, _)| *id == field).unwrap().1;
                    assert_eq!(tree.focus, field);
                    assert_eq!(node.value(), Some("Studio take café"));
                    assert!(
                        node.labelled_by().contains(&label),
                        "the name stays labelled during editing"
                    );
                    assert_eq!(app.record_name, "Studio take café");
                }
                assert!(Arc::ptr_eq(app.take.as_ref().unwrap(), &take));
                assert!(
                    app.recorder.is_none()
                        && app.settings.sounds.is_empty()
                        && app.dirty_since.is_none()
                );
                assert_eq!(app.recording_save.is_some(), saving);
            }
        }
    }
}

#[test]
fn stopping_a_recording_keeps_focus_through_finishing_and_the_result() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for zoom in [1.0, 1.25, 1.5] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for dark in [true, false] {
            for passes in [1, 2] {
                for source in [Source::Microphone, Source::Computer] {
                    for outcome in [
                        "normal",
                        "empty",
                        "capture error",
                        "empty error",
                        "size limit",
                        "empty size limit",
                        "audio gap",
                    ] {
                        for delayed in [false, true] {
                            for activation in ["enter", "space", "accessible", "programmatic"] {
                                let samples: &[f32] = if outcome.starts_with("empty") {
                                    &[]
                                } else {
                                    &[0.25; 480]
                                };
                                let (recorder, release) = if delayed {
                                    let (recorder, release) =
                                        Recorder::delayed_writer_for_test(samples);
                                    (recorder, Some(release))
                                } else {
                                    (Recorder::from_samples_for_test(samples), None)
                                };
                                if outcome.contains("error") {
                                    recorder.report_error_for_test(
                                        "Focus fixture microphone disconnected",
                                    );
                                }
                                if outcome.contains("size limit") {
                                    recorder.report_full_for_test();
                                }
                                if outcome == "audio gap" {
                                    recorder.report_skipped_for_test();
                                }
                                let mut app = App::stopped(Default::default());
                                app.page = super::super::Page::Record;
                                app.record_source = source;
                                app.record_name = "Studio take café".into();
                                app.settings.microphone =
                                    "Missing stop-focus test microphone".into();
                                app.record_output = "Missing stop-focus test output".into();
                                app.recorder = Some(recorder);
                                let original = serde_json::to_value(&app.settings).unwrap();
                                let ctx = egui::Context::default();
                                ctx.options_mut(|options| {
                                    options.max_passes = passes.try_into().unwrap();
                                    options.zoom_factor = zoom;
                                });
                                ctx.set_visuals(if dark {
                                    egui::Visuals::dark()
                                } else {
                                    egui::Visuals::light()
                                });
                                widgets::configure_text_styles(&ctx);
                                ctx.enable_accesskit();
                                let action = |action, target_node| {
                                    egui::Event::AccessKitActionRequest(ActionRequest {
                                        action,
                                        target_tree: TreeId::ROOT,
                                        target_node,
                                        data: None,
                                    })
                                };
                                let key = |key, pressed, modifiers| egui::Event::Key {
                                    key,
                                    physical_key: Some(key),
                                    pressed,
                                    repeat: false,
                                    modifiers,
                                };
                                let visible = |output: &egui::FullOutput, target| {
                                    let node = &output
                                        .platform_output
                                        .accesskit_update
                                        .as_ref()
                                        .unwrap()
                                        .nodes
                                        .iter()
                                        .find(|(id, _)| *id == target)
                                        .unwrap()
                                        .1;
                                    let bounds = node.bounds().unwrap();
                                    let rect = egui::Rect::from_min_max(
                                        egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                                        egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                                    );
                                    let caption = node.label().or(node.value()).unwrap();
                                    assert!(
                                        output
                                            .shapes
                                            .iter()
                                            .any(|shape| shape.clip_rect.contains_rect(rect)),
                                        "focused recording control is visible: {caption}, {rect:?}"
                                    );
                                    assert!(output.shapes.iter().any(|shape|
                                        matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == caption
                                            && shape.clip_rect.contains_rect(text.visual_bounding_rect()))),
                                        "focused recording text is visible: {caption}, zoom={zoom}, passes={passes}, {outcome}, {activation}");
                                };
                                for _ in 0..3 {
                                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                }
                                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                let stop = *output
                                    .platform_output
                                    .accesskit_update
                                    .unwrap()
                                    .nodes
                                    .iter()
                                    .find(|(_, node)| {
                                        node.role() == Role::Button
                                            && node.label() == Some("Stop recording")
                                    })
                                    .map(|(id, _)| id)
                                    .unwrap();
                                record_frame_at_size(
                                    &mut app,
                                    &ctx,
                                    size,
                                    vec![action(Action::Focus, stop)],
                                );
                                for _ in 0..4 {
                                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                }
                                let held = if activation == "space" {
                                    egui::Key::Space
                                } else {
                                    egui::Key::Enter
                                };
                                let held_events = || {
                                    let mut events = vec![key(held, true, egui::Modifiers::NONE)];
                                    if held == egui::Key::Space {
                                        events.push(egui::Event::Text(" ".into()));
                                    }
                                    events
                                };
                                if activation == "programmatic" {
                                    if outcome.contains("error") || outcome.contains("size limit") {
                                        app.poll_recording();
                                    } else {
                                        app.stop_recording();
                                    }
                                } else {
                                    let events = if activation == "accessible" {
                                        vec![action(Action::Click, stop)]
                                    } else {
                                        held_events()
                                    };
                                    record_frame_at_size(&mut app, &ctx, size, events);
                                }
                                for _ in 0..4 {
                                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                }
                                if delayed {
                                    let output =
                                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                    let tree =
                                        output.platform_output.accesskit_update.as_ref().unwrap();
                                    let (status, node) = tree
                                        .nodes
                                        .iter()
                                        .find(|(_, node)| {
                                            node.role() == Role::Label
                                                && node.value()
                                                    == Some(app.record_status.0.as_str())
                                        })
                                        .unwrap();
                                    assert_eq!(
                                        tree.focus, *status,
                                        "finishing keeps focus: {activation}, {outcome}, zoom={zoom}, passes={passes}"
                                    );
                                    assert!(
                                        !node.is_disabled() && node.supports_action(Action::Focus)
                                    );
                                    visible(&output, *status);
                                    assert!(
                                        app.recorder.as_ref().unwrap().is_stopping()
                                            && app.take.is_none()
                                    );
                                    if matches!(activation, "enter" | "space") {
                                        for _ in 0..2 {
                                            record_frame_at_size(
                                                &mut app,
                                                &ctx,
                                                size,
                                                held_events(),
                                            );
                                        }
                                    }
                                    release.unwrap().send(()).unwrap();
                                    finish_recording(&mut app);
                                }
                                for _ in 0..5 {
                                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                }
                                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                let tree =
                                    output.platform_output.accesskit_update.as_ref().unwrap();
                                let empty = samples.is_empty();
                                let target = *tree
                                    .nodes
                                    .iter()
                                    .find(|(_, node)| {
                                        if empty {
                                            node.role() == Role::Button
                                                && node.label() == Some("⏺  Record")
                                        } else {
                                            node.role() == Role::TextInput
                                                && node.value() == Some("Studio take café")
                                        }
                                    })
                                    .map(|(id, _)| id)
                                    .unwrap();
                                assert_eq!(
                                    tree.focus, target,
                                    "finished result keeps focus: {activation}, {outcome}, delayed={delayed}, zoom={zoom}, passes={passes}"
                                );
                                visible(&output, target);
                                let status = app.record_status.clone();
                                if matches!(activation, "enter" | "space") {
                                    let flags = ctx.data(|data| {
                                        data.get_temp::<(bool, bool)>(egui::Id::new((
                                            "held-activation",
                                            ctx.viewport_id(),
                                        )))
                                    });
                                    assert_eq!(
                                        flags,
                                        Some((held == egui::Key::Enter, held == egui::Key::Space)),
                                        "guard the held key before replaying it"
                                    );
                                    for _ in 0..3 {
                                        record_frame_at_size(&mut app, &ctx, size, held_events());
                                        assert_eq!(app.record_status, status);
                                        assert_eq!(
                                            app.record_name, "Studio take café",
                                            "the stopping key must not edit the ready name"
                                        );
                                        assert!(
                                            app.recorder.is_none() && app.recording_save.is_none()
                                        );
                                    }
                                    record_frame_at_size(
                                        &mut app,
                                        &ctx,
                                        size,
                                        vec![key(held, false, egui::Modifiers::NONE)],
                                    );
                                }
                                if empty {
                                    assert!(app.take.is_none());
                                    assert_eq!(
                                        app.record_status.1,
                                        if outcome.contains("error") {
                                            RED
                                        } else {
                                            AMBER
                                        }
                                    );
                                } else {
                                    let take = Arc::clone(app.take.as_ref().unwrap());
                                    let samples = take.samples().unwrap();
                                    assert_eq!(samples.len(), 240);
                                    assert!(
                                        samples.iter().all(|sample| (*sample - 0.25).abs() < 0.001)
                                    );
                                    assert_eq!(
                                        app.record_status.1,
                                        if outcome == "normal" { GREEN } else { AMBER }
                                    );
                                    let modifiers = egui::Modifiers {
                                        ctrl: true,
                                        command: true,
                                        ..egui::Modifiers::NONE
                                    };
                                    record_frame_at_size(
                                        &mut app,
                                        &ctx,
                                        size,
                                        vec![
                                            key(egui::Key::A, true, modifiers),
                                            key(egui::Key::A, false, modifiers),
                                            egui::Event::Text("Kept studio take".into()),
                                        ],
                                    );
                                    for _ in 0..3 {
                                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                    }
                                    assert_eq!(
                                        app.record_name, "Kept studio take",
                                        "the finished take can be named immediately"
                                    );
                                    assert!(Arc::ptr_eq(app.take.as_ref().unwrap(), &take));
                                }
                                assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                                assert!(
                                    app.recorder.is_none()
                                        && app.recording_save.is_none()
                                        && app.dirty_since.is_none()
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn recording_finalization_preserves_navigation_and_pointer_focus() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for zoom in [1.0, 1.5] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for dark in [true, false] {
            for passes in [1, 2] {
                for source in [Source::Microphone, Source::Computer] {
                    for empty in [false, true] {
                        for mode in [
                            "capture focus moved",
                            "capture page switched",
                            "finishing focus moved",
                            "finishing page switched",
                            "result focus queued",
                            "result page queued",
                            "result focus cleared",
                            "pointer stop",
                        ] {
                            let samples: &[f32] = if empty { &[] } else { &[0.25; 480] };
                            let (recorder, release) = Recorder::delayed_writer_for_test(samples);
                            let mut app = App::stopped(Default::default());
                            app.page = super::super::Page::Record;
                            app.record_source = source;
                            app.recorder = Some(recorder);
                            let original = serde_json::to_value(&app.settings).unwrap();
                            let ctx = egui::Context::default();
                            ctx.options_mut(|options| {
                                options.max_passes = passes.try_into().unwrap();
                                options.zoom_factor = zoom;
                            });
                            ctx.set_visuals(if dark {
                                egui::Visuals::dark()
                            } else {
                                egui::Visuals::light()
                            });
                            ctx.enable_accesskit();
                            let action = |action, target_node| {
                                egui::Event::AccessKitActionRequest(ActionRequest {
                                    action,
                                    target_tree: TreeId::ROOT,
                                    target_node,
                                    data: None,
                                })
                            };
                            let key = |key, pressed| egui::Event::Key {
                                key,
                                physical_key: Some(key),
                                pressed,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            };
                            let button = |output: &egui::FullOutput, label: &str| {
                                *output
                                    .platform_output
                                    .accesskit_update
                                    .as_ref()
                                    .unwrap()
                                    .nodes
                                    .iter()
                                    .find(|(_, node)| {
                                        node.role() == Role::Button && node.label() == Some(label)
                                    })
                                    .map(|(id, _)| id)
                                    .unwrap()
                            };
                            for _ in 0..3 {
                                record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            }
                            let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            let stop = button(&output, "Stop recording");
                            let switched = mode.contains("page");
                            let other =
                                button(&output, if switched { "Soundboard" } else { "Mute" });
                            let move_focus = |app: &mut App| {
                                let mut events = vec![action(Action::Focus, other)];
                                if switched {
                                    events.push(action(Action::Click, other));
                                }
                                record_frame_at_size(app, &ctx, size, events);
                                for _ in 0..3 {
                                    record_frame_at_size(app, &ctx, size, Vec::new());
                                }
                            };
                            if mode != "pointer stop" {
                                record_frame_at_size(
                                    &mut app,
                                    &ctx,
                                    size,
                                    vec![action(Action::Focus, stop)],
                                );
                                for _ in 0..3 {
                                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                }
                            }
                            if mode.starts_with("capture") {
                                move_focus(&mut app);
                                app.stop_recording();
                            } else if mode == "pointer stop" {
                                let bounds = output
                                    .platform_output
                                    .accesskit_update
                                    .as_ref()
                                    .unwrap()
                                    .nodes
                                    .iter()
                                    .find(|(id, _)| *id == stop)
                                    .unwrap()
                                    .1
                                    .bounds()
                                    .unwrap();
                                let pos = egui::pos2(
                                    (bounds.x0 + bounds.x1) as f32 / 2.0,
                                    (bounds.y0 + bounds.y1) as f32 / 2.0,
                                );
                                for pressed in [true, false] {
                                    record_frame_at_size(
                                        &mut app,
                                        &ctx,
                                        size,
                                        vec![
                                            egui::Event::PointerMoved(pos),
                                            egui::Event::PointerButton {
                                                pos,
                                                button: egui::PointerButton::Primary,
                                                pressed,
                                                modifiers: egui::Modifiers::NONE,
                                            },
                                        ],
                                    );
                                }
                            } else {
                                record_frame_at_size(
                                    &mut app,
                                    &ctx,
                                    size,
                                    vec![key(egui::Key::Enter, true), key(egui::Key::Enter, false)],
                                );
                            }
                            for _ in 0..4 {
                                record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            }
                            assert!(app.recorder.as_ref().unwrap().is_stopping());
                            if mode.starts_with("finishing") {
                                move_focus(&mut app);
                            }
                            release.send(()).unwrap();
                            finish_recording(&mut app);
                            if mode.starts_with("result") {
                                if mode == "result focus cleared" {
                                    record_frame_at_size(
                                        &mut app,
                                        &ctx,
                                        size,
                                        vec![
                                            key(egui::Key::Escape, true),
                                            key(egui::Key::Escape, false),
                                        ],
                                    );
                                } else {
                                    move_focus(&mut app);
                                }
                            }
                            for _ in 0..4 {
                                record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            }
                            let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            if matches!(mode, "pointer stop" | "result focus cleared") {
                                assert!(
                                    ctx.memory(|memory| memory.focused()).is_none(),
                                    "completion must not force focus: {mode}"
                                );
                            } else {
                                assert_eq!(
                                    output
                                        .platform_output
                                        .accesskit_update
                                        .as_ref()
                                        .unwrap()
                                        .focus,
                                    other,
                                    "completion preserves navigation: {mode}, empty={empty}, zoom={zoom}, passes={passes}"
                                );
                            }
                            if switched {
                                assert_eq!(app.page, super::super::Page::Soundboard);
                                let record = button(&output, "Record");
                                record_frame_at_size(
                                    &mut app,
                                    &ctx,
                                    size,
                                    vec![
                                        action(Action::Focus, record),
                                        action(Action::Click, record),
                                    ],
                                );
                                for _ in 0..4 {
                                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                }
                                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                assert_eq!(app.page, super::super::Page::Record);
                                assert_eq!(
                                    output.platform_output.accesskit_update.unwrap().focus,
                                    record,
                                    "returning to the page preserves its navigation button rather than the stale capture control"
                                );
                            }
                            assert_eq!(app.take.is_none(), empty);
                            if let Some(take) = &app.take {
                                assert_eq!(take.samples().unwrap().len(), 240);
                            }
                            assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                            assert!(
                                app.recorder.is_none()
                                    && app.recording_save.is_none()
                                    && app.dirty_since.is_none()
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "writes recording stop/finalization focus screenshots"]
fn snapshot_recording_stop_focus() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    struct StoppedTake {
        app: App,
        release: Option<crossbeam_channel::Sender<()>>,
        complete: bool,
    }
    impl eframe::App for StoppedTake {
        fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
            if self.complete
                && ui.ctx().cumulative_frame_nr() >= 16
                && let Some(release) = self.release.take()
            {
                release.send(()).unwrap();
                finish_recording(&mut self.app);
            }
            eframe::App::ui(&mut self.app, ui, frame);
        }
    }
    for (zoom, scale) in [(1.0, "100"), (1.25, "125"), (1.5, "150")] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            for scene in ["finishing", "ready", "partial", "empty", "failed"] {
                let samples = if matches!(scene, "empty" | "failed") {
                    Vec::new()
                } else {
                    vec![0.25; 96_000]
                };
                let (recorder, release) = Recorder::delayed_writer_for_test(&samples);
                if matches!(scene, "partial" | "failed") {
                    recorder.report_error_for_test("The recording device disconnected");
                }
                let mut app = App::stopped(Default::default());
                app.page = super::super::Page::Record;
                app.record_source = Source::Computer;
                app.record_output =
                    "Headphones with a long manufacturer and device description".repeat(3);
                app.outputs = vec![app.record_output.clone()];
                app.record_name = "Studio take café".into();
                app.recorder = Some(recorder);
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.zoom_factor = zoom);
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                ctx.enable_accesskit();
                for _ in 0..3 {
                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                }
                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                let stop = *output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::Button && node.label() == Some("Stop recording")
                    })
                    .map(|(id, _)| id)
                    .unwrap();
                let mut stopped = StoppedTake {
                    app,
                    release: Some(release),
                    complete: scene != "finishing",
                };
                let mut events = vec![Vec::new(); 3];
                events.push(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
                    target_tree: TreeId::ROOT,
                    target_node: stop,
                    data: None,
                })]);
                events.extend(vec![Vec::new(); 6]);
                let press = vec![
                    egui::Event::Key {
                        key: egui::Key::Space,
                        physical_key: Some(egui::Key::Space),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::Text(" ".into()),
                ];
                events.push(press.clone());
                events.extend(vec![Vec::new(); 5]);
                events.extend(vec![press; 3]);
                events.extend(vec![Vec::new(); 3]);
                let image = super::super::snapshot::snapshot_with_events(
                    &mut stopped,
                    &format!("record-stop-{scene}-{scale}-{theme}"),
                    size,
                    zoom,
                    dark,
                    events,
                );
                println!("SNAPSHOT {}", image.display());
                assert_eq!(stopped.app.record_name, "Studio take café");
                assert!(stopped.app.recording_save.is_none() && stopped.app.dirty_since.is_none());
                if scene == "finishing" {
                    assert!(stopped.app.recorder.as_ref().unwrap().is_stopping());
                    stopped.release.take().unwrap().send(()).unwrap();
                    finish_recording(&mut stopped.app);
                } else {
                    assert!(stopped.app.recorder.is_none());
                    assert_eq!(stopped.app.take.is_none(), samples.is_empty());
                }
            }
        }
    }
}

#[test]
fn discarding_a_take_restores_record_focus_without_repeating_the_action() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for zoom in [1.0, 1.25, 1.5] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for dark in [true, false] {
            for passes in [1, 2] {
                for source in [Source::Microphone, Source::Computer] {
                    for activation in ["enter", "space", "accessible", "pointer"] {
                        let mut app = App::stopped(Default::default());
                        app.page = super::super::Page::Record;
                        app.inputs = vec!["Monitor of Test output".into()];
                        app.record_source = source;
                        app.settings.microphone = "Missing recording-focus test microphone".into();
                        app.record_output = "Missing recording-focus test output".into();
                        app.take = Recorder::from_samples_for_test(&[0.25; 480])
                            .finish()
                            .unwrap()
                            .map(Arc::new);
                        let original = serde_json::to_value(&app.settings).unwrap();
                        let ctx = egui::Context::default();
                        ctx.options_mut(|options| {
                            options.max_passes = passes.try_into().unwrap();
                            options.zoom_factor = zoom;
                        });
                        ctx.set_visuals(if dark {
                            egui::Visuals::dark()
                        } else {
                            egui::Visuals::light()
                        });
                        widgets::configure_text_styles(&ctx);
                        ctx.enable_accesskit();
                        let action = |action, target_node| {
                            egui::Event::AccessKitActionRequest(ActionRequest {
                                action,
                                target_tree: TreeId::ROOT,
                                target_node,
                                data: None,
                            })
                        };
                        let key = |key, pressed| egui::Event::Key {
                            key,
                            physical_key: Some(key),
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        };
                        for _ in 0..3 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        let discard = *output
                            .platform_output
                            .accesskit_update
                            .unwrap()
                            .nodes
                            .iter()
                            .find(|(_, node)| {
                                node.role() == Role::Button && node.label() == Some("Discard take")
                            })
                            .map(|(id, _)| id)
                            .unwrap();
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![action(Action::Focus, discard)],
                        );
                        for _ in 0..4 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        let held = if activation == "space" {
                            egui::Key::Space
                        } else {
                            egui::Key::Enter
                        };
                        if activation == "pointer" {
                            let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            let bounds = output
                                .platform_output
                                .accesskit_update
                                .unwrap()
                                .nodes
                                .iter()
                                .find(|(id, _)| *id == discard)
                                .unwrap()
                                .1
                                .bounds()
                                .unwrap();
                            let pos = egui::pos2(
                                (bounds.x0 + bounds.x1) as f32 / 2.0,
                                (bounds.y0 + bounds.y1) as f32 / 2.0,
                            );
                            for pressed in [true, false] {
                                record_frame_at_size(
                                    &mut app,
                                    &ctx,
                                    size,
                                    vec![
                                        egui::Event::PointerMoved(pos),
                                        egui::Event::PointerButton {
                                            pos,
                                            button: egui::PointerButton::Primary,
                                            pressed,
                                            modifiers: egui::Modifiers::NONE,
                                        },
                                    ],
                                );
                            }
                        } else {
                            let events = if activation == "accessible" {
                                vec![action(Action::Click, discard)]
                            } else {
                                vec![key(held, true)]
                            };
                            record_frame_at_size(&mut app, &ctx, size, events);
                        }
                        for _ in 0..4 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                        let (record, node) = tree
                            .nodes
                            .iter()
                            .find(|(_, node)| {
                                node.role() == Role::Button && node.label() == Some("⏺  Record")
                            })
                            .unwrap();
                        let record = *record;
                        if activation == "pointer" {
                            assert_ne!(
                                tree.focus, record,
                                "pointer discards do not request keyboard focus"
                            );
                        } else {
                            assert_eq!(
                                tree.focus, record,
                                "discard returns to Record: {activation}, zoom={zoom}, passes={passes}"
                            );
                        }
                        let bounds = node.bounds().unwrap();
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                        );
                        if activation != "pointer" {
                            assert!(output.shapes.iter().any(|shape| shape.clip_rect.contains_rect(rect)
                                && matches!(&shape.shape, egui::Shape::Rect(shape) if shape.rect.intersects(rect))));
                        }
                        if matches!(activation, "enter" | "space") {
                            for _ in 0..3 {
                                record_frame_at_size(&mut app, &ctx, size, vec![key(held, true)]);
                                assert_eq!(
                                    app.record_status.0, "Take discarded",
                                    "held activation must not start a new recording"
                                );
                            }
                            record_frame_at_size(&mut app, &ctx, size, vec![key(held, false)]);
                        }
                        let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        let next = *output
                            .platform_output
                            .accesskit_update
                            .unwrap()
                            .nodes
                            .iter()
                            .find(|(_, node)| {
                                node.role() == Role::Button
                                    && node.label()
                                        == Some(if source == Source::Microphone {
                                            "Computer audio"
                                        } else {
                                            "Microphone"
                                        })
                            })
                            .map(|(id, _)| id)
                            .unwrap();
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![action(Action::Focus, next)],
                        );
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![key(egui::Key::Enter, true), key(egui::Key::Enter, false)],
                        );
                        assert!(
                            app.record_source != source,
                            "a fresh activation remains usable"
                        );
                        assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                        assert!(
                            app.take.is_none()
                                && app.recorder.is_none()
                                && app.recording_save.is_none()
                                && app.dirty_since.is_none()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn recording_saves_keep_focus_through_progress_success_and_failure() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for zoom in [1.0, 1.25, 1.5] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for dark in [true, false] {
            for passes in [1, 2] {
                for source in [Source::Microphone, Source::Computer] {
                    for scene in ["wav", "failed", "add-enter", "add-space", "add-accessible"] {
                        for timing in [
                            "before progress",
                            "after progress",
                            "focus moved",
                            "page switched",
                            "focus queued",
                            "page queued",
                        ] {
                            let dir = tempfile::tempdir().unwrap();
                            let saved = dir.path().join("saved.wav");
                            if scene == "failed" {
                                std::fs::create_dir(&saved).unwrap();
                            }
                            let mut app = App::stopped(Default::default());
                            app.page = super::super::Page::Record;
                            app.record_source = source;
                            app.settings.microphone =
                                "Missing recording-focus test microphone".into();
                            app.record_output = "Missing recording-focus test output".into();
                            app.record_name = "Recording keyboard focus fixture".into();
                            let take = Arc::new(
                                Recorder::from_samples_for_test(&[0.25; 480])
                                    .finish()
                                    .unwrap()
                                    .unwrap(),
                            );
                            app.take = Some(Arc::clone(&take));
                            let original = app.settings.clone();
                            let ctx = egui::Context::default();
                            ctx.options_mut(|options| {
                                options.max_passes = passes.try_into().unwrap();
                                options.zoom_factor = zoom;
                            });
                            ctx.set_visuals(if dark {
                                egui::Visuals::dark()
                            } else {
                                egui::Visuals::light()
                            });
                            widgets::configure_text_styles(&ctx);
                            ctx.enable_accesskit();
                            let action = |action, target_node| {
                                egui::Event::AccessKitActionRequest(ActionRequest {
                                    action,
                                    target_tree: TreeId::ROOT,
                                    target_node,
                                    data: None,
                                })
                            };
                            let key = |key, pressed| egui::Event::Key {
                                key,
                                physical_key: Some(key),
                                pressed,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            };
                            let button = |output: &egui::FullOutput, label: &str| {
                                *output
                                    .platform_output
                                    .accesskit_update
                                    .as_ref()
                                    .unwrap()
                                    .nodes
                                    .iter()
                                    .find(|(_, node)| {
                                        node.role() == Role::Button && node.label() == Some(label)
                                    })
                                    .map(|(id, _)| id)
                                    .unwrap()
                            };
                            for _ in 0..3 {
                                record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            }
                            let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            let origin = button(
                                &output,
                                if scene.starts_with("add") {
                                    "Add to soundboard"
                                } else {
                                    "Save WAV…"
                                },
                            );
                            record_frame_at_size(
                                &mut app,
                                &ctx,
                                size,
                                vec![action(Action::Focus, origin)],
                            );
                            for _ in 0..4 {
                                record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            }
                            let held = if scene == "add-space" {
                                egui::Key::Space
                            } else {
                                egui::Key::Enter
                            };
                            if scene.starts_with("add") {
                                let events = if scene == "add-accessible" {
                                    vec![action(Action::Click, origin)]
                                } else {
                                    vec![key(held, true)]
                                };
                                record_frame_at_size(&mut app, &ctx, size, events);
                            } else {
                                app.start_recording_save(
                                    RecordingDestination::Wav(saved.clone()),
                                    &ctx,
                                );
                            }
                            assert!(app.recording_save.is_some());
                            let mut held_active = matches!(scene, "add-enter" | "add-space");
                            let mut other_focus = None;
                            if timing != "before progress" {
                                for _ in 0..4 {
                                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                }
                                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                let tree =
                                    output.platform_output.accesskit_update.as_ref().unwrap();
                                let (progress, node) = tree
                                    .nodes
                                    .iter()
                                    .find(|(_, node)| {
                                        node.role() == Role::Label
                                            && node.value() == Some("Saving recording…")
                                    })
                                    .unwrap();
                                assert_eq!(
                                    tree.focus, *progress,
                                    "saving status owns focus: {scene}, {timing}, zoom={zoom}, passes={passes}"
                                );
                                assert!(!node.is_disabled() && node.supports_action(Action::Focus));
                                for label in ["Add to soundboard", "Save WAV…", "Discard take"] {
                                    let id = button(&output, label);
                                    assert!(
                                        tree.nodes
                                            .iter()
                                            .find(|(node, _)| *node == id)
                                            .unwrap()
                                            .1
                                            .is_disabled()
                                    );
                                }
                                if timing == "after progress" && !held_active {
                                    record_frame_at_size(
                                        &mut app,
                                        &ctx,
                                        size,
                                        vec![key(held, true)],
                                    );
                                    held_active = true;
                                }
                                if matches!(timing, "focus moved" | "page switched") {
                                    let target = button(
                                        &output,
                                        if timing == "focus moved" {
                                            "Mute"
                                        } else {
                                            "Soundboard"
                                        },
                                    );
                                    let mut events = vec![action(Action::Focus, target)];
                                    if timing == "page switched" {
                                        events.push(action(Action::Click, target));
                                    }
                                    record_frame_at_size(&mut app, &ctx, size, events);
                                    for _ in 0..4 {
                                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                                    }
                                    other_focus = Some(target);
                                }
                            }
                            finish_recording_save_with_context(&mut app, &ctx);
                            if matches!(timing, "focus queued" | "page queued") {
                                let target = button(
                                    &output,
                                    if timing == "focus queued" {
                                        "Mute"
                                    } else {
                                        "Soundboard"
                                    },
                                );
                                let mut events = vec![action(Action::Focus, target)];
                                if timing == "page queued" {
                                    events.push(action(Action::Click, target));
                                }
                                record_frame_at_size(&mut app, &ctx, size, events);
                                other_focus = Some(target);
                            }
                            for _ in 0..5 {
                                record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            }
                            let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                            let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                            let target = other_focus.unwrap_or_else(|| {
                                if scene == "failed" {
                                    origin
                                } else {
                                    button(&output, "⏺  Record")
                                }
                            });
                            assert_eq!(
                                tree.focus, target,
                                "completion keeps the intended focus: {scene}, {timing}, zoom={zoom}, passes={passes}"
                            );
                            if other_focus.is_none() {
                                let bounds = tree
                                    .nodes
                                    .iter()
                                    .find(|(id, _)| *id == target)
                                    .unwrap()
                                    .1
                                    .bounds()
                                    .unwrap();
                                let rect = egui::Rect::from_min_max(
                                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                                );
                                assert!(output.shapes.iter().any(|shape| shape.clip_rect.contains_rect(rect)
                                    && matches!(&shape.shape, egui::Shape::Rect(shape) if shape.rect.intersects(rect))));
                            }
                            assert_eq!(
                                app.page,
                                if matches!(timing, "page switched" | "page queued") {
                                    super::super::Page::Soundboard
                                } else {
                                    super::super::Page::Record
                                }
                            );
                            let status = app.record_status.clone();
                            if held_active {
                                let flags = ctx.data(|data| {
                                    data.get_temp::<(bool, bool)>(egui::Id::new((
                                        "held-activation",
                                        ctx.viewport_id(),
                                    )))
                                });
                                assert_eq!(
                                    flags,
                                    Some((held == egui::Key::Enter, held == egui::Key::Space)),
                                    "guard the held key before replaying it"
                                );
                                for _ in 0..3 {
                                    let output = record_frame_at_size(
                                        &mut app,
                                        &ctx,
                                        size,
                                        vec![key(held, true)],
                                    );
                                    assert_eq!(
                                        output.platform_output.accesskit_update.unwrap().focus,
                                        target
                                    );
                                    assert_eq!(app.record_status, status);
                                    assert!(app.recorder.is_none() && app.recording_save.is_none());
                                }
                                record_frame_at_size(&mut app, &ctx, size, vec![key(held, false)]);
                            }
                            let mut expected = original;
                            if scene == "failed" {
                                assert!(Arc::ptr_eq(app.take.as_ref().unwrap(), &take));
                                assert!(
                                    take.samples()
                                        .unwrap()
                                        .iter()
                                        .all(|sample| (*sample - 0.25).abs() < 0.001)
                                );
                                assert!(saved.is_dir() && app.record_status.1 == RED);
                            } else {
                                assert!(app.take.is_none() && take.samples().is_err());
                                let path = if scene.starts_with("add") {
                                    assert_eq!(app.settings.sounds.len(), 1);
                                    let path = app.settings.sounds[0].path.clone();
                                    expected.sounds.push(Pad::new(path.clone()));
                                    path
                                } else {
                                    saved.clone()
                                };
                                let samples = crate::decode::load_clip(&path).unwrap();
                                assert_eq!(samples.len(), 240);
                                assert!(
                                    samples.iter().all(|sample| (*sample - 0.25).abs() < 0.001)
                                );
                                if scene.starts_with("add") {
                                    std::fs::remove_file(path).unwrap();
                                }
                                assert_eq!(app.record_status.1, GREEN);
                            }
                            assert_eq!(
                                serde_json::to_value(&app.settings).unwrap(),
                                serde_json::to_value(&expected).unwrap()
                            );
                            assert_eq!(app.dirty_since.is_some(), scene.starts_with("add"));
                            assert_eq!(app.record_name, "Recording keyboard focus fixture");
                            assert!(
                                app.recorder.is_none()
                                    && app.clip_loads.is_none()
                                    && app.clip_import.is_none()
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn disconnected_recording_saves_return_focus_to_the_name_for_retry() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for dark in [true, false] {
        for passes in [1, 2] {
            let mut app = App::stopped(Default::default());
            app.page = super::super::Page::Record;
            let take = Arc::new(
                Recorder::from_samples_for_test(&[0.25; 480])
                    .finish()
                    .unwrap()
                    .unwrap(),
            );
            app.take = Some(Arc::clone(&take));
            let (done, job) = crossbeam_channel::bounded(1);
            app.recording_save = Some(RecordingSave {
                job,
                add_to_board: false,
                page: None,
            });
            app.record_status = ("Saving recording…".into(), CYAN);
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            ctx.enable_accesskit();
            for _ in 0..3 {
                short_record_frame(&mut app, &ctx, Vec::new());
            }
            let output = short_record_frame(&mut app, &ctx, Vec::new());
            let status = *output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::Label && node.value() == Some("Saving recording…")
                })
                .map(|(id, _)| id)
                .unwrap();
            short_record_frame(
                &mut app,
                &ctx,
                vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
                    target_tree: TreeId::ROOT,
                    target_node: status,
                    data: None,
                })],
            );
            drop(done);
            app.poll_recording_save(&ctx);
            for _ in 0..4 {
                short_record_frame(&mut app, &ctx, Vec::new());
            }
            let output = short_record_frame(&mut app, &ctx, Vec::new());
            let tree = output.platform_output.accesskit_update.unwrap();
            let name = *tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::TextInput && node.value() == Some("Mic recording")
                })
                .map(|(id, _)| id)
                .unwrap();
            assert_eq!(tree.focus, name);
            assert!(Arc::ptr_eq(app.take.as_ref().unwrap(), &take));
            assert!(app.record_status.0.contains("stopped unexpectedly"));
            assert!(
                app.recording_save.is_none() && app.recorder.is_none() && app.dirty_since.is_none()
            );
        }
    }
}

#[test]
#[ignore = "writes recording focus-transition screenshots"]
fn snapshot_recording_focus_transitions() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    struct Transition {
        app: App,
        start: Option<RecordingDestination>,
        complete: bool,
    }
    impl eframe::App for Transition {
        fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
            if ui.ctx().cumulative_frame_nr() >= 10
                && let Some(destination) = self.start.take()
            {
                self.app.start_recording_save(destination, ui.ctx());
            }
            if self.complete
                && ui.ctx().cumulative_frame_nr() >= 16
                && self.app.recording_save.is_some()
            {
                finish_recording_save_with_context(&mut self.app, ui.ctx());
            }
            eframe::App::ui(&mut self.app, ui, frame);
        }
    }
    for (zoom, scale) in [(1.0, "100"), (1.25, "125"), (1.5, "150")] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            for scene in ["discarded", "saving", "saved", "failed"] {
                let dir = tempfile::tempdir().unwrap();
                let blocked = dir.path().join("blocked.wav");
                if scene == "failed" {
                    std::fs::create_dir(&blocked).unwrap();
                }
                let mut app = App::stopped(Default::default());
                app.page = super::super::Page::Record;
                app.record_source = Source::Computer;
                app.record_output =
                    "Headphones with a long manufacturer and device description".repeat(3);
                app.outputs = vec![app.record_output.clone()];
                app.record_name = "Keyboard focused take".into();
                app.take = Recorder::from_samples_for_test(&vec![0.25; 96_000])
                    .finish()
                    .unwrap()
                    .map(Arc::new);
                app.record_status = ("Take ready".into(), GREEN);
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.zoom_factor = zoom);
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                widgets::configure_text_styles(&ctx);
                ctx.enable_accesskit();
                for _ in 0..3 {
                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                }
                let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                let label = match scene {
                    "discarded" => "Discard take",
                    "failed" => "Save WAV…",
                    _ => "Add to soundboard",
                };
                let target = *output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
                    .map(|(id, _)| id)
                    .unwrap();
                let mut transition = Transition {
                    app,
                    start: (scene == "failed").then_some(RecordingDestination::Wav(blocked)),
                    complete: matches!(scene, "saved" | "failed"),
                };
                let mut events = vec![Vec::new(); 3];
                events.push(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
                    target_tree: TreeId::ROOT,
                    target_node: target,
                    data: None,
                })]);
                events.extend(vec![Vec::new(); 6]);
                let press = egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                };
                events.push(vec![press.clone()]);
                events.extend(vec![Vec::new(); 5]);
                events.extend(vec![vec![press]; 3]);
                events.extend(vec![Vec::new(); 3]);
                let image = super::super::snapshot::snapshot_with_events(
                    &mut transition,
                    &format!("record-transition-{scene}-{scale}-{theme}"),
                    size,
                    zoom,
                    dark,
                    events,
                );
                println!("SNAPSHOT {}", image.display());
                assert!(transition.app.recorder.is_none());
                match scene {
                    "discarded" => assert!(
                        transition.app.take.is_none()
                            && transition.app.record_status.0 == "Take discarded"
                    ),
                    "saving" => {
                        assert!(
                            transition.app.take.is_some()
                                && transition.app.recording_save.is_some()
                        );
                        finish_recording_save(&mut transition.app);
                    }
                    "saved" => assert!(
                        transition.app.take.is_none() && transition.app.record_status.1 == GREEN
                    ),
                    _ => assert!(
                        transition.app.take.is_some()
                            && transition.app.recording_save.is_none()
                            && transition.app.record_status.1 == RED
                    ),
                }
                for pad in &transition.app.settings.sounds {
                    std::fs::remove_file(&pad.path).unwrap();
                }
            }
        }
    }
}

#[test]
fn recording_failures_keep_full_details_and_recovery_controls_in_a_short_window() {
    for stage in ["save", "partial", "empty", "finishing"] {
        for dark in [true, false] {
            let (mut app, release, message) = recording_failure(stage);
            assert!(
                app.record_status.0.contains(&message),
                "{stage} must preserve the cause beyond a long filename"
            );
            let ctx = egui::Context::default();
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            ctx.enable_accesskit();
            let draw = |app: &mut App, events| short_record_frame(app, &ctx, events);
            let first = draw(&mut app, Vec::new());
            assert!(
                first
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|(_, node)| node.value() == Some(app.record_status.0.as_str())),
                "the full details are available to screen readers"
            );
            let output = draw(&mut app, Vec::new());
            let rect = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == app.record_status.0 => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .expect("the recording status is drawn");
            assert!(
                rect.right() <= 700.0 && rect.bottom() <= 420.0,
                "the status fits the minimum window"
            );
            let control = if stage == "empty" {
                "⏺  Record"
            } else if stage == "finishing" {
                "Finishing your take…"
            } else {
                "Save WAV…"
            };
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == control && text.visual_bounding_rect().bottom() <= 420.0)), "{stage} recovery controls stay visible");
            draw(&mut app, vec![egui::Event::PointerMoved(rect.center())]);
            let mut tooltip = false;
            for _ in 0..6 {
                let output = draw(&mut app, Vec::new());
                let details = output.shapes.iter().filter(|shape| matches!(&shape.shape,
                    egui::Shape::Text(text) if text.galley.text() == app.record_status.0 && text.galley.rows.len() > 1)).count();
                assert!(details <= 1, "the status shows one tooltip");
                tooltip |= details == 1;
            }
            assert!(tooltip, "{stage} exposes the full details on hover");
            if let Some(release) = release {
                release.send(()).unwrap();
                finish_recording(&mut app);
                assert!(
                    app.take
                        .as_ref()
                        .unwrap()
                        .warning()
                        .unwrap()
                        .contains(&message)
                );
            }
            if stage == "save" {
                assert_eq!(
                    app.take.as_ref().unwrap().samples().unwrap().len(),
                    240,
                    "the take survives the failed save"
                );
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("retried.wav");
                app.start_recording_save(RecordingDestination::Wav(path.clone()), &ctx);
                finish_recording_save(&mut app);
                assert!(app.take.is_none());
                assert_eq!(crate::decode::load_clip(&path).unwrap().len(), 240);
                assert_eq!(app.record_status, ("Saved retried.wav".into(), GREEN));
            }
        }
    }
}

#[test]
#[ignore = "writes recording-error screenshots"]
fn snapshot_recording_error_details() {
    for stage in ["save", "partial"] {
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            let (mut app, _, _) = recording_failure(stage);
            let image = super::super::snapshot::snapshot(
                &mut app,
                &format!("record-{stage}-error-{theme}"),
                egui::vec2(700.0, 420.0),
                1.25,
                dark,
            );
            println!("SNAPSHOT {}", image.display());
            let ctx = egui::Context::default();
            short_record_frame(&mut app, &ctx, Vec::new());
            let output = short_record_frame(&mut app, &ctx, Vec::new());
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == app.record_status.0 => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            let image = super::super::snapshot::snapshot_with_events(
                &mut app,
                &format!("record-{stage}-error-details-{theme}"),
                egui::vec2(700.0, 420.0),
                1.25,
                dark,
                vec![vec![egui::Event::PointerMoved(pos)]],
            );
            println!("SNAPSHOT {}", image.display());
        }
    }
}

#[test]
fn failed_background_recording_saves_keep_the_take_for_retry() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("blocked.wav");
    std::fs::create_dir(&blocked).unwrap();
    let mut app = App::stopped(crate::config::Settings::default());
    let take = Arc::new(
        Recorder::from_samples_for_test(&[0.25; 480])
            .finish()
            .unwrap()
            .unwrap(),
    );
    app.take = Some(Arc::clone(&take));
    let ctx = egui::Context::default();
    app.start_recording_save(RecordingDestination::Wav(blocked.clone()), &ctx);
    app.run_command(&ctx, super::super::Command::Quit);
    assert!(app.confirm_quit && !app.quitting);
    finish_recording_save(&mut app);
    assert!(
        !app.confirm_quit && !app.quitting,
        "a failed save cancels the pending quit"
    );
    assert!(Arc::ptr_eq(app.take.as_ref().unwrap(), &take));
    assert_eq!(take.samples().unwrap().len(), 240);
    assert!(blocked.is_dir());
    assert_eq!(app.record_status.1, RED);

    let saved = dir.path().join("saved.wav");
    let duplicate = dir.path().join("duplicate.wav");
    app.start_recording_save(RecordingDestination::Wav(saved.clone()), &ctx);
    app.start_recording_save(RecordingDestination::Wav(duplicate.clone()), &ctx);
    assert!(app.recording_save.is_some());
    app.run_command(&ctx, super::super::Command::ToggleMute);
    assert!(
        app.settings.mute,
        "microphone controls remain available while saving"
    );
    finish_recording_save(&mut app);
    assert!(app.take.is_none() && app.settings.sounds.is_empty());
    assert_eq!(crate::decode::load_clip(&saved).unwrap().len(), 240);
    assert!(!duplicate.exists(), "one save per take at a time");
    assert_eq!(app.record_status, ("Saved saved.wav".into(), GREEN));
}

#[test]
fn recording_pads_are_added_only_after_the_background_save_succeeds() {
    let mut app = App::stopped(crate::config::Settings::default());
    app.page_name = "Takes".into();
    app.add_board_page();
    let destination = app.board_page();
    app.take = Recorder::from_samples_for_test(&[0.25; 480])
        .finish()
        .unwrap()
        .map(Arc::new);
    app.pad_filter = "old search".into();
    app.start_recording_save(
        RecordingDestination::Soundboard("Background save test".into()),
        &egui::Context::default(),
    );
    assert!(app.recording_save.is_some() && app.settings.sounds.is_empty());
    app.show_board_page(None);
    finish_recording_save(&mut app);
    assert!(app.take.is_none());
    assert_eq!(app.settings.sounds.len(), 1);
    assert_eq!(app.settings.sounds[0].page, destination);
    assert_eq!(app.board_page(), None, "saving must not switch the view");
    let path = &app.settings.sounds[0].path;
    assert_eq!(crate::decode::load_clip(path).unwrap().len(), 240);
    assert!(app.pad_filter.is_empty() && app.dirty_since.is_some());
    assert!(app.record_status.0.starts_with("Added "));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn pending_recording_saves_protect_the_take_and_wait_before_quitting() {
    for outcome in ["saved", "failed", "disconnected", "keep open"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("saved.wav");
        let mut app = App::stopped(crate::config::Settings::default());
        app.page = super::super::Page::Record;
        let take = Arc::new(
            Recorder::from_samples_for_test(&[0.25; 480])
                .finish()
                .unwrap()
                .unwrap(),
        );
        app.take = Some(Arc::clone(&take));
        let (done, job) = crossbeam_channel::bounded(1);
        app.recording_save = Some(RecordingSave {
            job,
            add_to_board: false,
            page: None,
        });
        let ctx = egui::Context::default();
        let click = |app: &mut App, label| {
            board(app, &ctx, Vec::new());
            let pos = pad_title_position(app, &ctx, label);
            for pressed in [true, false] {
                board(
                    app,
                    &ctx,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click(&mut app, "Discard take");
        assert!(
            app.take.is_some(),
            "discard is disabled while the worker uses the take"
        );
        app.poll_recording_save(&ctx);
        assert!(
            app.recording_save.is_some(),
            "polling never waits for disk I/O"
        );
        assert!(app.update_blocker().unwrap().contains("saving"));
        app.run_command(&ctx, super::super::Command::Quit);
        board(&mut app, &ctx, Vec::new());
        let texts = board(&mut app, &ctx, Vec::new());
        assert!(texts.iter().any(|t| t == "Saving before quitting…"));
        assert!(!texts.iter().any(|t| t == "Discard and quit"));
        assert!(!app.quitting);
        if outcome == "keep open" {
            click(&mut app, "Keep OpenMic open");
            assert!(!app.confirm_quit);
        }
        match outcome {
            "saved" | "keep open" => {
                take.save_wav(&path).unwrap();
                done.send(Ok(path)).unwrap();
            }
            "failed" => done
                .send(Err(anyhow::anyhow!("drive disconnected")))
                .unwrap(),
            _ => drop(done),
        }
        app.poll_recording_save(&ctx);
        board(&mut app, &ctx, Vec::new());
        assert!(app.recording_save.is_none());
        assert_eq!(app.quitting, outcome == "saved");
        if matches!(outcome, "failed" | "disconnected") {
            assert_eq!(app.record_status.1, RED);
            assert!(!app.confirm_quit);
            assert_eq!(app.take.as_ref().unwrap().samples().unwrap().len(), 240);
        } else {
            assert!(app.take.is_none());
        }
    }
}

#[test]
#[ignore = "writes background-save screenshots"]
fn snapshot_recording_save() {
    let mut app = App::stopped(crate::config::Settings::default());
    app.page = super::super::Page::Record;
    app.take = Recorder::from_samples_for_test(&vec![0.25; 96_000])
        .finish()
        .unwrap()
        .map(Arc::new);
    let (_done, job) = crossbeam_channel::bounded(1);
    app.recording_save = Some(RecordingSave {
        job,
        add_to_board: false,
        page: None,
    });
    app.record_status = ("Saving recording…".into(), CYAN);
    for quitting in [false, true] {
        if quitting {
            app.run_command(&egui::Context::default(), super::super::Command::Quit);
        }
        let name = if quitting {
            "record-save-before-quit"
        } else {
            "record-saving"
        };
        let path =
            super::super::snapshot::snapshot(&mut app, name, egui::vec2(700.0, 420.0), 1.25, true);
        println!("SNAPSHOT {}", path.display());
    }
}

#[test]
fn dropped_files_add_valid_pads_once_and_report_unreadable_files() {
    use eframe::App as _;

    #[derive(Debug)]
    struct Dropped(PathBuf);
    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            std::fs::read(&self.0).map_err(|error| error.to_string())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let existing = wav(dir.path(), "existing.wav", 0.1);
    let first = wav(dir.path(), "first.wav", 0.2);
    let second = wav(dir.path(), "second.wav", 0.3);
    let invalid = dir.path().join("unreadable.wav");
    std::fs::write(&invalid, b"not an audio file").unwrap();
    let mut pad = Pad::new(existing.clone());
    pad.starred = true;
    pad.volume = 0.5;
    pad.hotkey = Some("Ctrl+Alt+1".into());
    let mut app = App::stopped(crate::config::Settings {
        sounds: vec![pad.clone()],
        ..Default::default()
    });
    app.page = super::super::Page::Settings;
    app.pad_filter = "old search".into();
    app.begin_pad_rename(&pad);
    app.renaming_pad.as_mut().unwrap().text = "Keep this name".into();

    let ctx = egui::Context::default();
    let mut frame = eframe::Frame::_new_kittest();
    let _ = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(760.0, 880.0),
            )),
            dropped_files: [&first, &invalid, &existing, &first, &second]
                .into_iter()
                .map(|path| Arc::new(Dropped(path.clone())) as egui::DroppedFileHandle)
                .collect(),
            ..Default::default()
        },
        |ui| app.ui(ui, &mut frame),
    );

    finish_import(&mut app, &ctx);
    pad.name = Some("Keep this name".into());
    assert_eq!(
        app.settings.sounds,
        [pad, Pad::new(first.clone()), Pad::new(second.clone())]
    );
    assert!(app.page == super::super::Page::Soundboard);
    assert!(app.pad_filter.is_empty() && app.renaming_pad.is_none());
    assert!(app.dirty_since.is_some());
    assert_eq!(
        app.sound_status,
        (
            "Added 2 clips · Could not read: unreadable.wav".into(),
            AMBER
        )
    );
    assert!(
        ctx.input(|input| input.raw.dropped_files.is_empty()),
        "consume drops once, even if egui repeats a layout pass"
    );
    let texts = board(&mut app, &ctx, Vec::new());
    assert!(texts.iter().any(|text| text == "first") && texts.iter().any(|text| text == "second"));
    assert_eq!(app.settings.sounds.len(), 3);
    assert!(existing.exists() && first.exists() && second.exists() && invalid.exists());
}

#[test]
fn duplicate_or_unreadable_imports_leave_the_board_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = wav(dir.path(), "existing.wav", 0.1);
    let pad = Pad::new(path.clone());
    let mut app = App::stopped(crate::config::Settings {
        sounds: vec![pad.clone()],
        ..Default::default()
    });
    let ctx = egui::Context::default();

    app.import_sounds(vec![path.clone(), path], &ctx);
    assert_eq!(app.settings.sounds.as_slice(), std::slice::from_ref(&pad));
    assert!(app.dirty_since.is_none());
    assert_eq!(
        app.sound_status,
        ("These clips are already on the soundboard".into(), MUTED)
    );

    app.import_sounds(vec![dir.path().join("missing.wav")], &ctx);
    finish_import(&mut app, &ctx);
    assert_eq!(app.settings.sounds, [pad]);
    assert!(app.dirty_since.is_none());
    assert_eq!(
        app.sound_status,
        ("Could not read: missing.wav".into(), RED)
    );
}

#[test]
fn changed_or_removed_files_are_not_added_from_stale_import_results() {
    for removed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = wav(dir.path(), "edited.wav", 0.1);
        let stale = CachedClip::read(&path, &AtomicBool::new(false)).unwrap();
        let mut app = App::stopped(Default::default());
        let (done, job) = crossbeam_channel::bounded(1);
        app.clip_import = Some(ClipImport {
            pages: Default::default(),
            files: [path.clone()].into(),
            job: Some(job),
            total: 1,
            added: 0,
            invalid: Vec::new(),
            cancel: Arc::default(),
        });
        if removed {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::write(&path, b"changed while importing").unwrap();
        }
        assert!(done.send(Ok(stale)).is_ok());
        let ctx = egui::Context::default();
        app.poll_clip_import(&ctx);
        assert!(app.settings.sounds.is_empty() && app.dirty_since.is_none());
        assert!(app.clip_import.is_none() && !app.clip_cache.contains_key(&path));
        assert_eq!(app.sound_status, ("Could not read: edited.wav".into(), RED));

        wav(dir.path(), "edited.wav", 0.6);
        app.import_sounds(vec![path.clone()], &ctx);
        finish_import(&mut app, &ctx);
        assert_eq!(app.settings.sounds, [Pad::new(path.clone())]);
        assert_eq!(
            app.cached_clip(&path).unwrap().samples.len(),
            28_800,
            "retry imports the replacement duration"
        );
        assert_eq!(app.sound_status, ("Added 1 clip".into(), GREEN));
    }
}

#[test]
fn pending_imports_keep_controls_responsive_and_accept_more_files_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let first = wav(dir.path(), "first.wav", 0.1);
    let second = wav(dir.path(), "second.wav", 0.2);
    let third = wav(dir.path(), "third.wav", 0.3);
    let mut app = App::stopped(crate::config::Settings::default());
    let ctx = egui::Context::default();
    let (done, job) = crossbeam_channel::bounded(1);
    app.clip_import = Some(ClipImport {
        pages: Default::default(),
        files: [first.clone(), second.clone()].into(),
        job: Some(job),
        total: 2,
        added: 0,
        invalid: Vec::new(),
        cancel: Arc::default(),
    });

    app.import_sounds(
        vec![first.clone(), second.clone(), third.clone(), third.clone()],
        &ctx,
    );
    assert!(
        app.settings.sounds.is_empty(),
        "a pending decoder must not be waited on by the UI"
    );
    assert_eq!(
        app.clip_import.as_ref().unwrap().total,
        3,
        "deduplicate both current and queued files"
    );
    app.run_command(&ctx, super::super::Command::ToggleMute);
    assert!(
        app.settings.mute,
        "global microphone controls keep working during an import"
    );

    let clip = CachedClip::read(&first, &AtomicBool::new(false)).unwrap();
    let samples = Arc::clone(&clip.samples);
    assert!(done.send(Ok(clip)).is_ok());
    app.poll_clip_import(&ctx);
    assert_eq!(
        app.settings.sounds,
        [Pad::new(first.clone())],
        "completed clips become available before the whole batch ends"
    );
    assert!(
        Arc::ptr_eq(&app.cached_clip(&first).unwrap().samples, &samples),
        "completed imports warm the playback cache"
    );
    finish_import(&mut app, &ctx);
    assert_eq!(app.settings.sounds, [first, second, third].map(Pad::new));
    assert_eq!(app.sound_status, ("Added 3 clips".into(), GREEN));
}

#[test]
fn soundboard_controls_fit_and_keep_focus_when_text_size_changes() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..12)
        .map(|index| wav(dir.path(), &format!("responsive-{index}.wav"), 0.1))
        .collect();
    let mut controls = vec![
        (Role::Button, "Cancel import"),
        (Role::TextInput, "Search clips"),
        (Role::Button, "Play target"),
        (Role::Button, "Rename target"),
        (Role::CheckBox, "Add target to the strip"),
        (Role::Button, "Remove target"),
    ];
    controls.extend(PLAYBACK);
    let focus = |target_node| {
        egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        })
    };
    let tab = || egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let visible = |output: &egui::FullOutput, target, label: &str, zoom, size: egui::Vec2| {
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        assert_eq!(tree.focus, target, "{label} keeps focus at {zoom}");
        let bounds = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == target)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let rect = egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        );
        assert!(
            rect.right() <= size.x
                && output
                    .shapes
                    .iter()
                    .any(|shape| shape.clip_rect.contains_rect(rect)
                        && match &shape.shape {
                            egui::Shape::Rect(shape) => shape.rect.intersects(rect),
                            egui::Shape::Text(shape) =>
                                shape.visual_bounding_rect().intersects(rect),
                            _ => false,
                        }),
            "{label} is fully visible at {zoom}: {rect:?}"
        );
        if label.ends_with("target") || label == "Add target to the strip" {
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Rect(pad) if (pad.rect.height() - 108.0).abs() < 0.01
                    && pad.rect.contains(rect.center()) && shape.clip_rect.expand(0.5 / zoom).contains_rect(pad.rect))),
                "the whole focused {label} pad fits at {zoom}: {rect:?}; pad/clip={:?}",
                output.shapes.iter().filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(pad) if (pad.rect.height() - 108.0).abs() < 0.01
                        && pad.rect.contains(rect.center()) => Some((pad.rect, shape.clip_rect)), _ => None,
                }).collect::<Vec<_>>());
            let title = output
                .shapes
                .iter()
                .find(|shape| {
                    matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == "target")
                })
                .expect("the focused pad's title is drawn");
            for shape in &output.shapes {
                if shape.clip_rect == title.clip_rect
                    && let egui::Shape::Text(text) = &shape.shape
                {
                    assert!(
                        shape
                            .clip_rect
                            .expand(0.5 / zoom)
                            .contains_rect(text.visual_bounding_rect()),
                        "pad names and details fit instead of cutting off glyphs at {zoom}: {}",
                        text.galley.text()
                    );
                }
            }
        }
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            for assistive in [false, true] {
                let mut app = App::stopped(crate::config::Settings {
                    sounds: paths.iter().cloned().map(Pad::new).collect(),
                    sound_volume: 0.61347,
                    clip_monitor_volume: MONITOR_GAIN,
                    overlap_clips: false,
                    ..Default::default()
                });
                app.page = super::super::Page::Soundboard;
                app.pad_filter = "r".into();
                app.engine = Some(crate::engine::Engine::for_test());
                app.settings.sounds[11].name = Some("target".into());
                for path in &paths {
                    app.cache_clip(
                        path.clone(),
                        CachedClip::read(path, &AtomicBool::new(false)).unwrap(),
                    );
                }
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                widgets::configure_text_styles(&ctx);
                ctx.enable_accesskit();
                app.play_clip(0, &ctx);
                let original = serde_json::to_value(&app.settings).unwrap();
                let playing = app.playing.clone();
                let progress = app.pad_progress.clone();
                let status = app.sound_status.clone();
                let (_done, job) = crossbeam_channel::bounded(1);
                app.clip_import = Some(ClipImport {
                    pages: Default::default(),
                    files: [dir
                        .path()
                        .join("Field recording - extended audience applause.wav")]
                    .into(),
                    job: Some(job),
                    total: 2,
                    added: 1,
                    invalid: Vec::new(),
                    cancel: Arc::default(),
                });
                let mut ids = Vec::new();
                let mut size = egui::vec2(700.0, 420.0);
                for (transition, zoom) in [1.0, 1.25, 1.0, 1.5, 1.0].into_iter().enumerate() {
                    let keep = (transition > 0).then(|| [3, 7, 1, 8][transition - 1]);
                    if let Some(index) = keep {
                        record_frame_at_size(&mut app, &ctx, size, vec![focus(ids[index])]);
                        for _ in 0..8 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                    }
                    ctx.options_mut(|options| options.zoom_factor = zoom);
                    size = egui::vec2(700.0, 420.0) / zoom;
                    for _ in 0..8 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    if let Some(index) = keep {
                        visible(&output, ids[index], controls[index].1, zoom, size);
                    }
                    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                    let top = tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some("Pause responsive-0"))
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap()
                        .y0;
                    let columns = tree
                        .nodes
                        .iter()
                        .filter(|(_, node)| {
                            node.role() == Role::Button
                                && node.label().is_some_and(|label| {
                                    label == "Pause responsive-0"
                                        || label.starts_with("Play responsive-")
                                })
                                && node.bounds().is_some_and(|bounds| bounds.y0 == top)
                        })
                        .count();
                    assert_eq!(
                        columns,
                        if zoom == 1.0 { 3 } else { 2 },
                        "the grid reflows at {zoom}"
                    );
                    for (index, (role, label)) in controls.iter().copied().enumerate() {
                        let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        let target = *output
                            .platform_output
                            .accesskit_update
                            .unwrap()
                            .nodes
                            .iter()
                            .find(|(_, node)| driver::matches(node, role, label))
                            .map(|(id, _)| id)
                            .unwrap_or_else(|| panic!("missing {role:?} {label} at {zoom}"));
                        if ids.len() == index {
                            ids.push(target);
                        } else {
                            assert_eq!(
                                ids[index], target,
                                "{role:?} {label} keeps its identity at {zoom}"
                            );
                        }
                        if assistive {
                            record_frame_at_size(&mut app, &ctx, size, vec![focus(target)]);
                        } else {
                            let mut reached = false;
                            for _ in 0..100 {
                                let output =
                                    record_frame_at_size(&mut app, &ctx, size, vec![tab()]);
                                if output.platform_output.accesskit_update.unwrap().focus == target
                                {
                                    reached = true;
                                    break;
                                }
                            }
                            assert!(
                                reached,
                                "Tab reaches {role:?} {label} at {zoom}; passes={passes}"
                            );
                        }
                        for _ in 0..8 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        visible(
                            &record_frame_at_size(&mut app, &ctx, size, Vec::new()),
                            target,
                            label,
                            zoom,
                            size,
                        );
                        assert_eq!(
                            serde_json::to_value(&app.settings).unwrap(),
                            original,
                            "navigation preserves settings precision"
                        );
                        assert_eq!(app.playing, playing);
                        assert_eq!(app.pad_progress, progress);
                        assert_eq!(app.sound_status, status);
                        assert_eq!(app.pad_filter, "r", "resizing preserves the search query");
                        assert!(
                            app.dirty_since.is_none()
                                && app.clip_loads.is_none()
                                && app.renaming_pad.is_none()
                        );
                        assert!(
                            !app.clip_import
                                .as_ref()
                                .unwrap()
                                .cancel
                                .load(Ordering::Relaxed)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn focused_soundboard_pads_fit_after_height_only_resizing() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..12)
        .map(|index| wav(dir.path(), &format!("responsive-{index}.wav"), 0.1))
        .collect();
    let controls = [
        (Role::Button, "Play target"),
        (Role::Button, "Rename target"),
        (Role::CheckBox, "Add target to the strip"),
        (Role::Button, "Remove target"),
        (Role::TextInput, "target"),
    ];
    let focus = |target_node| {
        egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        })
    };
    let pad_visible = |output: &egui::FullOutput, target, zoom| {
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        assert_eq!(tree.focus, target);
        let bounds = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == target)
            .unwrap()
            .1
            .bounds()
            .unwrap();
        let center = egui::pos2(
            ((bounds.x0 + bounds.x1) * 0.5) as f32,
            ((bounds.y0 + bounds.y1) * 0.5) as f32,
        );
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(pad)
            if (pad.rect.height() - 108.0).abs() < 0.01 && pad.rect.contains(center)
                && shape.clip_rect.expand(0.5 / zoom).contains_rect(pad.rect))
        })
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            for zoom in [1.0, 1.25, 1.5] {
                for (role, label) in controls {
                    let mut app = App::stopped(crate::config::Settings {
                        sounds: paths.iter().cloned().map(Pad::new).collect(),
                        sound_volume: 0.61347,
                        overlap_clips: false,
                        ..Default::default()
                    });
                    app.page = super::super::Page::Soundboard;
                    app.settings.sounds[11].name = Some("target".into());
                    app.pad_filter = "r".into();
                    app.engine = Some(crate::engine::Engine::for_test());
                    for path in &paths {
                        app.cache_clip(
                            path.clone(),
                            CachedClip::read(path, &AtomicBool::new(false)).unwrap(),
                        );
                    }
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| {
                        options.max_passes = passes.try_into().unwrap();
                        options.zoom_factor = zoom;
                    });
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    widgets::configure_text_styles(&ctx);
                    ctx.enable_accesskit();
                    app.play_clip(0, &ctx);
                    let (_done, job) = crossbeam_channel::bounded(1);
                    app.clip_import = Some(ClipImport {
                        pages: Default::default(),
                        files: [dir
                            .path()
                            .join("Field recording - extended audience applause.wav")]
                        .into(),
                        job: Some(job),
                        total: 2,
                        added: 1,
                        invalid: Vec::new(),
                        cancel: Arc::default(),
                    });
                    let original = serde_json::to_value(&app.settings).unwrap();
                    let playing = app.playing.clone();
                    let progress = app.pad_progress.clone();
                    let status = app.sound_status.clone();
                    let mut size = egui::vec2(700.0, 880.0) / zoom;
                    for _ in 0..3 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    let opening = if role == Role::TextInput {
                        "Rename target"
                    } else {
                        label
                    };
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some(opening))
                        .map(|(id, _)| id)
                        .unwrap();
                    record_frame_at_size(&mut app, &ctx, size, vec![focus(target)]);
                    for _ in 0..8 {
                        record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    }
                    if role == Role::TextInput {
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            [true, false]
                                .into_iter()
                                .map(|pressed| egui::Event::Key {
                                    key: egui::Key::Enter,
                                    physical_key: Some(egui::Key::Enter),
                                    pressed,
                                    repeat: false,
                                    modifiers: egui::Modifiers::NONE,
                                })
                                .collect(),
                        );
                        for _ in 0..8 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == role
                                && if role == Role::TextInput {
                                    node.value() == Some(label)
                                } else {
                                    node.label() == Some(label)
                                }
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    for height in [420.0, 880.0, 420.0] {
                        size.y = height / zoom;
                        for _ in 0..8 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        assert!(
                            pad_visible(&output, target, zoom),
                            "the whole focused {label} pad fits after resizing: height={height}, zoom={zoom}, passes={passes}"
                        );
                        assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                        assert_eq!(app.playing, playing);
                        assert_eq!(app.pad_progress, progress);
                        assert_eq!(app.sound_status, status);
                        assert_eq!(app.pad_filter, "r");
                        assert_eq!(
                            app.renaming_pad
                                .as_ref()
                                .map(|edit| (&edit.path, edit.text.as_str())),
                            (role == Role::TextInput).then_some((&paths[11], "target"))
                        );
                        assert!(app.dirty_since.is_none() && app.clip_loads.is_none());
                        assert!(
                            !app.clip_import
                                .as_ref()
                                .unwrap()
                                .cancel
                                .load(Ordering::Relaxed)
                        );
                    }
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    let bounds = output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(id, _)| *id == target)
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    let pointer = egui::pos2(
                        ((bounds.x0 + bounds.x1) * 0.5) as f32,
                        ((bounds.y0 + bounds.y1) * 0.5) as f32,
                    );
                    for (delta, visible) in [(1000.0, false), (-1000.0, true)] {
                        record_frame_at_size(
                            &mut app,
                            &ctx,
                            size,
                            vec![
                                egui::Event::PointerMoved(pointer),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, delta),
                                    modifiers: egui::Modifiers::NONE,
                                    phase: egui::TouchPhase::Move,
                                },
                            ],
                        );
                        for _ in 0..8 {
                            record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        }
                        let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                        assert_eq!(
                            pad_visible(&output, target, zoom),
                            visible,
                            "manual scrolling can leave and return to the focused {label} pad without snapping back; zoom={zoom}, delta={delta}"
                        );
                        assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                        assert_eq!(app.playing, playing);
                        assert_eq!(app.pad_progress, progress);
                        assert_eq!(app.sound_status, status);
                        assert_eq!(app.pad_filter, "r");
                        assert_eq!(
                            app.renaming_pad
                                .as_ref()
                                .map(|edit| (&edit.path, edit.text.as_str())),
                            (role == Role::TextInput).then_some((&paths[11], "target"))
                        );
                        assert!(app.dirty_since.is_none() && app.clip_loads.is_none());
                        assert!(
                            !app.clip_import
                                .as_ref()
                                .unwrap()
                                .cancel
                                .load(Ordering::Relaxed)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn search_keeps_focus_and_query_when_background_clips_and_engine_status_change() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..10)
        .map(|index| wav(dir.path(), &format!("search-{index}.wav"), 0.1))
        .collect();
    let imported = wav(dir.path(), "target-new.wav", 0.1);
    for dark in [true, false] {
        for passes in [1, 2] {
            for scene in [
                "engine starts",
                "engine stops",
                "import fails",
                "import completes",
                "inactive search",
                "recording completes",
                "recording inactive search",
            ] {
                let mut app = App::stopped(crate::config::Settings {
                    sounds: paths.iter().cloned().map(Pad::new).collect(),
                    ..Default::default()
                });
                app.page = super::super::Page::Soundboard;
                app.settings.sounds[0].name = Some("target".into());
                app.pad_filter = "tar".into();
                if scene != "engine starts" {
                    app.engine = Some(crate::engine::Engine::for_test());
                }
                let (done, job) = crossbeam_channel::bounded(1);
                let (save_done, save_job) = crossbeam_channel::bounded(1);
                if scene.starts_with("import") || scene == "inactive search" {
                    app.clip_import = Some(ClipImport {
                        pages: Default::default(),
                        files: [imported.clone()].into(),
                        job: Some(job),
                        total: 1,
                        added: 0,
                        invalid: Vec::new(),
                        cancel: Arc::default(),
                    });
                } else if scene.starts_with("recording") {
                    app.take = Recorder::from_samples_for_test(&[0.25; 480])
                        .finish()
                        .unwrap()
                        .map(Arc::new);
                    app.recording_save = Some(RecordingSave {
                        job: save_job,
                        add_to_board: true,
                        page: None,
                    });
                }
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                ctx.enable_accesskit();
                for _ in 0..3 {
                    board_frame(&mut app, &ctx, Vec::new());
                }
                let output = board_frame(&mut app, &ctx, Vec::new());
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let search = *tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::TextInput && node.placeholder() == Some("Search clips")
                    })
                    .map(|(id, _)| id)
                    .unwrap();
                let focus = if scene.ends_with("inactive search") {
                    *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == Role::Button && node.label() == Some("Soundboard")
                        })
                        .map(|(id, _)| id)
                        .unwrap()
                } else {
                    search
                };
                board_frame(
                    &mut app,
                    &ctx,
                    vec![egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Focus,
                        target_tree: TreeId::ROOT,
                        target_node: focus,
                        data: None,
                    })],
                );
                for _ in 0..3 {
                    board_frame(&mut app, &ctx, Vec::new());
                }
                let mut expected = app.settings.sounds.clone();
                match scene {
                    "engine starts" => app.engine = Some(crate::engine::Engine::for_test()),
                    "engine stops" => app.engine = None,
                    "recording completes" | "recording inactive search" => {
                        save_done.send(Ok(imported.clone())).unwrap();
                        app.poll_recording_save(&ctx);
                        assert!(app.recording_save.is_none() && app.take.is_none());
                        expected.push(Pad::new(imported.clone()));
                    }
                    _ => {
                        let result = if scene == "import fails" {
                            Err(anyhow::anyhow!("unreadable fixture"))
                        } else {
                            Ok(CachedClip::read(&imported, &AtomicBool::new(false)).unwrap())
                        };
                        done.send(result).unwrap();
                        app.poll_clip_import(&ctx);
                        assert!(app.clip_import.is_none());
                        if scene != "import fails" {
                            expected.push(Pad::new(imported.clone()));
                        }
                    }
                }
                let output = board_frame(&mut app, &ctx, Vec::new());
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let current = *tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::TextInput && node.placeholder() == Some("Search clips")
                    })
                    .map(|(id, _)| id)
                    .unwrap();
                assert_eq!(
                    current, search,
                    "search keeps its identity when {scene}; passes={passes}"
                );
                assert_eq!(tree.focus, focus, "the status change leaves focus in place");
                if scene.ends_with("inactive search") {
                    assert!(
                        app.pad_filter.is_empty(),
                        "an inactive filter clears so the imported pad is shown"
                    );
                } else {
                    assert_eq!(app.pad_filter, "tar", "an active query survives {scene}");
                    board_frame(&mut app, &ctx, vec![egui::Event::Text("get".into())]);
                    assert_eq!(
                        app.pad_filter, "target",
                        "typing continues in the search field"
                    );
                }
                assert_eq!(app.settings.sounds, expected);
                assert!(
                    app.playing.is_empty()
                        && app.clip_loads.is_none()
                        && app.renaming_pad.is_none()
                );
            }
        }
    }
}

#[test]
fn headphone_slider_changes_only_the_local_clip_level() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::stopped(crate::config::Settings {
        sounds: vec![Pad::new(wav(dir.path(), "clip.wav", 0.1))],
        sound_volume: 0.75,
        monitor_volume: 0.5,
        clip_monitor_volume: 0.875,
        monitor_clips: true,
        ..Default::default()
    });
    app.page = super::super::Page::Soundboard;
    app.engine = Some(crate::engine::Engine::for_test());
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    for _ in 0..3 {
        board_frame(&mut app, &ctx, vec![]);
    }
    let output = board_frame(&mut app, &ctx, vec![]);
    let tree = output.platform_output.accesskit_update.unwrap();
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::Slider && node.numeric_value() == Some(0.875)
        })
        .unwrap()
        .1
        .bounds()
        .unwrap();
    let pos = egui::pos2(
        (bounds.x0 * 0.75 + bounds.x1 * 0.25) as f32,
        ((bounds.y0 + bounds.y1) * 0.5) as f32,
    );
    for pressed in [true, false] {
        board_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(app.params().clip_monitor_gain < 0.4);
    assert_eq!(app.params().monitor_gain, 0.5);
    assert_eq!(app.params().sound_gain, 0.75);
    assert!(app.settings.monitor_clips && app.dirty_since.is_some());
    let old: crate::config::Settings = serde_json::from_str("{}").unwrap();
    assert_eq!(old.clip_monitor_volume, 1.);
}

#[test]
fn playback_controls_keep_focus_and_numeric_edits_during_status_changes() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let dir = tempfile::tempdir().unwrap();
    let path = wav(dir.path(), "playback-focus.wav", 0.1);
    let imported = wav(dir.path(), "imported.wav", 0.1);
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            for scene in [
                "engine starts",
                "engine stops",
                "import starts",
                "import fails",
                "import completes",
            ] {
                for control in ["slider", "number fraction", "number caret", "overlap"] {
                    let mut app = App::stopped(crate::config::Settings {
                        sounds: vec![Pad::new(path.clone())],
                        sound_volume: 0.61347,
                        overlap_clips: false,
                        ..Default::default()
                    });
                    app.page = super::super::Page::Soundboard;
                    if scene != "engine starts" {
                        app.engine = Some(crate::engine::Engine::for_test());
                    }
                    let (done, job) = crossbeam_channel::bounded(1);
                    let import = ClipImport {
                        pages: Default::default(),
                        files: [imported.clone()].into(),
                        job: Some(job),
                        total: 1,
                        added: 0,
                        invalid: Vec::new(),
                        cancel: Arc::default(),
                    };
                    if matches!(scene, "import fails" | "import completes") {
                        app.clip_import = Some(import);
                    }
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    ctx.enable_accesskit();
                    for _ in 0..3 {
                        board_frame(&mut app, &ctx, Vec::new());
                    }
                    let output = board_frame(&mut app, &ctx, Vec::new());
                    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                    let slider = *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == Role::Slider
                                && node.numeric_value() == Some(f64::from(0.61347f32))
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    let number = *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == Role::SpinButton
                                && node.numeric_value() == Some(f64::from(0.61347f32))
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    let overlap = *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == Role::CheckBox
                                && node.label() == Some("Let clips overlap")
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    let focus = match control {
                        "slider" => slider,
                        "overlap" => overlap,
                        _ => number,
                    };
                    board_frame(
                        &mut app,
                        &ctx,
                        vec![egui::Event::AccessKitActionRequest(ActionRequest {
                            action: Action::Focus,
                            target_tree: TreeId::ROOT,
                            target_node: focus,
                            data: None,
                        })],
                    );
                    for _ in 0..3 {
                        board_frame(&mut app, &ctx, Vec::new());
                    }
                    assert_eq!(
                        app.settings.sound_volume, 0.61347,
                        "focusing preserves saved precision"
                    );
                    assert!(app.dirty_since.is_none());
                    if control.starts_with("number") {
                        board_frame(
                            &mut app,
                            &ctx,
                            vec![key(egui::Key::A, egui::Modifiers::COMMAND)],
                        );
                        let text = if control == "number fraction" {
                            "40."
                        } else {
                            "5%"
                        };
                        let mut events = vec![egui::Event::Text(text.into())];
                        if control == "number caret" {
                            events.push(key(egui::Key::ArrowLeft, egui::Modifiers::NONE));
                        }
                        board_frame(&mut app, &ctx, events);
                        board_frame(&mut app, &ctx, Vec::new());
                        assert_eq!(
                            app.settings.sound_volume,
                            if control == "number fraction" {
                                0.4
                            } else {
                                0.05
                            }
                        );
                    }
                    let mut expected = app.settings.clone();
                    let before = app.settings.sound_volume;
                    match scene {
                        "engine starts" => app.engine = Some(crate::engine::Engine::for_test()),
                        "engine stops" => app.engine = None,
                        "import starts" => {
                            app.clip_import = Some(ClipImport {
                                pages: Default::default(),
                                files: [imported.clone()].into(),
                                job: None,
                                total: 1,
                                added: 0,
                                invalid: Vec::new(),
                                cancel: Arc::default(),
                            })
                        }
                        _ => {
                            let result = if scene == "import fails" {
                                Err(anyhow::anyhow!("unreadable fixture"))
                            } else {
                                Ok(CachedClip::read(&imported, &AtomicBool::new(false)).unwrap())
                            };
                            done.send(result).unwrap();
                            app.poll_clip_import(&ctx);
                            assert!(app.clip_import.is_none());
                            if scene == "import completes" {
                                expected.sounds.push(Pad::new(imported.clone()));
                            }
                        }
                    }
                    let output = board_frame(&mut app, &ctx, Vec::new());
                    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                    for id in [slider, number, overlap] {
                        assert!(
                            tree.nodes.iter().any(|(current, _)| *current == id),
                            "playback controls keep their identity when {scene}; control={control}, passes={passes}"
                        );
                    }
                    assert_eq!(
                        tree.focus, focus,
                        "{scene} keeps {control} focused; passes={passes}"
                    );
                    assert_eq!(
                        serde_json::to_value(&app.settings).unwrap(),
                        serde_json::to_value(&expected).unwrap()
                    );
                    let events = match control {
                        "slider" => vec![key(egui::Key::ArrowRight, egui::Modifiers::NONE)],
                        "overlap" => vec![key(egui::Key::Space, egui::Modifiers::NONE)],
                        _ => vec![
                            egui::Event::Text(
                                if control == "number fraction" {
                                    "5"
                                } else {
                                    "0"
                                }
                                .into(),
                            ),
                            key(egui::Key::Enter, egui::Modifiers::NONE),
                        ],
                    };
                    board_frame(&mut app, &ctx, events);
                    for _ in 0..3 {
                        board_frame(&mut app, &ctx, Vec::new());
                    }
                    match control {
                        "slider" => {
                            assert!(
                                app.settings.sound_volume > before,
                                "the slider still accepts arrow keys"
                            );
                            expected.sound_volume = app.settings.sound_volume;
                        }
                        "overlap" => expected.overlap_clips = true,
                        "number fraction" => expected.sound_volume = 0.405,
                        _ => expected.sound_volume = 0.5,
                    }
                    assert_eq!(
                        serde_json::to_value(&app.settings).unwrap(),
                        serde_json::to_value(&expected).unwrap(),
                        "editing continues at the saved caret after {scene}; control={control}, passes={passes}"
                    );
                    assert_eq!(app.params().sound_gain, expected.sound_volume);
                    assert!(app.dirty_since.is_some());
                    assert!(
                        app.playing.is_empty()
                            && app.clip_loads.is_none()
                            && app.renaming_pad.is_none()
                    );
                }
            }
        }
    }
}

#[test]
fn cancelling_import_keeps_finished_pads_and_discards_late_results() {
    let dir = tempfile::tempdir().unwrap();
    let saved = wav(dir.path(), "saved.wav", 0.1);
    let pending = wav(dir.path(), "pending.wav", 0.2);
    let pad = Pad::new(saved);
    let mut app = App::stopped(crate::config::Settings {
        sounds: vec![pad.clone()],
        ..Default::default()
    });
    app.page = super::super::Page::Soundboard;
    let ctx = egui::Context::default();
    let (done, job) = crossbeam_channel::bounded(1);
    let cancel = Arc::new(AtomicBool::new(false));
    app.clip_import = Some(ClipImport {
        pages: Default::default(),
        files: [pending.clone()].into(),
        job: Some(job),
        total: 2,
        added: 1,
        cancel: Arc::clone(&cancel),
        invalid: Vec::new(),
    });
    assert!(app.update_blocker().is_some());
    board(&mut app, &ctx, Vec::new());
    let pos = pad_title_position(&mut app, &ctx, "Cancel import");
    for pressed in [true, false] {
        board(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }

    assert!(cancel.load(Ordering::Relaxed));
    assert!(app.clip_import.is_some() && app.update_blocker().is_none());
    assert!(
        board(&mut app, &ctx, Vec::new())
            .iter()
            .any(|text| text == "Finishing cancellation…")
    );
    assert_eq!(app.settings.sounds, [pad]);
    assert!(done.send(Err(anyhow::anyhow!("late result"))).is_ok());
    app.poll_clip_import(&ctx);
    assert!(app.clip_import.is_none());
    assert!(app.sound_status.0.starts_with("Import cancelled"));

    app.import_sounds(vec![pending], &ctx);
    finish_import(&mut app, &ctx);
    assert_eq!(
        app.settings.sounds.len(),
        2,
        "a cancelled file can be imported again"
    );
}

#[test]
fn a_new_import_waits_for_cancelled_work_and_keeps_its_own_results() {
    let dir = tempfile::tempdir().unwrap();
    let old = wav(dir.path(), "old.wav", 0.1);
    let next = wav(dir.path(), "next.wav", 0.2);
    let ctx = egui::Context::default();
    for disconnected in [false, true] {
        let mut app = App::stopped(Default::default());
        let (done, job) = crossbeam_channel::bounded(1);
        let cancel = Arc::default();
        app.clip_import = Some(ClipImport {
            pages: Default::default(),
            files: [old.clone()].into(),
            job: Some(job),
            cancel: Arc::clone(&cancel),
            total: 3,
            added: 1,
            invalid: vec!["earlier failure.wav".into()],
        });
        for _ in 0..3 {
            app.cancel_clip_import();
            app.import_sounds(vec![next.clone(), next.clone()], &ctx);
            let import = app.clip_import.as_ref().unwrap();
            assert!(Arc::ptr_eq(&cancel, &import.cancel) && cancel.load(Ordering::Relaxed));
            assert_eq!((import.files.len(), import.files.front()), (1, Some(&next)));
            assert_eq!((import.total, import.added), (1, 0));
            assert!(import.invalid.is_empty());
            assert!(app.settings.sounds.is_empty() && app.update_blocker().is_some());
        }
        if !disconnected {
            assert!(
                done.send(CachedClip::read(&old, &AtomicBool::new(false)))
                    .is_ok()
            );
        }
        drop(done);
        finish_import(&mut app, &ctx);
        assert_eq!(app.settings.sounds, [Pad::new(next.clone())]);
        assert!(
            !app.clip_cache.contains_key(&old),
            "ignore a cancelled import's late success"
        );
        assert!(app.clip_cache.contains_key(&next));
        assert_eq!(app.sound_status, ("Added 1 clip".into(), GREEN));
        assert!(app.update_blocker().is_none());
    }
}

#[test]
fn a_failed_import_worker_does_not_stall_the_rest_of_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let good = wav(dir.path(), "good.wav", 0.1);
    let mut app = App::stopped(crate::config::Settings::default());
    let ctx = egui::Context::default();
    let (done, job) = crossbeam_channel::bounded(1);
    app.clip_import = Some(ClipImport {
        pages: Default::default(),
        files: [dir.path().join("failed.wav"), good.clone()].into(),
        job: Some(job),
        total: 2,
        added: 0,
        invalid: Vec::new(),
        cancel: Arc::default(),
    });
    drop(done);
    finish_import(&mut app, &ctx);
    assert_eq!(app.settings.sounds, [Pad::new(good)]);
    assert_eq!(
        app.sound_status,
        ("Added 1 clip · Could not read: failed.wav".into(), AMBER)
    );
    assert!(app.update_blocker().is_none());
}

#[test]
#[ignore]
fn snapshot_responsive_soundboard_controls() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..12)
        .map(|index| wav(dir.path(), &format!("responsive-{index}.wav"), 0.1))
        .collect();
    for (zoom, scale) in [(1.0, "standard"), (1.25, "medium"), (1.5, "zoomed")] {
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            for scene in ["import", "search", "pad", "playback", "overview", "empty"] {
                if scene == "empty" && zoom != 1.5 {
                    continue;
                }
                let mut app = App::stopped(crate::config::Settings {
                    sounds: if scene == "empty" {
                        Vec::new()
                    } else {
                        paths.iter().cloned().map(Pad::new).collect()
                    },
                    sound_volume: 0.61347,
                    overlap_clips: false,
                    ..Default::default()
                });
                app.page = super::super::Page::Soundboard;
                if scene != "empty" {
                    app.settings.sounds[0].name =
                        Some("Audience applause - extended field recording".into());
                    app.settings.sounds[11].name = Some("target".into());
                    app.engine = Some(crate::engine::Engine::for_test());
                    for path in &paths {
                        app.cache_clip(
                            path.clone(),
                            CachedClip::read(path, &AtomicBool::new(false)).unwrap(),
                        );
                    }
                    app.play_clip(0, &egui::Context::default());
                    app.clip_import = Some(ClipImport {
                        pages: Default::default(),
                        files: [dir
                            .path()
                            .join("Field recording - extended audience applause.wav")]
                        .into(),
                        job: None,
                        total: 2,
                        added: 1,
                        invalid: Vec::new(),
                        cancel: Arc::default(),
                    });
                }
                if scene == "search" {
                    app.pad_filter = "r".into();
                }
                let original = serde_json::to_value(&app.settings).unwrap();
                let size =
                    egui::vec2(700.0, if scene == "overview" { 1000.0 } else { 420.0 }) / zoom;
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.zoom_factor = zoom);
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                widgets::configure_text_styles(&ctx);
                ctx.enable_accesskit();
                for _ in 0..3 {
                    record_frame_at_size(&mut app, &ctx, size, Vec::new());
                }
                let mut events = vec![Vec::new(); 3];
                if !matches!(scene, "overview" | "empty") {
                    let output = record_frame_at_size(&mut app, &ctx, size, Vec::new());
                    let (role, label) = match scene {
                        "import" => (Role::Button, "Cancel import"),
                        "search" => (Role::TextInput, "Search clips"),
                        "pad" => (Role::Button, "Play target"),
                        _ => (Role::SpinButton, "volume"),
                    };
                    let target_node = *output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == role
                                && if role == Role::SpinButton {
                                    node.numeric_value() == Some(f64::from(0.61347f32))
                                } else if role == Role::TextInput {
                                    node.placeholder() == Some(label)
                                } else {
                                    node.label() == Some(label)
                                }
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    events.push(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Focus,
                        target_tree: TreeId::ROOT,
                        target_node,
                        data: None,
                    })]);
                    events.extend(vec![Vec::new(); 8]);
                }
                let image = super::super::snapshot::snapshot_with_events(
                    &mut app,
                    &format!("board-responsive-{scene}-{scale}-{theme}"),
                    size,
                    zoom,
                    dark,
                    events,
                );
                println!("SNAPSHOT {}", image.display());
                assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                assert!(app.dirty_since.is_none());
            }
        }
    }
}

#[test]
#[ignore = "writes focused Soundboard pads after height-only resizing"]
fn snapshot_soundboard_pads_after_resizing() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..12)
        .map(|index| wav(dir.path(), &format!("responsive-{index}.wav"), 0.1))
        .collect();
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        for zoom in [1.0, 1.25, 1.5] {
            for (label, scene) in [
                ("Play target", "play"),
                ("Rename target", "rename"),
                ("Add target to the strip", "star"),
                ("Remove target", "remove"),
                ("Rename target", "edit"),
            ] {
                let mut app = App::stopped(crate::config::Settings {
                    sounds: paths.iter().cloned().map(Pad::new).collect(),
                    sound_volume: 0.61347,
                    overlap_clips: false,
                    ..Default::default()
                });
                app.page = super::super::Page::Soundboard;
                app.settings.sounds[11].name = Some("target".into());
                app.pad_filter = "r".into();
                app.engine = Some(crate::engine::Engine::for_test());
                for path in &paths {
                    app.cache_clip(
                        path.clone(),
                        CachedClip::read(path, &AtomicBool::new(false)).unwrap(),
                    );
                }
                app.play_clip(0, &egui::Context::default());
                app.clip_import = Some(ClipImport {
                    pages: Default::default(),
                    files: [dir
                        .path()
                        .join("Field recording - extended audience applause.wav")]
                    .into(),
                    job: None,
                    total: 2,
                    added: 1,
                    invalid: Vec::new(),
                    cancel: Arc::default(),
                });
                let original = serde_json::to_value(&app.settings).unwrap();
                let playing = app.playing.clone();
                let progress = app.pad_progress.clone();
                let status = app.sound_status.clone();
                let initial = egui::vec2(700.0, 880.0) / zoom;
                let size = egui::vec2(700.0, 420.0) / zoom;
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.zoom_factor = zoom);
                ctx.enable_accesskit();
                for _ in 0..3 {
                    record_frame_at_size(&mut app, &ctx, initial, Vec::new());
                }
                let output = record_frame_at_size(&mut app, &ctx, initial, Vec::new());
                let target = *output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(label))
                    .map(|(id, _)| id)
                    .unwrap();
                let input = |size, events| egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                };
                let mut inputs: Vec<_> = (0..3).map(|_| input(initial, Vec::new())).collect();
                inputs.push(input(
                    initial,
                    vec![egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Focus,
                        target_tree: TreeId::ROOT,
                        target_node: target,
                        data: None,
                    })],
                ));
                inputs.extend((0..8).map(|_| input(initial, Vec::new())));
                if scene == "edit" {
                    inputs.push(input(
                        initial,
                        [true, false]
                            .into_iter()
                            .map(|pressed| egui::Event::Key {
                                key: egui::Key::Enter,
                                physical_key: Some(egui::Key::Enter),
                                pressed,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            })
                            .collect(),
                    ));
                    inputs.extend((0..8).map(|_| input(initial, Vec::new())));
                }
                inputs.extend((0..8).map(|_| input(size, Vec::new())));
                let image = super::super::snapshot::snapshot_with_inputs(
                    &mut app,
                    &format!("board-resize-{scene}-{}-{theme}", (zoom * 100.0) as u32),
                    size,
                    zoom,
                    dark,
                    inputs,
                );
                println!("SNAPSHOT {}", image.display());
                assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                assert_eq!(app.playing, playing);
                assert_eq!(app.pad_progress, progress);
                assert_eq!(app.sound_status, status);
                assert_eq!(app.pad_filter, "r");
                assert_eq!(
                    app.renaming_pad
                        .as_ref()
                        .map(|edit| (&edit.path, edit.text.as_str())),
                    (scene == "edit").then_some((&paths[11], "target"))
                );
                assert!(app.dirty_since.is_none() && app.clip_loads.is_none());
                assert!(
                    !app.clip_import
                        .as_ref()
                        .unwrap()
                        .cancel
                        .load(Ordering::Relaxed)
                );
            }
        }
    }
}

#[test]
#[ignore]
fn snapshot_clip_import() {
    let mut app = App::stopped(crate::config::Settings::default());
    app.page = super::super::Page::Soundboard;
    app.clip_import = Some(ClipImport {
        pages: Default::default(),
        files: [
            PathBuf::from("Field recording - extended audience applause.wav"),
            PathBuf::from("airhorn.wav"),
        ]
        .into(),
        total: 2,
        job: None,
        added: 0,
        invalid: Vec::new(),
        cancel: Arc::default(),
    });
    for (height, name) in [
        (720.0, "soundboard-import"),
        (420.0, "soundboard-import-short"),
    ] {
        let path =
            super::super::snapshot::snapshot(&mut app, name, egui::vec2(700.0, height), 1.25, true);
        println!("SNAPSHOT {}", path.display());
    }
}

#[test]
fn edited_clip_files_refresh_audio_duration_and_trim_waveform() {
    let dir = tempfile::tempdir().unwrap();
    let path = wav(dir.path(), "editable.wav", 0.2);
    let mut app = App::stopped(crate::config::Settings {
        sounds: vec![Pad::new(path.clone())],
        ..Default::default()
    });
    let ctx = egui::Context::default();
    let load = |app: &mut App| {
        app.trim_waveform(&path, &ctx);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.clip_loads.is_some() {
            app.poll_clip_loads(&ctx);
            assert!(
                std::time::Instant::now() < deadline,
                "waveform load did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        app.cached_clip(&path)
            .map(|clip| (Arc::clone(&clip.samples), Arc::clone(&clip.peaks)))
    };
    let (original, original_peaks) = load(&mut app).unwrap();
    assert!(
        Arc::ptr_eq(&original, &load(&mut app).unwrap().0),
        "unchanged files reuse decoded audio"
    );
    assert_eq!(app.pad_length(&path), Some(0.2));

    wav(dir.path(), "editable.wav", 1.0);
    let (longer, longer_peaks) = load(&mut app).unwrap();
    assert_eq!(longer.len(), 48_000);
    assert_eq!(
        original.len(),
        9_600,
        "audio already handed to a playing clip stays intact"
    );
    assert_eq!(app.pad_length(&path), Some(1.0));
    assert!(
        !Arc::ptr_eq(&original_peaks, &longer_peaks),
        "regenerate the old waveform"
    );

    // An edit can keep the length while changing all its samples.
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut silent = std::fs::read(&path).unwrap();
    silent[44..].fill(0);
    std::fs::write(&path, silent).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new().set_modified(modified + std::time::Duration::from_secs(2)),
        )
        .unwrap();
    let (edited, edited_peaks) = load(&mut app).unwrap();
    assert!(edited.iter().all(|&sample| sample == 0.0));
    assert!(
        edited_peaks.iter().all(|&peak| peak == 0.0),
        "same-length edits also refresh the waveform"
    );
    assert!(!Arc::ptr_eq(&longer, &edited));

    std::fs::remove_file(&path).unwrap();
    assert!(
        load(&mut app).is_none(),
        "a removed source must not play stale audio"
    );
    assert!(app.clip_errors.contains_key(&path));
    assert_eq!(app.pad_length(&path), None);
}

#[test]
fn clicking_a_name_edits_it_without_changing_playback() {
    let dir = tempfile::tempdir().unwrap();
    let path = wav(dir.path(), "a.wav", 0.5);
    let mut pad = Pad::new(path.clone());
    pad.starred = true;
    let mut app = App::stopped(crate::config::Settings {
        sounds: vec![pad],
        ..Default::default()
    });
    app.page = super::super::Page::Soundboard;
    let key = clip_key(&path);
    app.playing.push(key);
    let progress = crate::dsp::ClipProgress {
        key,
        fraction: 0.25,
        paused: false,
        duration: 0.5,
    };
    app.pad_progress.insert(key, progress);
    let ctx = egui::Context::default();
    board(&mut app, &ctx, Vec::new());
    let click = |app: &mut App, pos| {
        for pressed in [true, false] {
            board(
                app,
                &ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    };
    for (text, finish, expected) in [
        (" Beep ", Some(egui::Key::Enter), "Beep"),
        ("Cancel", Some(egui::Key::Escape), "Beep"),
        ("Chime", None, "Chime"),
        ("   ", Some(egui::Key::Enter), "a"),
        ("Before Tab", Some(egui::Key::Tab), "Before Tab"),
    ] {
        let name = app.settings.sounds[0].display_name();
        let pos = pad_title_position(&mut app, &ctx, &name);
        click(&mut app, pos);
        assert!(
            app.renaming_pad.is_some(),
            "clicking the title starts an inline edit"
        );
        if finish == Some(egui::Key::Tab) {
            board(
                &mut app,
                &ctx,
                vec![
                    egui::Event::Text(text.into()),
                    egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            for _ in 0..3 {
                board(&mut app, &ctx, Vec::new());
            }
        } else {
            board(&mut app, &ctx, vec![egui::Event::Text(text.into())]);
        }
        if let Some(key) = finish.filter(|key| *key != egui::Key::Tab) {
            board(
                &mut app,
                &ctx,
                [true, false]
                    .into_iter()
                    .map(|pressed| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                    .collect(),
            );
        } else if finish.is_none() {
            click(&mut app, egui::pos2(730.0, 1500.0));
        }
        assert!(app.renaming_pad.is_none());
        assert_eq!(app.settings.sounds[0].display_name(), expected);
        assert_eq!(
            app.sound_status.0, "Ready",
            "renaming never triggers play/pause"
        );
        assert_eq!(app.playing, [key]);
        assert_eq!(app.pad_progress.get(&key), Some(&progress));
        assert!(app.settings.sounds[0].starred);
        assert_eq!(app.settings.sounds[0].path, path);
        assert!(path.exists(), "the file is not renamed");
    }
    assert!(app.dirty_since.is_some(), "the saved label is persisted");
}

#[test]
fn pads_show_their_length_and_search_narrows_a_long_board() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = crate::config::Settings {
        sounds: (0..12)
            .map(|i| {
                crate::config::Pad::new(wav(dir.path(), &format!("clip{i:02}.wav"), 0.5 + i as f32))
            })
            .collect(),
        ..Default::default()
    };
    settings.sounds[3].start = 1.0; // 3.5 s trimmed to 2.5 s
    let mut app = App::stopped(settings);
    app.page = super::super::Page::Soundboard;
    let ctx = egui::Context::default();
    board(&mut app, &ctx, Vec::new());
    app.pad_durations.finish(&ctx);
    let texts = board(&mut app, &ctx, Vec::new());
    assert!(texts.iter().any(|t| t == "WAV · 0.5 s"), "{texts:?}");
    assert!(
        texts.iter().any(|t| t == "WAV · 2.5 s"),
        "the trimmed length"
    );
    assert!(texts.iter().any(|t| t.starts_with("clip11")));

    app.pad_filter = "clip1".into();
    let texts = board(&mut app, &ctx, Vec::new());
    let names: Vec<&String> = texts
        .iter()
        .filter(|t| t.starts_with("clip") && *t != "clip1")
        .collect(); // not the search box
    assert_eq!(
        names,
        ["clip10", "clip11"]
            .map(String::from)
            .iter()
            .collect::<Vec<_>>(),
        "only matches"
    );
    app.settings.sounds[0].name = Some("Beep".into());
    app.pad_filter = "BEEP".into();
    let texts = board(&mut app, &ctx, Vec::new());
    assert!(
        texts.iter().any(|t| t == "Beep"),
        "search finds the saved name"
    );
    assert!(
        !texts.iter().any(|t| t.starts_with("clip")),
        "the old filenames do not match"
    );
}

#[test]
fn dragging_a_pad_onto_another_moves_it_there() {
    let dir = tempfile::tempdir().unwrap();
    let settings = crate::config::Settings {
        sounds: ["a.wav", "b.wav", "c.wav"]
            .map(|n| crate::config::Pad::new(wav(dir.path(), n, 0.2)))
            .to_vec(),
        ..Default::default()
    };
    let mut app = App::stopped(settings);
    app.page = super::super::Page::Soundboard;
    let ctx = egui::Context::default();
    board(&mut app, &ctx, Vec::new());
    let from = pad_title_position(&mut app, &ctx, "a");
    let to = pad_title_position(&mut app, &ctx, "c");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![egui::Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![egui::Event::PointerMoved(from + egui::vec2(20.0, 0.0))],
        vec![egui::Event::PointerMoved(to)],
        vec![egui::Event::PointerMoved(to)],
        vec![button(to, false)],
        Vec::new(),
    ] {
        board(&mut app, &ctx, events);
    }
    let order: Vec<String> = app.settings.sounds.iter().map(Pad::display_name).collect();
    assert_eq!(order, ["b", "c", "a"]);
    assert!(app.dirty_since.is_some(), "the new order is saved");
}

/// Press and release the primary button on the control named `label`.
fn click_label(app: &mut App, ctx: &egui::Context, label: &str) {
    let output = board_frame(app, ctx, Vec::new());
    let tree = output.platform_output.accesskit_update.unwrap();
    let bounds = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label))
        .unwrap_or_else(|| panic!("no control named {label}"))
        .1
        .bounds()
        .unwrap();
    let pos = egui::pos2(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    for pressed in [true, false] {
        board_frame(
            app,
            ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    for _ in 0..3 {
        board_frame(app, ctx, Vec::new());
    }
}

fn paged_app(names: &[&str]) -> (App, egui::Context) {
    let mut app = App::stopped(Default::default());
    app.page = super::super::Page::Soundboard;
    app.settings.sounds = names
        .iter()
        .map(|name| Pad::new(format!("{name}.wav").into()))
        .collect();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    for _ in 0..3 {
        board_frame(&mut app, &ctx, Vec::new());
    }
    (app, ctx)
}

#[test]
fn pages_group_pads_without_touching_the_rest_of_the_board() {
    let (mut app, ctx) = paged_app(&["horn", "song", "clap"]);
    assert!(!board(&mut app, &ctx, Vec::new()).contains(&"All pads".into()));

    // Name a page in its popup and press Enter.
    click_label(&mut app, &ctx, "New page");
    board_frame(&mut app, &ctx, vec![egui::Event::Text("Music".into())]);
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    board_frame(&mut app, &ctx, vec![enter(true)]);
    board_frame(&mut app, &ctx, vec![enter(false)]);
    let music = app.settings.board_pages[0].id;
    assert_eq!(app.settings.board_pages[0].name, "Music");
    assert_eq!(app.settings.board_page, Some(music), "a new page opens");
    let texts = board(&mut app, &ctx, Vec::new());
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("This page is empty"))
    );
    assert!(!texts.contains(&"song".into()));

    // A pad joins the page, and only that page and All pads show it.
    app.set_pad_page(1, Some(music));
    let texts = board(&mut app, &ctx, Vec::new());
    assert!(texts.contains(&"song".into()) && !texts.contains(&"horn".into()));
    click_label(&mut app, &ctx, "All pads");
    assert_eq!(app.settings.board_page, None);
    let texts = board(&mut app, &ctx, Vec::new());
    for name in ["horn", "song", "clap"] {
        assert!(texts.contains(&name.into()), "All pads shows {name}");
    }
    click_label(&mut app, &ctx, "Music");
    assert_eq!(app.settings.board_page, Some(music));

    // Naming an existing page shows it instead of making a twin.
    app.page_name = " music ".into();
    app.show_board_page(None);
    app.add_board_page();
    assert_eq!(app.settings.board_pages.len(), 1);
    assert_eq!(app.board_page(), Some(music));

    // Pages, and which one is open, survive a restart and older files load.
    let saved = serde_json::to_string(&app.settings).unwrap();
    let loaded: crate::config::Settings = serde_json::from_str(&saved).unwrap();
    assert_eq!(loaded.board_pages, app.settings.board_pages);
    assert_eq!(loaded.sounds, app.settings.sounds);
    let old: Pad = serde_json::from_str(r#"{"path":"a.wav"}"#).unwrap();
    assert_eq!(old.page, None);

    // A strip pad elsewhere opens its own page.
    app.reveal_pad(0, &ctx);
    assert_eq!(app.board_page(), None);
    app.show_board_page(Some(music));
    app.reveal_pad(1, &ctx);
    assert_eq!(app.board_page(), Some(music));

    // Deleting a page keeps its pads, and its number can't adopt strays.
    app.delete_board_page(music);
    assert_eq!(app.settings.sounds.len(), 3);
    assert!(app.settings.sounds.iter().all(|pad| pad.page.is_none()));
    assert!(app.settings.board_pages.is_empty() && app.board_page().is_none());
    app.settings.board_page = Some(9);
    assert_eq!(
        app.board_page(),
        None,
        "a missing page falls back to All pads"
    );
}

#[test]
fn dropping_a_pad_on_a_page_name_moves_it_there() {
    let (mut app, ctx) = paged_app(&["horn", "song"]);
    app.settings.board_pages = vec![
        BoardPage {
            id: 1,
            name: "Games".into(),
        },
        BoardPage {
            id: 2,
            name: "Music".into(),
        },
    ];
    for _ in 0..3 {
        board_frame(&mut app, &ctx, Vec::new());
    }
    let output = board_frame(&mut app, &ctx, Vec::new());
    let tree = output.platform_output.accesskit_update.unwrap();
    let center = |label: &str| {
        let node = &tree.nodes.iter().find(|(_, n)| n.label() == Some(label));
        let b = node
            .unwrap_or_else(|| panic!("no control named {label}"))
            .1
            .bounds()
            .unwrap();
        egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
    };
    let play = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .find(|label| label.starts_with("Play") && label.contains("song"))
        .expect("the pad's play button")
        .to_owned();
    let (from, to) = (center(&play), center("Music"));
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    board_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(from), button(from, true)],
    );
    for step in 1..=4 {
        let pos = from + (to - from) * (step as f32 / 4.0);
        board_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
    }
    board_frame(&mut app, &ctx, vec![button(to, false)]);
    let pages: Vec<_> = app.settings.sounds.iter().map(|pad| pad.page).collect();
    assert_eq!(pages, [None, Some(2)]);
    assert_eq!(
        app.settings.board_page, None,
        "dropping doesn't switch pages"
    );
    assert!(app.dirty_since.is_some());

    // Use the same drag gesture to take the pad back off its page.
    let to = center("Unassigned");
    board_frame(
        &mut app,
        &ctx,
        vec![egui::Event::PointerMoved(from), button(from, true)],
    );
    for step in 1..=4 {
        let pos = from + (to - from) * (step as f32 / 4.0);
        board_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
    }
    board_frame(&mut app, &ctx, vec![button(to, false)]);
    assert_eq!(app.settings.sounds[1].page, None);
    assert!(!app.showing_unassigned(), "dropping keeps the current view");
}

#[test]
fn imported_files_land_on_the_page_they_were_dropped_on() {
    let dir = tempfile::tempdir().unwrap();
    let files = ["one", "two"].map(|name| wav(dir.path(), name, 0.05));
    let (mut app, ctx) = paged_app(&["horn"]);
    app.settings.board_pages = vec![BoardPage {
        id: 4,
        name: "Memes".into(),
    }];
    app.show_board_page(Some(4));
    app.import_sounds(files[..1].to_vec(), &ctx);
    // Switching pages while it decodes doesn't redirect it.
    app.show_board_page(None);
    app.import_sounds(files[1..].to_vec(), &ctx);
    finish_import(&mut app, &ctx);
    let pages: Vec<_> = app.settings.sounds.iter().map(|pad| pad.page).collect();
    assert_eq!(pages, [None, Some(4), None]);
}

#[test]
fn empty_boards_accept_pages_and_preserve_legacy_page_names() {
    let (mut app, ctx) = paged_app(&[]);
    click_label(&mut app, &ctx, "New page");
    board_frame(&mut app, &ctx, vec![egui::Event::Text("Music".into())]);
    click_label(&mut app, &ctx, "Create");
    assert_eq!(app.settings.board_pages[0].name, "Music");
    assert_eq!(app.board_page(), Some(1));
    app.settings.board_pages.push(BoardPage {
        id: 2,
        name: "Unassigned".into(),
    });
    click_label(&mut app, &ctx, "Unassigned (page)");
    assert_eq!(app.board_page(), Some(2));
    click_label(&mut app, &ctx, "Unassigned");
    assert!(app.showing_unassigned());
    assert_eq!(app.settings.board_pages[1].name, "Unassigned");
    click_label(&mut app, &ctx, "New page");
    board_frame(&mut app, &ctx, vec![egui::Event::Text(" ALL PADS ".into())]);
    assert!(board(&mut app, &ctx, vec![]).contains(&"That name is in use. Choose another.".into()));
    assert_eq!(app.settings.board_pages.len(), 2);
}

#[test]
fn unassigned_pads_combine_with_search_strip_and_saved_pages() {
    let (mut app, ctx) = paged_app(&["horn", "song", "chord"]);
    app.page_name = "Music".into();
    app.add_board_page();
    let music = app.board_page();
    app.set_pad_page(1, music);
    app.settings.sounds[0].starred = true;
    app.settings.sounds[1].starred = true;
    click_label(&mut app, &ctx, "Unassigned");
    assert!(app.showing_unassigned());
    let texts = board(&mut app, &ctx, vec![]);
    assert!(texts.contains(&"horn".into()) && texts.contains(&"chord".into()));
    assert!(!texts.contains(&"song".into()));
    click_label(&mut app, &ctx, "On strip");
    let texts = board(&mut app, &ctx, vec![]);
    assert!(texts.contains(&"horn".into()) && !texts.contains(&"chord".into()));
    app.pad_filter = "song".into();
    assert!(board(&mut app, &ctx, vec![]).contains(&"No clips match this search.".into()));
    let mut saved = serde_json::to_value(&app.settings).unwrap();
    assert!(App::stopped(serde_json::from_value(saved.clone()).unwrap()).showing_unassigned());
    saved.as_object_mut().unwrap().remove("board_unassigned");
    let old = App::stopped(serde_json::from_value(saved).unwrap());
    assert!(!old.showing_unassigned() && old.pad_matches(&old.settings.sounds[1], ""));
    app.reveal_pad(1, &ctx);
    assert_eq!(app.board_page(), music);
    assert!(!app.showing_unassigned() && app.pad_filter.is_empty());
    assert!(app.pad_matches(&app.settings.sounds[1], ""));
}

#[test]
fn deleted_pages_cannot_adopt_queued_clips_recordings_or_undo() {
    let (mut app, ctx) = paged_app(&["horn"]);
    app.page_name = "Old".into();
    app.add_board_page();
    let old = app.board_page();
    app.set_pad_page(0, old);
    app.remove_clip(0);
    let dir = tempfile::tempdir().unwrap();
    let clip = wav(dir.path(), "import.wav", 0.1);
    app.import_sounds(vec![clip], &ctx);
    let (done, job) = crossbeam_channel::bounded(1);
    app.recording_save = Some(RecordingSave {
        job,
        add_to_board: true,
        page: old,
    });
    app.delete_board_page(old.unwrap());
    app.page_name = "Replacement".into();
    app.add_board_page();
    assert_eq!(app.board_page(), old, "exercise reuse of the deleted ID");
    done.send(Ok(wav(dir.path(), "recording.wav", 0.1)))
        .unwrap();
    finish_recording_save(&mut app);
    finish_import(&mut app, &ctx);
    assert_eq!(app.board_page(), old);
    app.undo_pad_removal(&ctx);
    assert_eq!(app.settings.sounds.len(), 3);
    assert!(app.settings.sounds.iter().all(|pad| pad.page.is_none()));
    assert_eq!(app.board_page(), None, "restored pad should be visible");
}

#[test]
fn requeuing_the_same_file_after_cancel_uses_its_new_page() {
    let dir = tempfile::tempdir().unwrap();
    let clip = wav(dir.path(), "retry.wav", 0.1);
    let (mut app, ctx) = paged_app(&["horn"]);
    app.page_name = "Old".into();
    app.add_board_page();
    app.import_sounds(vec![clip.clone()], &ctx);
    app.cancel_clip_import();
    app.show_board_page(None);
    app.import_sounds(vec![clip.clone()], &ctx);
    finish_import(&mut app, &ctx);
    assert_eq!(app.settings.sounds[1], Pad::new(clip.clone()));
    app.remove_clip(1);
    app.import_sounds(vec![clip], &ctx);
    finish_import(&mut app, &ctx);
    assert!(
        app.removed_pads.is_empty(),
        "re-import retires the old undo entry"
    );
    assert_eq!(app.settings.sounds.len(), 2);
}

#[test]
fn undo_history_is_bounded_and_only_restored_pads_are_saved() {
    let ctx = egui::Context::default();
    let mut app = App::stopped(Default::default());
    app.settings.sounds = (0..21)
        .map(|i| Pad::new(format!("clip-{i}.wav").into()))
        .collect();
    let expected = app.settings.sounds[1..].to_vec();
    for _ in 0..21 {
        app.remove_clip(0);
    }
    let saved = serde_json::to_string(&app.settings).unwrap();
    assert!(!saved.contains("clip-"));
    for _ in 0..21 {
        app.undo_pad_removal(&ctx);
    }
    assert_eq!(app.settings.sounds, expected);
    let saved: crate::config::Settings =
        serde_json::from_value(serde_json::to_value(&app.settings).unwrap()).unwrap();
    assert_eq!(saved.sounds, expected);
}

#[test]
fn undo_restores_pad_edits_and_focus_without_restarting_audio() {
    let (mut app, ctx) = paged_app(&["first", "loop", "last"]);
    app.page_name = "Music".into();
    app.add_board_page();
    let music = app.board_page();
    app.settings.sounds[1] = Pad {
        name: Some("Intro".into()),
        color: PadColor::Violet,
        starred: true,
        looping: true,
        volume: 1.25,
        start: 0.1,
        end: Some(0.5),
        page: music,
        hotkey: Some("Ctrl+Alt+I".into()),
        ..Pad::new("loop.wav".into())
    };
    let before = app.settings.sounds.clone();
    app.engine = Some(crate::engine::Engine::for_test());
    for pad in &before[..2] {
        let clip = crate::dsp::Clip::new(clip_key(&pad.path), Arc::new(vec![0.1; 48000]), 1.);
        app.engine.as_ref().unwrap().play_sound(clip, true);
    }
    app.sync_clip_progress();
    assert_eq!(app.playing.len(), 2);
    click_label(&mut app, &ctx, "Remove Intro");
    assert_eq!(app.playing, [clip_key(&before[0].path)]);
    assert_eq!(app.settings.sounds.len(), 2);
    click_label(&mut app, &ctx, "Unassigned");
    app.pad_filter = "last".into();
    app.dirty_since = None;
    click_label(&mut app, &ctx, "Undo removal");
    assert_eq!(app.settings.sounds, before);
    assert_eq!(app.board_page(), music);
    assert!(app.dirty_since.is_some() && app.pad_filter.is_empty());
    assert_eq!(app.playing, [clip_key(&before[0].path)]);
    assert_eq!(app.engine.as_ref().unwrap().clip_progress().len(), 1);
    assert!(app.clip_loads.is_none() && app.removed_pads.is_empty());
    let tree = board_frame(&mut app, &ctx, vec![])
        .platform_output
        .accesskit_update
        .unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| *id == tree.focus && node.label() == Some("Play Intro"))
    );
}

fn undo_key(repeat: bool) -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed: true,
        repeat,
        modifiers: egui::Modifiers::COMMAND,
    }
}

#[test]
fn keyboard_undo_respects_text_edits_repeats_and_new_shortcut_owners() {
    let (mut app, ctx) = paged_app(&["a", "b", "c"]);
    app.settings.sounds[1].hotkey = Some("Ctrl+Alt+K".into());
    app.settings.sounds[2].hotkey = Some("Ctrl+Alt+J".into());
    app.remove_clip(1);
    app.remove_clip(1);
    app.assign_hotkey(&Binding::Mute, Some("Alt+Ctrl+K".into()));
    app.assign_hotkey(&Binding::Pad("a.wav".into()), Some("Ctrl+Alt+J".into()));
    let search = egui::Id::new("soundboard-search");
    ctx.memory_mut(|m| m.request_focus(search));
    board_frame(&mut app, &ctx, vec![]);
    board_frame(&mut app, &ctx, vec![egui::Event::Text("a".into())]);
    board_frame(&mut app, &ctx, vec![undo_key(false)]);
    assert_eq!(app.removed_pads.len(), 2, "search owns its undo");
    let release = egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    ctx.memory_mut(|m| m.surrender_focus(search));
    board_frame(&mut app, &ctx, vec![release.clone()]);
    board_frame(&mut app, &ctx, vec![undo_key(false)]);
    board_frame(&mut app, &ctx, vec![undo_key(true)]);
    assert_eq!(
        app.removed_pads.len(),
        1,
        "one physical press restores one pad"
    );
    assert_eq!(app.settings.sounds[1].display_name(), "c");
    assert!(app.settings.sounds[1].hotkey.is_none());
    assert_eq!(app.settings.sounds[0].hotkey.as_deref(), Some("Ctrl+Alt+J"));
    board_frame(&mut app, &ctx, vec![release]);
    board_frame(&mut app, &ctx, vec![undo_key(false)]);
    assert_eq!(
        app.settings
            .sounds
            .iter()
            .map(Pad::display_name)
            .collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
    assert!(app.settings.sounds[1].hotkey.is_none());
    assert_eq!(app.settings.hotkeys.mute.as_deref(), Some("Alt+Ctrl+K"));
    assert!(app.sound_status.0.contains("without a shortcut"));
}

#[test]
fn undo_last_pad_is_keyboard_accessible_on_small_boards() {
    for zoom in [1., 1.5] {
        let (mut app, ctx) = paged_app(&["only"]);
        ctx.options_mut(|options| options.zoom_factor = zoom);
        let size = egui::vec2(700., 420.) / zoom;
        app.remove_clip(0);
        let press = |key| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let focused = |app: &mut App, events: Vec<egui::Event>, label: &str| {
            let tree = driver::draw(app, &ctx, size, events)
                .platform_output
                .accesskit_update
                .unwrap();
            tree.nodes
                .iter()
                .find(|(id, node)| *id == tree.focus && node.label() == Some(label))
                .and_then(|(_, node)| node.bounds())
        };
        for _ in 0..4 {
            focused(&mut app, vec![], "");
        }
        assert!(
            (0..32)
                .any(|_| focused(&mut app, vec![press(egui::Key::Tab)], "Undo removal").is_some())
        );
        for _ in 0..5 {
            focused(&mut app, vec![], "");
        }
        let bounds = focused(&mut app, vec![], "Undo removal").unwrap();
        assert!(
            bounds.y0 >= 0. && bounds.y1 <= f64::from(size.y) && bounds.x1 <= f64::from(size.x),
            "{bounds:?} at {zoom}"
        );
        // Removing the last pad focuses Add. Keep Undo visible beside it even at 150%.
        assert!(
            focused(
                &mut app,
                vec![press(egui::Key::Tab)],
                "Add your first clips"
            )
            .is_some()
        );
        for _ in 0..5 {
            focused(&mut app, vec![], "");
        }
        let frame = driver::draw(&mut app, &ctx, size, vec![]);
        assert!(
            frame.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.text() == "Undo removal"
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect())
            )),
            "Undo hidden while Add has focus at {zoom}"
        );
        let mut back = press(egui::Key::Tab);
        if let egui::Event::Key { modifiers, .. } = &mut back {
            *modifiers = egui::Modifiers::SHIFT;
        }
        focused(&mut app, vec![back], "");
        assert!(focused(&mut app, vec![], "Undo removal").is_some());
        focused(&mut app, vec![press(egui::Key::Enter)], "");
        for _ in 0..5 {
            focused(&mut app, vec![], "");
        }
        assert!(focused(&mut app, vec![], "Play only").is_some());
        assert_eq!(app.settings.sounds.len(), 1);
        assert_eq!(app.sound_status.0, "Restored only");
    }
}
