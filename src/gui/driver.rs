//! Shared egui/AccessKit test driver.
use super::{App, egui};
pub(super) fn draw(
    app: &mut App,
    ctx: &egui::Context,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    use eframe::App as _;
    let mut frame = eframe::Frame::_new_kittest();
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(ctx.cumulative_frame_nr() as f64 * 0.2),
            events,
            ..Default::default()
        },
        |ui| app.ui(ui, &mut frame),
    )
}

use egui::accesskit::{Node, Role};

// Unique values distinguish the two slider/number pairs in the accessibility tree.
pub(super) const MONITOR_GAIN: f32 = 0.42731;
pub(super) const PLAYBACK: [(Role, &str); 9] = [
    (Role::Button, "Stop clips"),
    (Role::Slider, "volume"),
    (Role::SpinButton, "volume"),
    (Role::CheckBox, "Hear soundboard"),
    (Role::Slider, "monitor volume"),
    (Role::SpinButton, "monitor volume"),
    (Role::CheckBox, "Let clips overlap"),
    (Role::CheckBox, "Lower clips while I talk"),
    (Role::CheckBox, "Match clip volumes"),
];

pub(super) fn matches(node: &Node, role: Role, label: &str) -> bool {
    node.role() == role
        && match label {
            "volume" => node.numeric_value() == Some(f64::from(0.61347f32)),
            "monitor volume" => node.numeric_value() == Some(f64::from(MONITOR_GAIN)),
            _ if role == Role::TextInput => node.placeholder() == Some(label),
            _ => node.label() == Some(label),
        }
}

pub(super) fn control_name(role: Role, label: &str) -> &'static str {
    match (role, label) {
        (Role::Button, _) => "stop",
        (Role::Slider, "volume") => "slider",
        (Role::SpinButton, "volume") => "number",
        (Role::Slider, _) => "monitor-slider",
        (Role::SpinButton, _) => "monitor-number",
        (Role::CheckBox, "Hear soundboard") => "hear",
        (Role::CheckBox, "Let clips overlap") => "overlap",
        (Role::CheckBox, "Lower clips while I talk") => "duck",
        (Role::CheckBox, _) => "match",
        _ => unreachable!(),
    }
}
