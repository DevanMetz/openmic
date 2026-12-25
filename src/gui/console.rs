//! Fixed transport, metering and navigation shared by every workspace.
use super::{AMBER, App, CYAN, GREEN, MUTED, Page, RED};
use crate::{engine::StatsSnapshot, widgets};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Id, Layout, Rect, RichText, Sense, Stroke, StrokeKind,
    Ui, UiBuilder, pos2, vec2,
};

const MAX_WIDTH: f32 = 1340.0;
const FLOOR: f32 = -60.0;

/// Height is independent of status text. Never displace a focused control
/// or a pressed pointer target when the audio state changes.
pub(super) fn nav_height(size: egui::Vec2) -> f32 {
    if size.y < 480.0 || size.x < 620.0 {
        38.0
    } else {
        56.0
    }
}

fn row(ui: &mut Ui, h: f32, fill: Color32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    ui.painter().rect_filled(rect, 0, fill);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, widgets::hairline(ui.visuals().dark_mode)),
    );
    let pad: f32 = if rect.width() < 620.0 {
        8.0
    } else if rect.width() < 900.0 {
        14.0
    } else {
        22.0
    };
    rect.shrink2(vec2(pad.max((rect.width() - MAX_WIDTH) * 0.5), 0.0))
}

impl App {
    pub(super) fn draw_console(&mut self, ui: &mut Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(ui.visuals().panel_fill))
            .show(ui, |ui| {
                let size = ui.available_size();
                let compact = size.y < 480.0 || size.x < 620.0;
                let surface = ui.visuals().faint_bg_color;
                let spacing = ui.spacing().item_spacing;
                ui.spacing_mut().item_spacing.y = 0.0;
                let nav = row(ui, nav_height(size), surface);
                self.top_navigation(ui, nav);
                // Keep updates in a separate, persistent lane only while there
                // is something to act on. Still run focus restoration at idle.
                let mut updates = ui.new_child(
                    UiBuilder::new()
                        .id(Id::new("console-updates"))
                        .max_rect(Rect::from_min_size(
                            pos2(nav.left(), ui.cursor().top() + 3.0),
                            vec2(nav.width(), 22.0),
                        ))
                        .layout(Layout::right_to_left(Align::Center)),
                );
                self.draw_update_status(&mut updates);
                if updates.min_rect().height() > 0.0 {
                    ui.add_space(updates.min_rect().height() + 6.0);
                }
                let master = row(
                    ui,
                    if compact {
                        54.0
                    } else if size.x < 900.0 {
                        82.0
                    } else {
                        100.0
                    },
                    surface,
                );
                self.transport(ui, master, compact);
                ui.spacing_mut().item_spacing = spacing;

                let pad = if compact {
                    7.0
                } else if size.x < 900.0 {
                    14.0
                } else {
                    20.0
                };
                let content = ui.available_rect_before_wrap();
                let mut body = ui.new_child(
                    UiBuilder::new()
                        .id(Id::new("console-body"))
                        .max_rect(content),
                );
                body.set_clip_rect(content.intersect(ui.clip_rect()));
                let scroll = &mut body.spacing_mut().scroll;
                scroll.floating = true;
                scroll.floating_width = 3.0;
                scroll.dormant_handle_opacity = 0.65;
                let max_width = match self.page {
                    Page::Record | Page::Dictation => 860.0,
                    _ => MAX_WIDTH,
                };
                egui::ScrollArea::vertical()
                    .id_salt(self.page.title())
                    .auto_shrink([false; 2])
                    .show(&mut body, |ui| {
                        let side = ((ui.available_width() - max_width) * 0.5)
                            .max(nav.left() - content.left());

                        // Use a child rect, not a frame margin (limited to 127 points)
                        // so ultrawide windows still center the working area.
                        let mut rect = ui.available_rect_before_wrap();
                        rect.min += vec2(side, pad);
                        rect.max.x -= side;
                        let mut page = ui.new_child(
                            UiBuilder::new()
                                .id(Id::new(("workspace", self.page.title())))
                                .max_rect(rect),
                        );
                        page.set_width(rect.width());
                        if size.x >= 900. {
                            page.spacing_mut().interact_size.y = 24.;
                            page.spacing_mut().button_padding = vec2(8., 4.);
                        }
                        match self.page {
                            Page::Voice => self.draw_mic_tab(&mut page),
                            Page::Soundboard => self.draw_sound_tab(&mut page),
                            Page::Record => self.draw_record_page(&mut page),
                            Page::Dictation => self.draw_dictation_page(&mut page),
                            Page::Settings => self.draw_settings_tab(&mut page),
                        }
                        ui.advance_cursor_after_rect(page.min_rect());
                        ui.add_space(pad);
                    });
            });
    }

    fn top_navigation(&mut self, ui: &mut Ui, bar: Rect) {
        let dark = ui.visuals().dark_mode;
        let narrow = bar.width() < 560.0;
        let icons = bar.width() >= 628.0;
        let mark = if narrow { 22.0 } else { 27.0 };
        let center = bar.center().y;
        let brand = Rect::from_center_size(pos2(bar.left() + mark * 0.5, center), vec2(mark, mark));
        widgets::paint_brand_mark(ui.painter(), brand, CYAN);
        if !narrow {
            ui.painter().text(
                pos2(brand.right() + 9.0, center),
                Align2::LEFT_CENTER,
                "OpenMic",
                widgets::heading(ui, 18.0),
                ui.visuals().text_color(),
            );
        }
        let version_width = if cfg!(debug_assertions) && bar.width() > 830.0 {
            125.0
        } else {
            63.0
        };
        let version = Rect::from_min_max(pos2(bar.right() - version_width, bar.top()), bar.max);
        let mut v = ui.new_child(
            UiBuilder::new()
                .id(Id::new("console-version"))
                .max_rect(version)
                .layout(Layout::right_to_left(Align::Center)),
        );
        self.draw_version(&mut v);
        if version_width > 90.0 {
            v.label(
                RichText::new("dev build")
                    .size(11.0)
                    .color(widgets::text_color(ui, AMBER)),
            )
            .on_hover_text("Development build with automatic updates disabled");
        }
        let start = bar.left() + if narrow { 28.0 } else { 132.0 };
        let available = version.left() - start;
        let font = widgets::heading(ui, if narrow { 12.0 } else { 13.5 });
        let widths = Page::ALL.map(|p| {
            ui.painter()
                .layout_no_wrap(p.title().into(), font.clone(), Color32::WHITE)
                .size()
                .x
        });
        let total = widths.iter().sum::<f32>();
        let icon_space = if icons && available >= total + 150.0 {
            22.0
        } else {
            0.0
        };
        let gutter = ((available - total) / 5.0 - icon_space).clamp(0.0, 40.0);
        let mut x = start + (available - total - 5.0 * (icon_space + gutter)).max(0.0) * 0.5;
        for (page, width) in Page::ALL.into_iter().zip(widths) {
            let width = width + icon_space + gutter;
            let rect = Rect::from_min_size(pos2(x, bar.top()), vec2(width, bar.height()));
            x += width;
            let (caption, dot) = match page {
                Page::Record if self.recorder.is_some() => {
                    if self.recorder.as_ref().is_some_and(|r| r.is_stopping()) {
                        ("Record  • finishing", Some(CYAN))
                    } else {
                        ("Record  ⏺ REC", Some(RED))
                    }
                }
                Page::Dictation if self.dictating.is_some() => {
                    if self
                        .dictating
                        .as_ref()
                        .is_some_and(|r| r.recorder.is_stopping())
                    {
                        ("Dictation  • finishing", Some(CYAN))
                    } else {
                        ("Dictation  • listening", Some(AMBER))
                    }
                }
                _ => (page.title(), None),
            };
            let target = rect.shrink2(vec2(1.0, 3.0));
            let response = ui
                .interact(
                    target,
                    Id::new(("openmic-tab", page.title())),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                self.finish_pad_rename(true);
                if self.page != page {
                    self.cancel_capture();
                }
                self.page = page;
            }
            let selected = self.page == page;
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), caption)
            });
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_selected(selected));
            let paint = ui.painter();
            let fg = if selected {
                widgets::text_color(ui, CYAN)
            } else if response.hovered() {
                ui.visuals().text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            if response.hovered() {
                paint.rect_filled(
                    target.shrink2(vec2(1.0, 2.0)),
                    6.0,
                    ui.visuals().widgets.hovered.weak_bg_fill,
                );
            }
            if selected {
                let underline = Rect::from_center_size(
                    pos2(rect.center().x, rect.bottom() - 1.7),
                    vec2(rect.width() - gutter * 0.5, 3.0),
                );
                paint.rect_filled(underline, 1.5, if dark { CYAN } else { fg });
            }
            if response.has_focus() {
                paint.rect_stroke(
                    target,
                    5.0,
                    ui.visuals().selection.stroke,
                    StrokeKind::Inside,
                );
            }
            if icon_space > 0.0 {
                widgets::paint_nav_icon(
                    paint,
                    pos2(rect.left() + gutter * 0.5 + 7.0, center),
                    page.icon(),
                    fg,
                );
            }
            paint.text(
                pos2(rect.center().x + icon_space * 0.5, center),
                Align2::CENTER_CENTER,
                page.title(),
                font.clone(),
                fg,
            );
            if let Some(c) = dot {
                paint.circle_filled(
                    pos2(rect.right() - gutter * 0.25 - 2.0, center - 9.0),
                    3.0,
                    c,
                );
                response.on_hover_text(caption);
            }
        }
    }

    fn transport(&mut self, ui: &mut Ui, bar: Rect, compact: bool) {
        let wide = bar.width() > 825.0;
        let action_width = if compact {
            if bar.width() < 520.0 { 62.0 } else { 78.0 }
        } else if wide {
            106.0
        } else {
            82.0
        };
        let gap = if compact { 6.0 } else { 10.0 };
        let h = if compact { 32.0 } else { 40.0 };
        let right = Rect::from_center_size(
            pos2(bar.right() - action_width * 0.5, bar.center().y),
            vec2(action_width, h),
        );
        let left = right.translate(vec2(-action_width - gap, 0.0));
        let running = self.running();
        let start = transport_button(ui, left, true, running);
        self.restore_settings_retry_focus(&start, true);
        if start.clicked() {
            widgets::finish_keyboard_activation(ui.ctx());
            self.toggle_running();
            ui.ctx().request_repaint();
        }
        if transport_button(ui, right, false, self.settings.mute)
            .on_hover_text("Silence your voice. Soundboard clips keep playing.")
            .clicked()
        {
            widgets::finish_keyboard_activation(ui.ctx());
            self.settings.mute = !self.settings.mute;
            self.apply_live();
            ui.ctx().request_repaint();
        }
        let state_width = if compact {
            (bar.width() * 0.29).clamp(116.0, 220.0)
        } else {
            (bar.width() * 0.247).min(300.0)
        };
        let state_rect = Rect::from_min_size(bar.min, vec2(state_width, bar.height()));
        self.signal_status(ui, state_rect, compact);
        let spacing = if compact {
            10.0
        } else if wide {
            30.0
        } else {
            18.0
        };
        let meter = Rect::from_min_max(
            pos2(state_rect.right() + spacing, bar.top()),
            pos2(left.left() - spacing, bar.bottom()),
        );
        if !compact {
            for x in [meter.left() - spacing * 0.5, meter.right() + spacing * 0.5] {
                ui.painter().vline(
                    x,
                    bar.top() + 17.0..=bar.bottom() - 17.0,
                    Stroke::new(1.0, widgets::hairline(ui.visuals().dark_mode)),
                );
            }
        }
        let stats = self.engine.as_ref().map(|e| e.stats());
        meters(ui, meter, stats, compact, &mut self.hold);
    }

    fn signal_status(&self, ui: &mut Ui, rect: Rect, compact: bool) {
        let (state, color) = match (self.engine.is_some(), self.mic_silenced()) {
            (true, true) => ("Muted", RED),
            (true, false) if self.settings.mute => ("Talking", GREEN),
            (true, false) => ("Live", GREEN),
            (false, _) if self.waiting_for_device => ("Waiting for a device", AMBER),
            (false, _) => ("Stopped", MUTED),
        };
        let output = self.settings.output.trim();
        let route = if output.is_empty() {
            "Choose an output".to_owned()
        } else {
            format!("To {output}")
        };
        let mut details = Vec::new();
        if self.save_error.is_some() {
            details.push("Settings not saved · retrying…");
        }
        if self.default_mic_sync.attempted.is_some() {
            details.push("Default mic change pending");
        }
        let voice = self.status.0.strip_prefix("Running · voice ");
        if self.status.0 != "Stopped" && voice.is_none() {
            details.push(self.status.0.as_str());
        }
        if self.waiting_for_device {
            details.push("Stop cancels the wait");
        }
        let tone = if self.save_error.is_some() {
            RED
        } else if self.default_mic_sync.attempted.is_some() {
            AMBER
        } else {
            self.status.1
        };
        let warning = details.first().copied();
        if !output.is_empty() || !self.waiting_for_device {
            details.push(&route);
        }
        let probability = voice.map(|value| format!("Speech probability  {value}"));
        if let Some(value) = &probability {
            details.push(value);
        }
        if let Some(error) = &self.save_error {
            details.push(error);
        }
        let mut s = ui.new_child(
            UiBuilder::new()
                .id(Id::new("signal-state"))
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
        );
        s.spacing_mut().item_spacing.y = if compact { 1.0 } else { 3.0 };
        let extra = !compact && details.len() > 1;
        let height = if compact {
            34.0
        } else if extra {
            64.0
        } else {
            46.0
        };
        s.add_space(((rect.height() - height) * 0.5).max(0.0));
        let size = if compact {
            12.0
        } else if self.waiting_for_device {
            15.0
        } else {
            19.0
        };
        s.add(
            egui::Label::new(
                RichText::new(format!("• {state}"))
                    .font(widgets::heading(ui, size))
                    .color(widgets::text_color(ui, color)),
            )
            .truncate(),
        );
        let line = warning.unwrap_or(&route);
        let fg = if warning.is_some() {
            widgets::text_color(ui, tone)
        } else {
            ui.visuals().weak_text_color()
        };
        s.add(
            egui::Label::new(
                RichText::new(line)
                    .size(if compact { 11.0 } else { 12.5 })
                    .color(fg),
            )
            .truncate(),
        );
        if extra {
            s.add(egui::Label::new(RichText::new(details[1]).size(11.5).weak()).truncate());
        }
        ui.interact(rect, Id::new("output-route"), Sense::hover())
            .on_hover_ui(|ui| {
                ui.label(state);
                for text in details {
                    ui.label(text);
                }
            });
    }
}

fn transport_button(ui: &mut Ui, rect: Rect, power: bool, active: bool) -> egui::Response {
    let (label, fill) = match (power, active) {
        (true, false) => ("Start", Some(CYAN)),
        (true, true) => ("Stop", None),
        (false, true) => ("Unmute", Some(RED)),
        (false, false) => ("Mute", None),
    };
    let response = ui
        .interact(rect, Id::new(("console-transport", power)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    let v = ui.visuals();
    let style = ui.style().interact(&response);
    let bg = fill.map(|c| {
        if response.is_pointer_button_down_on() {
            c.gamma_multiply(0.8)
        } else if response.hovered() {
            c.lerp_to_gamma(Color32::WHITE, 0.18)
        } else {
            c
        }
    });
    let fg = if bg.is_some() {
        Color32::from_gray(15)
    } else {
        v.text_color()
    };
    let p = ui.painter();
    p.rect(
        rect,
        8.0,
        bg.unwrap_or(style.weak_bg_fill),
        if bg.is_some() {
            Stroke::NONE
        } else {
            style.bg_stroke
        },
        StrokeKind::Inside,
    );
    if response.has_focus() {
        p.rect_stroke(
            rect.expand(2.0),
            9.0,
            v.selection.stroke,
            StrokeKind::Inside,
        );
    }
    let font = widgets::heading(ui, if rect.width() < 70.0 { 12.0 } else { 14.0 });
    let icon = rect.width() >= 90.0;
    let text = p.layout_no_wrap(label.to_owned(), font, fg);
    let at = rect.center() - text.size() * 0.5 + vec2(if icon { 10.0 } else { 0.0 }, 0.0);
    p.galley(at, text, fg);
    if icon {
        let c = pos2(at.x - 14.0, rect.center().y);
        if power && active {
            p.rect_filled(Rect::from_center_size(c, vec2(10.0, 10.0)), 2.0, fg);
        } else if power {
            p.add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-4.0, -6.0),
                    c + vec2(6.0, 0.0),
                    c + vec2(-4.0, 6.0),
                ],
                fg,
                Stroke::NONE,
            ));
        } else {
            widgets::paint_nav_icon(p, c, widgets::NavIcon::Voice, fg);
            if !active {
                p.line_segment(
                    [c + vec2(-6.0, 6.0), c + vec2(6.0, -6.0)],
                    Stroke::new(1.7, fg),
                );
            }
        }
    }
    response
}

fn db(peak: f32) -> f32 {
    if peak.is_finite() {
        (20.0 * peak.max(1e-6).log10()).clamp(FLOOR, 0.0)
    } else {
        FLOOR
    }
}

fn meters(ui: &Ui, rect: Rect, stats: Option<StatsSnapshot>, compact: bool, hold: &mut [f32; 2]) {
    // Mic is pre-mix. Clips can still raise the output while the mic is muted.
    let levels = stats
        .as_ref()
        .map(|s| [db(s.mic_peak), db(s.out_peak)])
        .unwrap_or([FLOOR; 2]);
    let p = ui.painter_at(rect);
    let weak = ui.visuals().weak_text_color();
    let readout = rect.width() >= 254.0;
    let x = rect.left() + if compact { 31.0 } else { 44.0 };
    let w = (rect.right() - x - if readout { 63.0 } else { 0.0 }).max(8.0);
    let count = (w / if compact { 4.0 } else { 6.0 })
        .floor()
        .clamp(10.0, 128.0) as usize;
    let h = if compact { 8.0 } else { 13.0 };
    let y = rect.center().y - if compact { 0.0 } else { 7.0 };
    let step = if compact { 9.0 } else { 13.0 };
    for (idx, level) in levels.into_iter().enumerate() {
        let center = y + if idx == 0 { -step } else { step };
        let label = if idx == 0 { "MIC" } else { "MIX" };
        p.text(
            pos2(rect.left(), center),
            Align2::LEFT_CENTER,
            label,
            FontId::monospace(11.5),
            weak,
        );
        let text = if level <= FLOOR {
            "—".to_owned()
        } else {
            format!("{level:.1}")
        };
        if readout {
            p.text(
                pos2(rect.right(), center),
                Align2::RIGHT_CENTER,
                format!("{text} dB"),
                FontId::monospace(11.5),
                ui.visuals().text_color(),
            );
        }
        for i in 0..count {
            let f = (i + 1) as f32 / count as f32;
            let threshold = FLOOR * (1.0 - f);
            let color = if threshold > -6.0 {
                RED
            } else if threshold > -15.0 {
                AMBER
            } else if idx == 0 {
                CYAN
            } else {
                GREEN
            };
            let fill = if level >= threshold {
                if ui.visuals().dark_mode {
                    color
                } else {
                    widgets::text_color(ui, color).lerp_to_gamma(color, 0.25)
                }
            } else {
                ui.visuals()
                    .extreme_bg_color
                    .lerp_to_gamma(color, if ui.visuals().dark_mode { 0.17 } else { 0.085 })
            };
            let slot = w / count as f32;
            p.rect_filled(
                Rect::from_min_size(
                    pos2(x + slot * i as f32, center - h * 0.5),
                    vec2((slot - 1.5).max(1.0), h),
                ),
                1.0,
                fill,
            );
        }
        // Let a transient remain visible while the next frame is quieter.
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        hold[idx] = level.max(hold[idx] - 20.0 * dt);
        if hold[idx] > level && stats.is_some() {
            let pos = x + w * (1.0 - hold[idx] / FLOOR);
            p.vline(
                pos,
                center - h * 0.5..=center + h * 0.5,
                Stroke::new(2., ui.visuals().text_color()),
            );
        }
        let track = Rect::from_min_size(
            pos2(rect.left(), center - step),
            vec2(rect.width(), step * 2.0),
        );
        let response = ui.interact(track, Id::new(("console-meter", idx)), Sense::hover());
        let name = if idx == 0 {
            "Processed mic before clips"
        } else {
            "Output including clips"
        };
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Label,
                ui.is_enabled(),
                format!("{name} · {text} dB"),
            )
        });
        response.on_hover_text(name);
    }
    if !compact {
        for mark in [-60, -48, -36, -24, -12, -6, 0] {
            if w < 240.0 && matches!(mark, -6 | -48 | -24) {
                continue;
            }
            let at = pos2(x + w * (1.0 + mark as f32 / 60.0), y + step + 12.0);
            p.text(
                at,
                Align2::CENTER_TOP,
                mark.to_string(),
                FontId::monospace(10.0),
                weak,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn meter_scale_limits_and_invalid_samples() {
        for value in [0., -1., 1e-6, f32::NAN, f32::INFINITY] {
            assert_eq!(db(value), FLOOR);
        }
        assert!((db(0.1) + 20.).abs() < 0.001);
        assert!((db(0.5) + 6.0206).abs() < 0.001);
        assert_eq!(db(1.5), 0.);
    }
}
