//! The microphone effects strip shares the same parameters with live and test audio.
use eframe::egui::{self, ComboBox, RichText};

use super::{AMBER, App, CYAN, VIOLET, volume_slider};
use crate::dsp::effects::{Filter, Space, Voice, VoiceEffects};
use crate::widgets;

impl App {
    pub(super) fn draw_effects(&mut self, ui: &mut egui::Ui) {
        let before = self.settings.effects.bounded();
        let mut fx = before;
        let bypass = self.settings.bypass;
        let wide = ui.available_width() >= 874.;
        let visuals = ui.visuals();
        egui::Frame::new()
            .fill(visuals.faint_bg_color)
            .stroke(visuals.widgets.noninteractive.bg_stroke)
            .corner_radius(10)
            .inner_margin(egui::Margin::symmetric(if wide { 16 } else { 12 }, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().interact_size.y = 27.;
                let width = ui.available_width();
                let title = |ui: &mut egui::Ui| {
                    let color = if bypass { AMBER } else if before.active() { CYAN } else { VIOLET };
                    let label = if bypass { "FX BYPASSED" } else { "VOICE FX" };
                    ui.label(RichText::new(label).font(widgets::heading(ui, 12.5))
                        .extra_letter_spacing(0.6).color(widgets::text_color(ui, color)))
                        .on_hover_text("Effects change your microphone and Cleaned preview. Save a preset to keep a combination.");
                };
                ui.horizontal(|ui| {
                    if wide {
                        title(ui);
                        ui.separator();
                    }
                    let compact = width < 540.;
                    let picker = if wide { ((width - 514.) / 3.).clamp(105., 155.) }
                        else if compact { (width - 20.) / 3. }
                        else { (width - 157.) / 3. };
                    choose(ui, "Voice", &mut fx.voice, picker, compact, &[
                        (Voice::Natural, "Natural", "Keep your original voice"),
                        (Voice::Deep, "Deep", "Lower your pitch by about five semitones"),
                        (Voice::Helium, "Helium", "Raise your pitch by about seven semitones"),
                        (Voice::Robot, "Robot", "Add a metallic buzz to your speech"),
                    ]);
                    choose(ui, "Filter", &mut fx.filter, picker, compact, &[
                        (Filter::Flat, "Flat", "Keep the original tone"),
                        (Filter::Warm, "Warm", "Add body and soften sharp consonants"),
                        (Filter::Bright, "Bright", "Bring out speech detail"),
                        (Filter::Radio, "Radio", "Narrow the frequency range and add compression"),
                        (Filter::Telephone, "Telephone", "Keep the midrange of a phone call"),
                        (Filter::Muffled, "Muffled", "Roll off high frequencies"),
                    ]);
                    choose(ui, "Space", &mut fx.space, picker, compact, &[
                        (Space::Dry, "Dry", "No reflections"),
                        (Space::Room, "Room", "Add short room reflections"),
                        (Space::Echo, "Echo", "Repeat your voice every quarter second with fading volume"),
                    ]);
                    if wide {
                        mix_controls(ui, &mut fx);
                    }
                });
                if !wide {
                    ui.horizontal(|ui| {
                        title(ui);
                        mix_controls(ui, &mut fx);
                    });
                }
            });
        if fx != before {
            self.settings.effects = fx;
            self.apply_live();
        }
    }
}

fn choose<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut T,
    width: f32,
    compact: bool,
    options: &[(T, &str, &str)],
) {
    let (_, name, hint) = options.iter().find(|(item, _, _)| item == value).unwrap();
    let selected = *value != options[0].0;
    let mut picked = false;
    let mut combo = |ui: &mut egui::Ui, picked: &mut bool| {
        let caption = ui.label(RichText::new(label).weak());
        let text = if selected {
            RichText::new(*name)
                .strong()
                .color(widgets::text_color(ui, CYAN))
        } else {
            RichText::new(*name)
        };
        let response = ComboBox::from_id_salt(("voice-effect", label))
            .width(width)
            .selected_text(text)
            .truncate()
            .show_ui(ui, |ui| {
                for &(setting, text, help) in options {
                    let option = ui
                        .selectable_value(value, setting, text)
                        .on_hover_text(help);
                    widgets::scroll_on_focus(&option);
                    if option.clicked() {
                        *picked = true;
                        ui.close();
                    }
                }
            })
            .response
            .labelled_by(caption.id)
            .on_hover_text(*hint);
        if *picked {
            response.request_focus();
        }
        widgets::scroll_on_focus(&response);
    };
    if compact {
        ui.vertical(|ui| {
            ui.set_width(width);
            combo(ui, &mut picked);
        });
    } else {
        combo(ui, &mut picked);
    }
}

fn mix_controls(ui: &mut egui::Ui, fx: &mut VoiceEffects) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let reset = ui
            .button("Reset FX")
            .on_hover_text("Return to Natural, Flat and Dry at 100% mix");
        widgets::scroll_on_focus(&reset);
        if reset.clicked() {
            *fx = VoiceEffects::default();
        }
        let width = ui.available_width().clamp(150., 252.);
        ui.allocate_ui_with_layout(
            egui::vec2(width, 27.),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let label = ui.label("Mix");
                ui.spacing_mut().slider_width = (width - 93.).max(55.);
                let mix = volume_slider(ui, &mut fx.mix)
                    .labelled_by(label.id)
                    .on_hover_text("0% keeps the clean mic. 100% uses the full effects chain.");
                widgets::scroll_on_focus(&mix);
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;

    #[test]
    fn effects_can_be_combined_and_reset_without_changing_the_cleanup() {
        for width in [440., 680., 875., 1100.] {
            let mut app = App::stopped(Settings {
                strength: 0.67,
                ..Default::default()
            });
            let original = app.settings.processing();
            let ctx = egui::Context::default();
            let draw = |app: &mut App, events| {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 430.),
                        )),
                        time: Some(ctx.cumulative_frame_nr() as f64 * 0.2),
                        events,
                        ..Default::default()
                    },
                    |ui| app.draw_effects(ui),
                )
            };
            let click = |app: &mut App, label: &str| {
                draw(app, vec![]);
                let output = draw(app, vec![]);
                let rect = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing {label} at width {width}"));
                assert!(
                    rect.left() >= 0. && rect.right() <= width,
                    "{label} at {width}: {rect:?}"
                );
                let pos = rect.center();
                for pressed in [true, false] {
                    draw(
                        app,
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
            for name in ["Natural", "Robot", "Flat", "Telephone", "Dry", "Echo"] {
                click(&mut app, name);
            }
            assert_eq!(
                app.params().effects,
                VoiceEffects {
                    voice: Voice::Robot,
                    filter: Filter::Telephone,
                    space: Space::Echo,
                    mix: 1.
                }
            );
            assert!(app.dirty_since.is_some());
            click(&mut app, "Reset FX");
            assert_eq!(app.settings.processing(), original);
        }
    }
}
