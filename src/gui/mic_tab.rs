//! Voice page: first-run checklist, routing (which devices your voice
//! comes from and goes to), presets and the mic test, and each setting as a
//! row that shows what it does.

use std::time::Duration;

use eframe::egui::{self, ComboBox, RichText};

#[cfg(windows)]
use super::routes::VB_CABLE_URL;
use super::routes::cable_input;
use super::{AMBER, App, CYAN, GREEN, MUTED, VIOLET};
use crate::config;
use crate::denoise::ModelState;
use crate::engine::Engine;
use crate::viz;
use crate::widgets;

/// Platform words for the virtual-cable setup. Linux has no download; it
/// creates and names its own microphone instead.
#[cfg(windows)]
mod text {
    pub const CABLE_STEP: &str = "Set up VB-Cable";
    pub const CABLE_ACTION: &str = "Get VB-Cable";
    pub const CABLE_ACTION_HINT: Option<&str> = Some("Run the installer as administrator");
    pub const CABLE_STEP_HELP: Option<&str> =
        Some("Already installed? Enable CABLE Input in Windows.");
    pub const CABLE_MISSING: &str = "VB-Cable input isn't available.";
    pub const CABLE_INSTALL_HELP: Option<&str> = Some(
        "If installed, enable CABLE Input in Windows. Otherwise, run VB-Cable's setup as administrator.",
    );
    pub const CABLE_USE: &str = "Use VB-Cable";
    pub const CABLE_OTHER_HELP: Option<&str> =
        Some("For another virtual output, choose its matching input in Discord.");
    pub const DEFAULT_MIC: &str = "Make CABLE Output my Windows default mic while running";
    pub const DEFAULT_MIC_HELP: bool = true;
    pub const DEFAULT_MIC_ON: &str = "Leave Discord’s input device on Default.";
    pub const DEFAULT_MIC_OFF: &str = "Use CABLE Output for input in Discord.";
    pub const BADGE_READY: &str = "VB-Cable connected";
    pub const BADGE_MISSING: &str = "VB-Cable unavailable";
    pub const DISCORD_MIC: &str = "In Discord, set Voice & Video > Input Device to CABLE Output";
}

#[cfg(not(windows))]
mod text {
    pub const CABLE_STEP: &str = "Set up virtual mic";
    pub const CABLE_ACTION: &str = "Create virtual mic";
    pub const CABLE_ACTION_HINT: Option<&str> = None;
    pub const CABLE_STEP_HELP: Option<&str> = None;
    pub const CABLE_MISSING: &str = "OpenMic Microphone isn't available.";
    pub const CABLE_INSTALL_HELP: Option<&str> = None;
    pub const CABLE_USE: &str = "Use OpenMic Virtual Cable";
    pub const CABLE_OTHER_HELP: Option<&str> = None;
    pub const DEFAULT_MIC: &str = "Make OpenMic Microphone my default mic while running";
    pub const DEFAULT_MIC_HELP: bool = false;
    pub const DEFAULT_MIC_ON: &str = "Leave Discord’s input device on Default.";
    pub const DEFAULT_MIC_OFF: &str = "Use OpenMic Microphone for input in Discord.";
    pub const BADGE_READY: &str = "OpenMic Microphone ready";
    pub const BADGE_MISSING: &str = "OpenMic Microphone unavailable";
    pub const DISCORD_MIC: &str =
        "In Discord, set Voice & Video > Input Device to OpenMic Microphone";
}

/// A first-run checklist step: whether it's done, its title, and what it
/// asks the user to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Cable,
    Microphone,
    Discord,
    Test,
}

impl App {
    pub(super) fn draw_mic_tab(&mut self, ui: &mut egui::Ui) {
        ui.scope_builder(
            egui::UiBuilder::new().id(egui::Id::new("mic-effects")),
            |ui| self.draw_effects(ui),
        );
        ui.add_space(8.);
        let devices = (ui.available_width() * 0.331).clamp(323., 400.);
        widgets::workspace(ui, self, devices, Self::draw_devices, Self::draw_voice_rows);
        self.draw_ai_voice(ui);
    }

    fn visible_voices(&self) -> impl Iterator<Item = &crate::rvc::Model> {
        self.ai_models
            .iter()
            .filter(|m| !self.settings.hidden_voices.contains(&m.path))
    }

    fn selected_voice(&self) -> Option<&crate::rvc::Model> {
        self.visible_voices()
            .find(|m| Some(&m.path) == self.settings.ai_model.as_ref())
            .or_else(|| self.visible_voices().next())
    }

    pub(super) fn poll_voice_install(&mut self) {
        let Some(job) = &self.voice_install else {
            return;
        };
        let outcome = match job.result.try_recv() {
            Ok(result) => result,
            Err(crossbeam_channel::TryRecvError::Empty) => return,
            Err(_) => Err("Voice installer stopped unexpectedly".into()),
        };
        let cancelled = job
            .progress
            .cancel
            .load(std::sync::atomic::Ordering::Relaxed);
        self.voice_install = None;
        self.ai_models = crate::rvc::models();
        self.voice_install_status = Some(match outcome {
            Ok(()) => (
                "English voices ready. Select a voice and enable Use AI voice.".into(),
                GREEN,
            ),
            Err(_) if cancelled => (
                "Cancelled. Download again to resume from verified files.".into(),
                MUTED,
            ),
            Err(message) => (format!("Voice setup failed. {message}"), AMBER),
        });
    }

    fn draw_voice_install(&mut self, ui: &mut egui::Ui) {
        use std::sync::atomic::Ordering;
        if let Some(job) = &self.voice_install {
            let (fraction, stage) = job.progress.status();
            let cancelling = job.progress.cancel.load(Ordering::Relaxed);
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_width(140.)
                        .show_percentage(),
                );
                ui.label(if cancelling { "Cancelling…" } else { &stage });
                if ui
                    .add_enabled(!cancelling, egui::Button::new("Cancel download"))
                    .clicked()
                {
                    job.progress.cancel.store(true, Ordering::Relaxed);
                }
            });
            return;
        }
        let installed = self.ai_models.iter().filter(|m| m.natural).count();
        let total = crate::meanvc::VOICES.len();
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(!self.ai_enabled, egui::Button::new("Download AI Voices"))
                .on_hover_text("Install the local runtime, MeanVC2 models and English voice samples. Repair damaged runtime and model files. Existing samples are kept.")
                .on_disabled_hover_text("Turn off Use AI voice before installing.")
                .clicked() {
                self.voice_preview = None;
                self.voice_install_status = None;
                match crate::voice_install::start() {
                    Ok(job) => self.voice_install = Some(job),
                    Err(error) => self.voice_install_status = Some((error.to_string(), AMBER)),
                }
            }
            if installed == total {
                ui.weak(format!("{total} English voices found"));
            } else {
                ui.weak(format!("{total} English voices · up to 480 MB · runs locally"));
            }
        });
        if let Some((text, color)) = &self.voice_install_status {
            ui.colored_label(widgets::text_color(ui, *color), text);
        }
    }

    pub(super) fn voice_selection(&self) -> Option<crate::ai_voice::Selection> {
        use crate::ai_voice::Selection;
        if !self.ai_enabled {
            return None;
        }
        if self.ai_server {
            return Some(Selection::Server(self.ai_port));
        }
        self.selected_voice().map(|m| {
            Selection::Local(
                m.clone(),
                self.ai_gpu,
                self.settings.ai_pitch.clamp(-12, 12),
                self.ai_pass,
            )
        })
    }

    fn play_voice_preview(&self) -> anyhow::Result<crate::playback::Player> {
        let model = self
            .selected_voice()
            .filter(|m| m.natural)
            .ok_or_else(|| anyhow::anyhow!("Choose an English voice"))?;
        let path = model
            .path
            .with_file_name("previews")
            .join(model.path.file_name().unwrap());
        anyhow::ensure!(path.is_file(), "No preview installed for this voice");
        let audio = crate::decode::load_clip_cancellable(&path, &false.into())?;
        let clip = crate::dsp::Clip::new(
            0,
            std::sync::Arc::new(audio),
            self.settings.monitor_volume.clamp(0., 1.),
        );
        crate::playback::Player::play(&self.preview_output(), &self.settings.output, clip)
    }

    fn draw_ai_voice(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.);
        widgets::card(
            ui,
            "AI VOICE",
            VIOLET,
            |_| {},
            |ui| {
                let mut restart = false;
                let mut update = false;
                let mut monitor_changed = false;
                if !self.ai_server {
                    self.draw_voice_install(ui);
                }
                ui.horizontal_wrapped(|ui| {
                    let available = self.ai_server
                        || (self.voice_install.is_none() && self.selected_voice().is_some());
                    restart |= ui
                        .add_enabled(
                            available,
                            egui::Checkbox::new(&mut self.ai_enabled, "Use AI voice"),
                        )
                        .changed();
                    if !self.ai_server {
                        let label = self.selected_voice().map_or("No models", |m| &m.label);
                        let caption = ui.label("Voice model");
                        ComboBox::from_id_salt("rvc-model")
                            .width(190.)
                            .truncate()
                            .selected_text(label)
                            .show_ui(ui, |ui| {
                                for m in &self.ai_models {
                                    if self.settings.hidden_voices.contains(&m.path) {
                                        continue;
                                    }
                                    let selected = self.selected_voice() == Some(m);
                                    if ui.selectable_label(selected, &m.label).clicked() {
                                        if !selected {
                                            self.settings.ai_model = Some(m.path.clone());
                                            restart = true;
                                        }
                                        ui.close();
                                    }
                                }
                            })
                            .response
                            .labelled_by(caption.id);
                        if self.selected_voice().is_some_and(|m| m.natural) {
                            let playing = matches!(self.voice_preview, Some(Ok(_)));
                            let label = if playing {
                                "Stop sample"
                            } else {
                                "Preview voice"
                            };
                            if ui
                                .button(label)
                                .on_hover_text("Listen on the monitor output only.")
                                .clicked()
                            {
                                self.voice_preview = if playing {
                                    None
                                } else {
                                    Some(self.play_voice_preview().map_err(|e| format!("{e:#}")))
                                };
                            }
                        }
                        let pass = egui::Checkbox::new(&mut self.ai_pass, "Pass-through");
                        update |= ui
                            .add_enabled(self.ai_enabled, pass)
                            .on_hover_text(
                                "Send your regular processed voice while keeping the model loaded.",
                            )
                            .changed();
                    }
                    monitor_changed = ui
                        .checkbox(&mut self.settings.monitor, "Listen on headphones")
                        .on_hover_text(
                            "Same as Hear yourself. Select headphones under Monitor output.",
                        )
                        .changed();
                });
                if !self.ai_server && self.selected_voice().is_some() {
                    ui.horizontal_wrapped(|ui| {
                        if self.selected_voice().is_some_and(|m| m.natural) {
                            ui.label("High quality · English · local CPU");
                            ui.weak("Allow about half a second for speech to reach the mic.");
                        } else {
                            update |= ui
                                .add(
                                    egui::Slider::new(&mut self.settings.ai_pitch, -12..=12)
                                        .text("Pitch (semitones)"),
                                )
                                .changed();
                            if ui.small_button("Reset pitch").clicked() {
                                self.settings.ai_pitch = 0;
                                update = true;
                            }
                            #[cfg(windows)]
                            {
                                restart |=
                                    ui.checkbox(&mut self.ai_gpu, "GPU acceleration").changed();
                            }
                        }
                        if self.ai_enabled && ui.small_button("Reload model").clicked() {
                            restart = true;
                        }
                    });
                }
                if self.ai_enabled {
                    if self.ai_pass && !self.ai_server {
                        ui.colored_label(
                            widgets::text_color(ui, AMBER),
                            "Pass-through · conversion paused",
                        );
                    }
                    if self.mic_silenced() {
                        ui.label("Mic muted");
                    } else if let Some(status) = self.engine.as_ref().and_then(Engine::voice_status)
                    {
                        ui.label(status);
                    } else {
                        ui.label("Start processing to hear your voice.");
                    }
                } else if !self.ai_server
                    && !self.ai_models.is_empty()
                    && self.selected_voice().is_none()
                {
                    ui.label("All voices are hidden. Show voices in the voice library.");
                }
                ui.collapsing("Voice library and external engine", |ui| {
                    if !self.ai_server {
                        let folder = crate::rvc::root();
                        ui.label(format!(
                            "{} local voices · {}",
                            self.ai_models.len(),
                            folder.display()
                        ));
                        if ui
                            .add_enabled(
                                !self.ai_enabled && self.voice_install.is_none(),
                                egui::Button::new("Rescan models"),
                            )
                            .clicked()
                        {
                            self.ai_models = crate::rvc::models();
                            self.voice_install_status = None;
                        }
                        if !self.ai_models.is_empty() {
                            ui.label("Show in voice list");
                            ui.add_enabled_ui(
                                !self.ai_enabled && self.voice_install.is_none(),
                                |ui| {
                                    let hidden = &mut self.settings.hidden_voices;
                                    for model in &self.ai_models {
                                        let mut visible = !hidden.contains(&model.path);
                                        if ui.checkbox(&mut visible, &model.label).changed() {
                                            if visible {
                                                hidden.retain(|path| path != &model.path);
                                            } else {
                                                hidden.push(model.path.clone());
                                            }
                                            self.voice_preview = None;
                                            update = true;
                                        }
                                    }
                                },
                            );
                        }
                    }
                    ui.add_enabled_ui(!self.ai_enabled && self.voice_install.is_none(), |ui| {
                        ui.checkbox(
                            &mut self.ai_server,
                            "Use external VCClient for Beatrice or RVC",
                        );
                        if self.ai_server {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Local HTTP port");
                                ui.add(egui::DragValue::new(&mut self.ai_port).range(1..=65535));
                            });
                        }
                    });
                    if self.ai_server {
                        ui.label("In VCClient select a voice and Client mode at 48 kHz.");
                        ui.label("Disable its pass-through and leave its microphone stopped.");
                        restart |= self.ai_enabled && ui.button("Reconnect").clicked();
                    }
                });
                if restart || self.ai_server {
                    self.voice_preview = None;
                }
                if let Some(Err(message)) = &self.voice_preview {
                    ui.colored_label(widgets::text_color(ui, AMBER), message);
                }
                if monitor_changed {
                    self.apply_live();
                    self.sync_monitor();
                }
                if restart || update {
                    self.touch();
                }
                if let Some(engine) = &self.engine {
                    if restart {
                        engine.set_voice(self.voice_selection());
                    } else if update {
                        engine.update_voice(self.ai_pass, self.settings.ai_pitch);
                    }
                }
            },
        );
    }

    fn draw_devices(&mut self, ui: &mut egui::Ui) {
        if self.show_checklist() {
            self.draw_checklist(ui);
            ui.add_space(8.0);
        }
        self.draw_routing(ui);
        ui.add_space(10.0);
        widgets::card(ui, "PRESETS", CYAN, |_| {}, |ui| self.draw_presets(ui));
    }

    // ---- first-run checklist ----------------------------------------------

    /// Which steps are done. VB-Cable and the microphone are checked live;
    /// Discord's setting can't be seen from here, so the user ticks it.
    pub(super) fn steps(&self) -> [(Step, bool); 4] {
        let s = &self.settings;
        let mic = !s.microphone.is_empty() && self.inputs.contains(&s.microphone);
        [
            (Step::Cable, cable_input(&self.outputs).is_some()),
            (Step::Microphone, mic),
            (Step::Discord, s.setup.discord),
            (Step::Test, s.setup.tested),
        ]
    }

    pub(super) fn show_checklist(&self) -> bool {
        let done = self.steps().iter().all(|(_, done)| *done);
        !done && !self.settings.setup.dismissed
    }

    fn draw_checklist(&mut self, ui: &mut egui::Ui) {
        let steps = self.steps();
        let done = steps.iter().filter(|(_, done)| *done).count();
        let mut hide = false;
        widgets::card(
            ui,
            "GET SET UP",
            VIOLET,
            |ui| {
                hide = ui
                    .small_button("Hide")
                    .on_hover_text("Put the checklist away")
                    .clicked();
                widgets::badge(
                    ui,
                    &format!("{done} of {}", steps.len()),
                    if done == steps.len() { GREEN } else { VIOLET },
                );
            },
            |ui| {
                // The first step not yet done is the one to do now.
                let current = steps.iter().position(|(_, done)| !done);
                for (i, (step, done)) in steps.into_iter().enumerate() {
                    if i > 0 {
                        ui.add_space(3.0);
                    }
                    ui.horizontal(|ui| {
                        step_mark(ui, i + 1, done);
                        let title =
                            RichText::new(step_title(step)).font(widgets::heading(ui, 13.0));
                        ui.label(if done {
                            title.weak()
                        } else if current == Some(i) {
                            title.color(widgets::text_color(ui, CYAN))
                        } else {
                            title
                        });
                        if !done {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    self.step_action(ui, step);
                                },
                            );
                        }
                    });
                    if !done && let Some(hint) = step_help(step, self.settings.default_mic) {
                        ui.horizontal_top(|ui| {
                            ui.add_space(18.);
                            ui.add(egui::Label::new(RichText::new(hint).size(12.).weak()).wrap());
                        });
                    }
                }
            },
        );
        if hide {
            self.settings.setup.dismissed = true;
            self.touch();
        }
    }

    fn step_action(&mut self, ui: &mut egui::Ui, step: Step) {
        match step {
            Step::Cable => {
                self.cable_action_button(ui, text::CABLE_ACTION, text::CABLE_ACTION_HINT, true);
            }
            Step::Microphone => {}
            Step::Discord => {
                if ui
                    .small_button("Done")
                    .on_hover_text("Discord > User Settings > Voice & Video")
                    .clicked()
                {
                    self.settings.setup.discord = true;
                    self.touch();
                }
            }
            Step::Test => {
                if !self.mic_test.busy() && ui.small_button("Test").clicked() {
                    self.start_mic_test();
                }
            }
        }
    }

    /// "Get VB-Cable" on Windows, the built-in virtual microphone on Linux.
    fn cable_action_button(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        hover: Option<&str>,
        small: bool,
    ) -> egui::Response {
        let button = if small {
            ui.small_button(label)
        } else {
            ui.button(label)
        };
        let button = match hover {
            Some(hover) => button.on_hover_text(hover),
            None => button,
        };
        widgets::scroll_on_focus(&button);
        if button.clicked() {
            #[cfg(windows)]
            super::open_url(ui.ctx(), VB_CABLE_URL);
            #[cfg(not(windows))]
            self.create_virtual_mic();
        }
        button
    }

    #[cfg(not(windows))]
    fn create_virtual_mic(&mut self) {
        match crate::virtual_mic::activate() {
            Ok(()) => self.refresh_devices(true),
            Err(e) => {
                crate::logfile::warn(format_args!("virtual microphone not created: {e:#}"));
                self.status = (super::short(&format!("Virtual mic: {e:#}")), super::RED);
            }
        }
    }

    // ---- routing -------------------------------------------------------------

    /// Guide the VB-Cable route, or explain how a custom virtual output reaches
    /// Discord. Device enumeration cannot tell whether a driver is installed.
    fn draw_cable_hint(&mut self, ui: &mut egui::Ui) {
        let cable = cable_input(&self.outputs).cloned();
        let tone = match &cable {
            Some(c) if self.settings.output == *c => GREEN,
            _ => AMBER,
        };
        if cable.is_none() && self.show_checklist() {
            return;
        }
        egui::Frame::new()
            .fill(if tone == GREEN { ui.visuals().panel_fill } else { tone.gamma_multiply(0.08) })
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(10, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match cable {
                    None => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(text::CABLE_MISSING)
                                    .color(widgets::text_color(ui, AMBER)),
                            );
                            self.cable_action_button(ui, text::CABLE_ACTION, None, false);
                        });
                        if let Some(help) = text::CABLE_INSTALL_HELP {
                            ui.weak(help);
                        }
                    }
                    Some(cable) if self.settings.output != cable => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("A different processed output is selected.").color(widgets::text_color(ui, AMBER)));
                            let use_cable = ui.button(text::CABLE_USE);
                            widgets::scroll_on_focus(&use_cable);
                            if use_cable.clicked() {
                                self.settings.output = cable;
                                self.touch();
                                if self.running() {
                                    self.restart_engine();
                                }
                            }
                        });
                        if let Some(help) = text::CABLE_OTHER_HELP {
                            ui.weak(help);
                        }
                    }
                    Some(_) => {
                        let default_mic = ui
                            .checkbox(
                                &mut self.settings.default_mic,
                                text::DEFAULT_MIC,
                            )
                            .on_hover_text(
                                "Apps set to the default microphone (Discord's default) hear your \
                                 cleaned voice. Your previous default comes back when OpenMic stops.",
                            );
                        widgets::scroll_on_focus(&default_mic);
                        if default_mic.changed() {
                            self.touch();
                        }
                        if text::DEFAULT_MIC_HELP {
                            ui.weak(if self.settings.default_mic {
                                text::DEFAULT_MIC_ON
                            } else {
                                text::DEFAULT_MIC_OFF
                            });
                        }
                    }
                }
            });
    }

    fn draw_routing(&mut self, ui: &mut egui::Ui) {
        let cable = cable_input(&self.outputs).is_some();
        let mut refresh = false;
        widgets::card(
            ui,
            "ROUTING",
            CYAN,
            |ui| {
                let button = ui.small_button("Refresh");
                widgets::scroll_on_focus(&button);
                refresh = button.clicked();
                if cable {
                    widgets::badge(ui, text::BADGE_READY, GREEN);
                } else {
                    widgets::badge(ui, text::BADGE_MISSING, AMBER);
                }
            },
            |ui| {
                let mut changed = false;
                let mut monitor_changed = false;
                let stacked = ui.available_width() < 370.0;
                let mut devices = |ui: &mut egui::Ui| {
                    for (label, id, field, pool) in [
                        ("Microphone", 0, &mut self.settings.microphone, &self.inputs),
                        (
                            "Processed output",
                            1,
                            &mut self.settings.output,
                            &self.outputs,
                        ),
                        (
                            "Monitor output",
                            2,
                            &mut self.settings.monitor_output,
                            &self.outputs,
                        ),
                    ] {
                        if stacked && id > 0 {
                            ui.add_space(5.0);
                        }
                        let label = ui.label(RichText::new(label).weak());
                        if combo(ui, id, field, pool).labelled_by(label.id).changed() {
                            if id == 2 {
                                monitor_changed = true;
                            } else {
                                changed = true;
                            }
                        }
                        if !stacked {
                            ui.end_row();
                        }
                    }
                };
                if stacked {
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 30.;
                        ui.spacing_mut().button_padding.x = 8.;
                        devices(ui);
                    });
                } else {
                    egui::Grid::new("routing")
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, devices);
                }
                if changed {
                    self.touch();
                    if self.running() {
                        self.restart_engine();
                    }
                }
                if monitor_changed {
                    self.touch();
                    self.sync_monitor();
                }
                if self.needs_monitor() {
                    ui.colored_label(widgets::text_color(ui, AMBER), "Monitor unavailable. Call audio continues. Choose headphones or reconnect the device.");
                }
                ui.add_space(4.0);
                self.draw_cable_hint(ui);
            },
        );
        if refresh {
            self.refresh_devices(true);
        }
    }

    // ---- voice settings --------------------------------------------------------

    /// Presets as one-click chips, with Bypass and the mic test beside them.
    fn draw_presets(&mut self, ui: &mut egui::Ui) {
        let current = self.settings.processing();
        let builtins = config::builtin_presets();
        let mut apply = None;
        let mut delete = None;
        let mut save = false;
        let mut controls = Vec::new();
        let mut save_button = None;
        let reveal_id = egui::Id::new("voice-preset-reveal");
        let reveal = ui
            .data_mut(|data| data.remove_temp::<bool>(reveal_id))
            .unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            if ui.max_rect().width() < 370.0 {
                ui.spacing_mut().button_padding = egui::vec2(10.,5.);
                ui.spacing_mut().item_spacing = egui::vec2(6.,6.);
                ui.spacing_mut().interact_size.y = 29.;
            }
            for preset in builtins {
                let chip = preset_chip(ui, preset, &current, false, 0);
                if chip.clicked() {
                    apply = Some(preset.processing.clone());
                }
                controls.push(chip);
            }
            let mut occurrences = std::collections::HashMap::new();
            for (i, preset) in self.settings.presets.iter().enumerate() {
                let occurrence = occurrences.entry(preset.name.as_str()).or_insert(0);
                let chip = preset_chip(ui, preset, &current, true, *occurrence);
                *occurrence += 1;
                if chip.clicked() {
                    apply = Some(preset.processing.clone());
                }
                let menu_id = egui::Popup::default_response_id(&chip);
                let keyboard_id = menu_id.with("keyboard");
                let keyboard = chip.has_focus() && ui.input_mut(|input| input.consume_key(egui::Modifiers::SHIFT, egui::Key::F10));
                if keyboard {
                    egui::Popup::open_id(ui.ctx(), menu_id);
                    ui.data_mut(|data| data.insert_temp(keyboard_id, true));
                } else if chip.secondary_clicked() {
                    ui.data_mut(|data| data.remove::<bool>(keyboard_id));
                }
                let mut popup = egui::Popup::context_menu(&chip);
                if ui.data(|data| data.get_temp::<bool>(keyboard_id)).unwrap_or(false) {
                    popup = popup.anchor(&chip);
                }
                let menu = popup.show(|ui| {
                    let remove = ui.button("Delete preset");
                    if keyboard { remove.request_focus(); }
                    if remove.clicked() {
                        delete = Some(i);
                        ui.close();
                    }
                });
                if !egui::Popup::is_id_open(ui.ctx(), menu_id) {
                    let keyboard = ui.data_mut(|data| {
                        let keyboard = data.get_temp::<bool>(keyboard_id).unwrap_or(false);
                        data.remove::<bool>(keyboard_id);
                        keyboard
                    });
                    if keyboard && menu.is_some() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                        chip.request_focus();
                    }
                }
                controls.push(chip);
            }
            let open = ui.allocate_ui_with_layout(egui::vec2(22.0, ui.spacing().interact_size.y), egui::Layout::left_to_right(egui::Align::Center), |ui|
                ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new("save-current-preset")), |ui| ui.button("+")).inner).inner
                .on_hover_text("Save your current settings as a preset. Right-click or Shift+F10 on a saved preset to delete it.");
            open.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Save preset"));
            let menu_id = egui::Popup::default_response_id(&open);
            let opening = open.clicked() && !egui::Popup::is_id_open(ui.ctx(), menu_id);
            if opening { widgets::finish_keyboard_activation(ui.ctx()); }
            let menu = egui::Popup::menu(&open).width(240.0)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    ui.label("Save your settings as a preset");
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.preset_name).id_salt("preset-name").hint_text("Preset name").desired_width(160.0),
                    );
                    if opening { field.request_focus(); }
                    let named = !self.preset_name.trim().is_empty();
                    let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    save = ui.add_enabled(named, egui::Button::new("Save")).clicked()
                        || (named && enter);
                    if enter && !named { field.request_focus(); }
                    if save {
                        ui.close();
                    }
                });
            if menu.is_some() && !egui::Popup::is_id_open(ui.ctx(), menu_id)
                && (save || ui.input(|input| input.key_pressed(egui::Key::Escape)))
            {
                open.request_focus();
            }
            controls.push(open.clone());
            save_button = Some(open);
        });
        if let Some(i) = delete {
            self.settings.presets.remove(i);
            self.touch();
            if let Some(button) = &save_button {
                button.request_focus();
            }
        }
        if save {
            let name = self.preset_name.trim().to_owned();
            let preset = config::Preset {
                name: name.clone(),
                processing: current,
            };
            match self
                .settings
                .presets
                .iter_mut()
                .find(|p| p.name.eq_ignore_ascii_case(&name))
            {
                Some(existing) => *existing = preset,
                None => self.settings.presets.push(preset),
            }
            self.preset_name.clear();
            self.touch();
        }
        if let Some(processing) = apply {
            self.settings.apply_processing(&processing);
            self.apply_live();
        }
        if save || delete.is_some() {
            widgets::finish_keyboard_activation(ui.ctx());
            // The next frame lays out the edited preset list and its save control.
            let keyboard =
                ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released());
            ui.data_mut(|data| data.insert_temp(reveal_id, keyboard));
        }
        if reveal
            && let Some(button) = &save_button
            && button.has_focus()
            && ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released())
        {
            button.scroll_to_me(Some(egui::Align::Center));
        }
        for control in &controls {
            widgets::scroll_on_focus(control);
        }
        ui.add_space(5.0);
        if ui.available_width() < 370.0 {
            ui.separator();
            ui.add_space(5.0);
            ui.spacing_mut().interact_size.y = 28.;
        }
        ui.scope_builder(egui::UiBuilder::new().id(egui::Id::new("mic-test-controls")), |ui| {
            ui.horizontal_wrapped(|ui| {
                let bypass = widgets::pill(ui, &mut self.settings.bypass, "Bypass", MUTED)
                    .on_hover_text("Skip noise reduction, both gates and voice effects. Mic level, rumble filter, output level and mute still apply.");
                widgets::scroll_on_focus(&bypass);
                if bypass.changed() {
                    self.apply_live();
                }
                self.draw_mic_test(ui);
            });
        });
    }

    /// The settings, one row each, in the order your voice passes through them.
    fn draw_voice_rows(&mut self, ui: &mut egui::Ui) {
        if let Some(engine) = &self.engine {
            engine.scope_into(&mut self.scope_buf);
        } else {
            self.scope_buf.clear();
        }
        #[cfg(test)]
        let frames: &[crate::engine::ScopeFrame] = if self.scope_buf.is_empty() {
            &self.demo_frames
        } else {
            &self.scope_buf
        };
        #[cfg(not(test))]
        let frames: &[crate::engine::ScopeFrame] = &self.scope_buf;
        let bypassed = self.settings.bypass;
        let mut changed = viz::Changed::default();
        widgets::card(
            ui,
            "VOICE PROCESSING",
            CYAN,
            |ui| {
                let hint = "drag or scroll · Tab, then arrows · double-click to reset";
                ui.add(egui::Label::new(RichText::new(hint).weak()).truncate())
                    .on_hover_text(hint);
            },
            |ui| {
                if bypassed {
                    ui.colored_label(
                        widgets::text_color(ui, AMBER),
                        "Bypass skips noise reduction, both gates and voice effects.",
                    )
                    .on_hover_text("Mic level, rumble filter, output level and mute still apply.");
                }
                if ui.available_width() >= 462. && ui.ctx().content_rect().height() >= 570. {
                    viz::signal_history(ui, frames);
                    ui.add_space(6.);
                }
                // Keep native switch and link IDs stable when other page sections change.
                changed = ui
                    .scope_builder(
                        egui::UiBuilder::new().id(egui::Id::new("voice-settings")),
                        |ui| {
                            viz::voice_rows(
                                ui,
                                frames,
                                &mut self.settings,
                                &mut self.strength_before_off,
                            )
                        },
                    )
                    .inner;
            },
        );
        if changed.settings {
            self.apply_live();
        }
        if changed.monitor {
            self.sync_monitor();
        }
    }

    /// Preserve recent warnings while updating the live speech probability.
    pub(super) fn update_running_status(&mut self) {
        let Some(stats) = self.engine.as_ref().map(Engine::stats) else {
            return;
        };
        let warning_fresh = self
            .warn_until
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() < Duration::from_secs(2));
        if warning_fresh {
            return;
        }
        let voice = format!("voice {:.0}%", stats.prob * 100.0);
        self.status = match stats.model {
            ModelState::Deferred if self.settings.mute => ("Starts when unmuted".into(), MUTED),
            ModelState::Deferred => ("Bypassed".into(), MUTED),
            ModelState::DeepFilterLoading => (format!("Loading DeepFilterNet… · {voice}"), AMBER),
            ModelState::DeepFilterFailed => (
                format!("DeepFilterNet unavailable, using RNNoise · {voice}"),
                AMBER,
            ),
            ModelState::DeepFilter | ModelState::Rnnoise => (format!("Running · {voice}"), GREEN),
        };
    }
}

pub(super) fn combo(
    ui: &mut egui::Ui,
    id: usize,
    value: &mut String,
    pool: &[String],
) -> egui::Response {
    let mut changed = false;
    let mut selected = false;
    let mut response = ComboBox::from_id_salt(id)
        .width(ui.available_width().min(360.0))
        .selected_text(if value.is_empty() {
            match id {
                0 => "Choose a microphone",
                1 => "Choose a processed output",
                _ => "System default for previews",
            }
        } else {
            value.as_str()
        })
        .truncate()
        .show_ui(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for name in pool {
                let choice = ui
                    .selectable_value(value, name.clone(), name)
                    .on_hover_text(name);
                widgets::scroll_on_focus(&choice);
                changed |= choice.changed();
                if choice.clicked() {
                    selected = true;
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(value.as_str());
    if selected {
        response.request_focus();
    }
    widgets::scroll_on_focus(&response);
    if changed {
        response.mark_changed();
    }
    response
}

/// A checklist step's marker: its number in a ring, or a check in a
/// filled circle once done. Drawn, because egui's fonts have no check mark.
fn step_mark(ui: &mut egui::Ui, number: usize, done: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
    let center = rect.center();
    let painter = ui.painter();
    if done {
        painter.circle_filled(center, 8.0, GREEN);
        let tick = [
            center + egui::vec2(-4.0, 0.0),
            center + egui::vec2(-1.0, 3.0),
            center + egui::vec2(4.5, -3.5),
        ];
        painter.add(egui::Shape::line(
            tick.to_vec(),
            egui::Stroke::new(2.0, egui::Color32::from_gray(18)),
        ));
    } else {
        painter.circle_stroke(center, 8.0, egui::Stroke::new(1.0, MUTED));
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            number.to_string(),
            egui::FontId::proportional(11.0),
            widgets::text_color(ui, MUTED),
        );
    }
}

fn preset_chip(
    ui: &mut egui::Ui,
    preset: &config::Preset,
    current: &config::Processing,
    saved: bool,
    occurrence: usize,
) -> egui::Response {
    let selected = preset.processing == *current;
    let id = egui::Id::new(("voice-preset", saved, &preset.name, occurrence));
    let mut size = ui
        .painter()
        .layout_no_wrap(
            preset.name.clone(),
            egui::TextStyle::Button.resolve(ui.style()),
            ui.visuals().text_color(),
        )
        .size()
        + ui.spacing().button_padding * 2.0;
    size.x = size.x.min(ui.max_rect().width());
    size.y = size.y.max(ui.spacing().interact_size.y);
    let visuals = ui.visuals().clone();
    let chip = ui
        .allocate_ui_with_layout(
            size,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.scope_builder(egui::UiBuilder::new().id(id), |ui| {
                    let mut button = egui::Button::selectable(selected, &preset.name)
                        .frame(true)
                        .truncate()
                        .corner_radius(egui::CornerRadius::same(6))
                        .min_size(size);
                    if selected {
                        button = button
                            .fill(visuals.selection.bg_fill)
                            .stroke(egui::Stroke::new(1.0, widgets::text_color(ui, CYAN)));
                    } else {
                        button = button
                            .fill(visuals.widgets.inactive.weak_bg_fill)
                            .stroke(visuals.widgets.inactive.bg_stroke);
                    }
                    ui.add(button)
                })
                .inner
            },
        )
        .inner
        .on_hover_text(&preset.name);
    chip.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            format!(
                "Apply {}preset: {}",
                if saved { "saved " } else { "" },
                preset.name
            ),
        )
    });
    chip
}

fn step_title(step: Step) -> &'static str {
    match step {
        Step::Cable => text::CABLE_STEP,
        Step::Microphone => "Choose your microphone",
        Step::Discord => "Connect Discord",
        Step::Test => "Test your mic",
    }
}

fn step_help(step: Step, default_mic: bool) -> Option<&'static str> {
    match step {
        Step::Cable => text::CABLE_STEP_HELP,
        Step::Microphone => Some("Select a device under Routing below."),
        Step::Discord if default_mic => {
            Some("In Discord, set Voice & Video > Input Device to Default.")
        }
        Step::Discord => Some(text::DISCORD_MIC),
        Step::Test => Some("Compare the original and cleaned recordings."),
    }
}

#[cfg(test)]
mod tests;
