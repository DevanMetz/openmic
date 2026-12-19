mod installer;
use super::*;

#[test]
fn voice_settings_heading_and_keyboard_hint_fit_at_zoom() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let hint = "drag or scroll · Tab, then arrows · double-click to reset";
    for zoom in [1.0, 1.25, 1.5] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for (route, dark) in [
            ("missing", true),
            ("missing", false),
            ("connected", true),
            ("connected", false),
            ("custom", true),
            ("custom", false),
        ] {
            for passes in [1, 2] {
                let mut app = App::stopped(config::Settings::default());
                app.settings.setup.dismissed = true;
                if route != "missing" {
                    let cable = "CABLE Input (VB-Audio Virtual Cable)".to_owned();
                    app.settings.output = if route == "connected" {
                        cable.clone()
                    } else {
                        "Headphones".into()
                    };
                    app.outputs = vec![cable, "Headphones".into()];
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
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let target_node = *output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::CheckBox && node.label() == Some("Bypass")
                    })
                    .map(|(id, _)| id)
                    .unwrap();
                draw_voice(
                    &mut app,
                    &ctx,
                    size,
                    vec![egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Focus,
                        target_tree: TreeId::ROOT,
                        target_node,
                        data: None,
                    })],
                );
                for _ in 0..8 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let text_rect = |label| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some((text.visual_bounding_rect(), shape.clip_rect))
                            }
                            _ => None,
                        })
                        .unwrap()
                };
                let (heading, heading_clip) = text_rect("VOICE PROCESSING");
                let (hint, hint_clip) = text_rect(hint);
                assert!(
                    !heading.intersects(hint),
                    "heading and hint overlap at {zoom}: {heading:?}, {hint:?}"
                );
                for (rect, clip) in [(heading, heading_clip), (hint, hint_clip)] {
                    assert!(
                        rect.left() >= clip.left() && rect.right() <= clip.right(),
                        "header fits at {zoom}: {rect:?}, {clip:?}"
                    );
                }
                assert!(app.dirty_since.is_none());
            }
        }
    }
}

use crate::gui::driver::draw as draw_voice;

fn routing_app(long_names: bool) -> App {
    let mut app = App::stopped(config::Settings::default());
    app.settings.setup.dismissed = true;
    let suffix = if long_names {
        " with a long manufacturer and device description".repeat(3)
    } else {
        String::new()
    };
    app.settings.microphone = format!("USB microphone{suffix}");
    app.settings.output = format!("CABLE Input (VB-Audio Virtual Cable){suffix}");
    app.settings.monitor_output = format!("Headphones{suffix}");
    app.inputs = vec![app.settings.microphone.clone()];
    app.outputs = vec![
        app.settings.output.clone(),
        app.settings.monitor_output.clone(),
    ];
    app
}

#[test]
fn voice_installer_offers_download_and_cancel_on_first_launch() {
    let mut app = routing_app(false);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let size = egui::vec2(740., 1400.);
    let check_button = |app: &mut App, name: &str| {
        for _ in 0..3 {
            draw_voice(app, &ctx, size, vec![]);
        }
        let output = draw_voice(app, &ctx, size, vec![]);
        let tree = output.platform_output.accesskit_update.unwrap();
        assert!(
            tree.nodes.iter().any(|(_, node)| {
                node.role() == egui::accesskit::Role::Button
                    && node.label() == Some(name)
                    && !node.is_disabled()
            }),
            "Missing {name}"
        );
    };
    check_button(&mut app, "Download AI Voices");
    let (tx, result) = crossbeam_channel::bounded(1);
    app.voice_install = Some(crate::voice_install::Job {
        progress: Default::default(),
        result,
    });
    check_button(&mut app, "Cancel download");
    tx.send(Err("offline".into())).unwrap();
    app.poll_voice_install();
    assert!(
        app.voice_install_status
            .as_ref()
            .unwrap()
            .0
            .contains("offline")
    );
    check_button(&mut app, "Download AI Voices");
    assert!(!app.ai_enabled);
}

#[test]
fn native_selection_follows_the_saved_model_and_resets_to_off() {
    let mut app = routing_app(false);
    app.ai_models = ["One", "Two"]
        .map(|name| crate::rvc::Model {
            natural: false,
            label: name.into(),
            path: name.into(),
        })
        .to_vec();
    app.settings.ai_model = Some("Two".into());
    app.settings.ai_pitch = 5;
    assert!(app.voice_selection().is_none());
    app.ai_enabled = true;
    app.ai_pass = true;
    let Some(crate::ai_voice::Selection::Local(model, _, 5, true)) = app.voice_selection() else {
        panic!("expected native model")
    };
    assert_eq!(model.label, "Two");
    app.settings.hidden_voices.push("Two".into());
    assert_eq!(app.selected_voice().unwrap().label, "One");
    app.settings.hidden_voices.push("One".into());
    assert!(app.voice_selection().is_none());
    app.settings.hidden_voices.clear();
    app.ai_models.clear();
    assert!(app.voice_selection().is_none());
}

#[test]
fn routing_and_effect_selectors_fit_and_have_named_purposes_at_zoom() {
    use egui::accesskit::Role;
    for dark in [true, false] {
        for passes in [1, 2] {
            for long_names in [false, true] {
                let mut app = routing_app(long_names);
                let original = serde_json::to_value(&app.settings).unwrap();
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                widgets::configure_text_styles(&ctx);
                ctx.enable_accesskit();
                for zoom in [1.0, 1.25, 1.5, 1.0] {
                    ctx.options_mut(|options| options.zoom_factor = zoom);
                    let size = egui::vec2(700.0, 420.0) / zoom;
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                    assert_eq!(
                        tree.nodes
                            .iter()
                            .filter(|(_, node)| node.role() == Role::ComboBox)
                            .count(),
                        7
                    );
                    for (purpose, value) in [
                        ("Microphone", app.settings.microphone.as_str()),
                        ("Processed output", app.settings.output.as_str()),
                        ("Monitor output", app.settings.monitor_output.as_str()),
                        ("Voice", "Natural"),
                        ("Filter", "Flat"),
                        ("Space", "Dry"),
                        ("Voice model", "No models"),
                    ] {
                        let (_, node) = tree
                            .nodes
                            .iter()
                            .find(|(_, node)| {
                                node.role() == Role::ComboBox && node.value() == Some(value)
                            })
                            .unwrap();
                        let bounds = node.bounds().unwrap();
                        assert!(
                            bounds.x0 >= 8.0 && bounds.x1 <= f64::from(size.x),
                            "{purpose} fits the viewport; zoom={zoom}, passes={passes}, long_names={long_names}: {bounds:?}"
                        );
                        let label = *tree
                            .nodes
                            .iter()
                            .find(|(_, node)| {
                                node.role() == Role::Label && node.value() == Some(purpose)
                            })
                            .map(|(id, _)| id)
                            .unwrap();
                        assert!(
                            node.labelled_by().contains(&label),
                            "screen readers identify {purpose}, including its full device name"
                        );
                    }
                    assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                    assert!(app.engine.is_none() && app.dirty_since.is_none());
                }
            }
        }
    }
}

#[test]
fn routing_focus_reveals_devices_below_the_checklist() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let size = egui::vec2(700.0, 420.0) / 1.5;
    for dark in [true, false] {
        for passes in [1, 2] {
            for assistive in [false, true] {
                for index in 0..3 {
                    let mut app = routing_app(true);
                    app.settings.setup.dismissed = false;
                    let original = serde_json::to_value(&app.settings).unwrap();
                    let value = [
                        &app.settings.microphone,
                        &app.settings.output,
                        &app.settings.monitor_output,
                    ][index]
                        .clone();
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| {
                        options.max_passes = passes.try_into().unwrap();
                        options.zoom_factor = 1.5;
                    });
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    widgets::configure_text_styles(&ctx);
                    ctx.enable_accesskit();
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == Role::ComboBox && node.value() == Some(value.as_str())
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    let key = |modifiers| egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    };
                    if assistive {
                        draw_voice(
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
                            let output =
                                draw_voice(&mut app, &ctx, size, vec![key(egui::Modifiers::NONE)]);
                            if output.platform_output.accesskit_update.unwrap().focus == target {
                                reached = true;
                                break;
                            }
                        }
                        assert!(reached, "Tab reaches device {index}");
                    }
                    for modifiers in [
                        None,
                        Some(egui::Modifiers::SHIFT),
                        Some(egui::Modifiers::NONE),
                    ] {
                        if let Some(modifiers) = modifiers {
                            draw_voice(&mut app, &ctx, size, vec![key(modifiers)]);
                        }
                        for _ in 0..8 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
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
                    let rect = egui::Rect::from_min_max(
                        egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                        egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                    );
                    assert!(output.shapes.iter().any(|shape| shape.clip_rect.contains_rect(rect)
                        && matches!(&shape.shape, egui::Shape::Rect(shape) if shape.rect.intersects(rect))),
                        "focused device {index} is visible; passes={passes}, assistive={assistive}: {rect:?}");
                    assert!(!egui::Popup::is_any_open(&ctx));
                    assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                    assert!(app.engine.is_none() && app.dirty_since.is_none());
                }
            }
        }
    }
}

#[test]
fn long_device_menus_fit_and_selection_changes_only_the_requested_route() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for zoom in [1.0, 1.5] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for dark in [true, false] {
            for passes in [1, 2] {
                let mut app = routing_app(true);
                let alternate = format!(
                    "Second USB microphone{}",
                    " with a long manufacturer and device description".repeat(3)
                );
                app.inputs.push(alternate.clone());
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
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let target = *output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == Role::ComboBox
                            && node.value() == Some(app.settings.microphone.as_str())
                    })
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
                draw_voice(&mut app, &ctx, size, vec![action(Action::Focus, target)]);
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let popup_id = ctx.memory(|memory| memory.focused()).unwrap().with("popup");
                draw_voice(&mut app, &ctx, size, vec![key(egui::Key::Enter)]);
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                assert!(egui::Popup::is_any_open(&ctx));
                let rect = egui::AreaState::load(&ctx, popup_id).unwrap().rect();
                assert!(
                    rect.left() >= 0.0 && rect.right() <= size.x,
                    "long device names keep the menu within the window; zoom={zoom}, passes={passes}: {rect:?}"
                );
                draw_voice(&mut app, &ctx, size, vec![key(egui::Key::Escape)]);
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                assert!(!egui::Popup::is_any_open(&ctx));
                assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                draw_voice(
                    &mut app,
                    &ctx,
                    size,
                    vec![action(Action::Focus, target), key(egui::Key::Enter)],
                );
                for _ in 0..6 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let choice = *output
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(alternate.as_str()))
                    .map(|(id, _)| id)
                    .unwrap();
                if passes == 1 {
                    let mut reached = false;
                    for _ in 0..8 {
                        let output = draw_voice(&mut app, &ctx, size, vec![key(egui::Key::Tab)]);
                        if output.platform_output.accesskit_update.unwrap().focus == choice {
                            reached = true;
                            break;
                        }
                    }
                    assert!(
                        reached,
                        "Tab reaches the alternate microphone inside the menu"
                    );
                    draw_voice(&mut app, &ctx, size, vec![key(egui::Key::Enter)]);
                } else {
                    draw_voice(&mut app, &ctx, size, vec![action(Action::Click, choice)]);
                }
                for _ in 0..6 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let mut expected = original;
                expected["microphone"] = alternate.into();
                assert_eq!(serde_json::to_value(&app.settings).unwrap(), expected);
                assert!(app.engine.is_none() && app.dirty_since.is_some());
                assert!(!egui::Popup::is_any_open(&ctx));
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                assert_eq!(
                    output.platform_output.accesskit_update.unwrap().focus,
                    target
                );
            }
        }
    }
}

#[test]
#[ignore = "writes routing and device-menu screenshots"]
fn snapshot_zoomed_device_routing() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for (zoom, scale) in [(1.0, "standard"), (1.5, "zoomed")] {
        let size = egui::vec2(700.0, 420.0) / zoom;
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            for scene in [
                "routing",
                "checklist",
                "microphone-focus",
                "monitor-focus",
                "menu",
            ] {
                let mut app = routing_app(true);
                app.settings.setup.dismissed = matches!(scene, "routing" | "menu");
                app.inputs.push(format!(
                    "Second USB microphone{}",
                    " with a long manufacturer and device description".repeat(3)
                ));
                let original = serde_json::to_value(&app.settings).unwrap();
                let mut events = vec![Vec::new(); 3];
                if matches!(scene, "microphone-focus" | "monitor-focus" | "menu") {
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
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let value = if scene == "monitor-focus" {
                        &app.settings.monitor_output
                    } else {
                        &app.settings.microphone
                    };
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.role() == Role::ComboBox && node.value() == Some(value.as_str())
                        })
                        .map(|(id, _)| id)
                        .unwrap();
                    events.push(vec![egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Focus,
                        target_tree: TreeId::ROOT,
                        target_node: target,
                        data: None,
                    })]);
                    events.extend(vec![Vec::new(); 8]);
                    if scene == "menu" {
                        events.push(vec![egui::Event::Key {
                            key: egui::Key::Enter,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        }]);
                    }
                }
                let image = super::super::snapshot::snapshot_with_events(
                    &mut app,
                    &format!("voice-{scene}-{scale}-{theme}"),
                    size,
                    zoom,
                    dark,
                    events,
                );
                println!("SNAPSHOT {}", image.display());
                assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                assert!(app.engine.is_none() && app.dirty_since.is_none());
            }
        }
    }
}

#[test]
fn assistive_focus_and_keyboard_activation_change_only_the_requested_control() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for dark in [true, false] {
        for passes in [1, 2] {
            for (old_role, old_label, new_role, new_label, key, field) in [
                (
                    Role::Button,
                    "Soundboard",
                    Role::CheckBox,
                    "Remove noise",
                    egui::Key::Space,
                    "noise",
                ),
                (
                    Role::CheckBox,
                    "Remove rumble",
                    Role::CheckBox,
                    "Remove noise",
                    egui::Key::Space,
                    "noise",
                ),
                (
                    Role::CheckBox,
                    "Remove noise",
                    Role::CheckBox,
                    "Remove rumble",
                    egui::Key::Space,
                    "rumble",
                ),
                (
                    Role::CheckBox,
                    "Remove rumble",
                    Role::Link,
                    "DeepFilterNet",
                    egui::Key::Enter,
                    "model",
                ),
                (
                    Role::Link,
                    "DeepFilterNet",
                    Role::CheckBox,
                    "Speech gate",
                    egui::Key::Enter,
                    "voice",
                ),
                (
                    Role::CheckBox,
                    "Speech gate",
                    Role::Link,
                    "DeepFilterNet",
                    egui::Key::Space,
                    "model",
                ),
            ] {
                let mut app = App::stopped(config::Settings {
                    strength: 0.74321,
                    highpass_hz: 137.25,
                    monitor_volume: 0.43561,
                    ..Default::default()
                });
                app.settings.setup.dismissed = true;
                let page = app.page;
                let original = app.settings.processing();
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                ctx.enable_accesskit();
                let size = egui::vec2(760.0, 880.0);
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let [old, new] =
                    [(old_role, old_label), (new_role, new_label)].map(|(role, label)| {
                        *tree
                            .nodes
                            .iter()
                            .find(|(_, node)| node.role() == role && node.label() == Some(label))
                            .map(|(id, _)| id)
                            .unwrap()
                    });
                let focus = |target_node| {
                    egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Focus,
                        target_tree: TreeId::ROOT,
                        target_node,
                        data: None,
                    })
                };
                draw_voice(&mut app, &ctx, size, vec![focus(old)]);
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                assert_eq!(
                    output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .focus,
                    old
                );
                assert!(app.dirty_since.is_none());
                draw_voice(
                    &mut app,
                    &ctx,
                    size,
                    vec![
                        focus(new),
                        egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
                for _ in 0..7 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let mut expected = original;
                match field {
                    "noise" => expected.strength = 0.0,
                    "rumble" => expected.highpass = !expected.highpass,
                    "model" => expected.model = crate::dsp::Model::Rnnoise,
                    "voice" => expected.voice_gate = !expected.voice_gate,
                    _ => unreachable!(),
                }
                assert_eq!(
                    app.page, page,
                    "the key must not activate the old {old_label} navigation button"
                );
                assert_eq!(
                    app.settings.processing(),
                    expected,
                    "{key:?} belongs only to the requested {new_label}"
                );
                assert_eq!(app.settings.monitor_volume, 0.43561);
                assert!(!app.settings.monitor);
                assert!(app.dirty_since.is_some());
                assert_eq!(
                    output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .focus,
                    new
                );
            }
        }
    }
}

#[test]
fn escape_cancels_activation_waiting_for_focus() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for dark in [true, false] {
        for (role, label, modifiers) in [
            (Role::Button, "Soundboard", None),
            (Role::Slider, "Remove rumble", Some(egui::Modifiers::NONE)),
            (Role::Link, "DeepFilterNet", Some(egui::Modifiers::SHIFT)),
        ] {
            let mut app = App::stopped(config::Settings {
                strength: 0.74321,
                ..Default::default()
            });
            app.settings.setup.dismissed = true;
            let page = app.page;
            let original = app.settings.processing();
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = 1.try_into().unwrap());
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            ctx.enable_accesskit();
            let size = egui::vec2(760.0, 880.0);
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            let tree = output.platform_output.accesskit_update.as_ref().unwrap();
            let [old, new] =
                [(role, label), (Role::CheckBox, "Remove noise")].map(|(role, label)| {
                    *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.role() == role && node.label() == Some(label))
                        .map(|(id, _)| id)
                        .unwrap()
                });
            let focus = |target_node| {
                egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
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
            draw_voice(&mut app, &ctx, size, vec![focus(old)]);
            for _ in 0..2 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let movement = modifiers.map_or_else(
                || focus(new),
                |modifiers| egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            );
            draw_voice(&mut app, &ctx, size, vec![movement, key(egui::Key::Space)]);
            assert_eq!(
                app.settings.processing(),
                original,
                "the command waits for focus"
            );
            draw_voice(&mut app, &ctx, size, vec![key(egui::Key::Escape)]);
            for _ in 0..4 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            assert_eq!(
                app.settings.processing(),
                original,
                "Escape discards the unseen activation"
            );
            assert_eq!(app.page, page);
            assert!(app.dirty_since.is_none());
            draw_voice(
                &mut app,
                &ctx,
                size,
                vec![focus(new), key(egui::Key::Space)],
            );
            for _ in 0..5 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let mut expected = original;
            expected.strength = 0.0;
            assert_eq!(
                app.settings.processing(),
                expected,
                "a fresh command still works after cancellation"
            );
            assert_eq!(app.page, page);
            assert!(app.dirty_since.is_some());
        }
    }
}

#[test]
fn batched_tab_activation_uses_the_new_focus_once() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for dark in [true, false] {
        for passes in [1, 2] {
            for key in [egui::Key::Space, egui::Key::Enter] {
                for (old_role, old_label, new_role, new_label, backwards, field) in [
                    (
                        Role::Link,
                        "DeepFilterNet",
                        Role::CheckBox,
                        "Speech gate",
                        false,
                        "voice",
                    ),
                    (
                        Role::CheckBox,
                        "Speech gate",
                        Role::Link,
                        "DeepFilterNet",
                        true,
                        "model",
                    ),
                    (
                        Role::Slider,
                        "Remove rumble",
                        Role::CheckBox,
                        "Remove noise",
                        false,
                        "noise",
                    ),
                    (
                        Role::Slider,
                        "Speech gate",
                        Role::CheckBox,
                        "Quiet cut-off",
                        false,
                        "gate",
                    ),
                    (
                        Role::Slider,
                        "Quiet cut-off",
                        Role::CheckBox,
                        "Quiet cut-off",
                        true,
                        "gate",
                    ),
                    (
                        Role::CheckBox,
                        "Remove rumble",
                        Role::Slider,
                        "Your mic",
                        true,
                        "none",
                    ),
                    (
                        Role::Link,
                        "DeepFilterNet",
                        Role::CheckBox,
                        "Speech gate",
                        false,
                        "both",
                    ),
                    (
                        Role::CheckBox,
                        "Speech gate",
                        Role::Link,
                        "DeepFilterNet",
                        true,
                        "both",
                    ),
                ] {
                    let mut app = App::stopped(config::Settings {
                        strength: 0.74321,
                        highpass_hz: 137.25,
                        voice_threshold: 0.61347,
                        monitor_volume: 0.43561,
                        ..Default::default()
                    });
                    app.settings.setup.dismissed = true;
                    let page = app.page;
                    let original = app.settings.processing();
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    ctx.enable_accesskit();
                    let size = egui::vec2(760.0, 880.0);
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                    let [old, new] =
                        [(old_role, old_label), (new_role, new_label)].map(|(role, label)| {
                            *tree
                                .nodes
                                .iter()
                                .find(|(_, node)| {
                                    node.role() == role && node.label() == Some(label)
                                })
                                .map(|(id, _)| id)
                                .unwrap()
                        });
                    draw_voice(
                        &mut app,
                        &ctx,
                        size,
                        vec![egui::Event::AccessKitActionRequest(ActionRequest {
                            action: Action::Focus,
                            target_tree: TreeId::ROOT,
                            target_node: old,
                            data: None,
                        })],
                    );
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let mut clicked = Vec::new();
                    let command = |pressed| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    };
                    let mut events = if field == "both" {
                        vec![command(true), command(false)]
                    } else {
                        Vec::new()
                    };
                    events.extend([
                        egui::Event::Key {
                            key: egui::Key::Tab,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: if backwards {
                                egui::Modifiers::SHIFT
                            } else {
                                egui::Modifiers::NONE
                            },
                        },
                        command(true),
                    ]);
                    for _ in 0..8 {
                        let output = draw_voice(&mut app, &ctx, size, std::mem::take(&mut events));
                        clicked.extend(output.platform_output.events.iter().filter_map(|event| {
                            match event {
                                egui::output::OutputEvent::Clicked(info) => info.label.clone(),
                                _ => None,
                            }
                        }));
                    }
                    let mut expected = original;
                    match field {
                        "voice" => expected.voice_gate = !expected.voice_gate,
                        "model" => expected.model = crate::dsp::Model::Rnnoise,
                        "noise" => expected.strength = 0.0,
                        "gate" => expected.gate = !expected.gate,
                        "both" => {
                            expected.model = crate::dsp::Model::Rnnoise;
                            expected.voice_gate = !expected.voice_gate;
                        }
                        "none" => {}
                        _ => unreachable!(),
                    }
                    assert_eq!(
                        app.settings.processing(),
                        expected,
                        "{key:?} after Tab belongs to {new_label}; backwards={backwards}, passes={passes}"
                    );
                    let expected_clicks = if field == "both" {
                        vec![old_label, new_label]
                    } else {
                        vec![new_label]
                    };
                    assert_eq!(
                        clicked, expected_clicks,
                        "each control reports its activation once, in input order"
                    );
                    assert_eq!(app.page, page);
                    assert_eq!(app.settings.monitor_volume, 0.43561);
                    assert!(!app.settings.monitor);
                    assert_eq!(app.dirty_since.is_some(), field != "none");
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    assert_eq!(
                        output
                            .platform_output
                            .accesskit_update
                            .as_ref()
                            .unwrap()
                            .focus,
                        new
                    );
                }
            }
        }
    }
}

#[test]
fn voice_controls_fit_and_keep_identity_when_text_size_changes() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let controls = [
        (Role::Slider, "Your mic", Some("+3.4 dB")),
        (Role::Slider, "Remove rumble", Some("137 Hz")),
        (Role::Slider, "Remove noise", Some("74%")),
        (Role::Slider, "Speech gate", Some("61%")),
        (Role::Slider, "Quiet cut-off", Some("-43 dB")),
        (Role::Slider, "Mic output", Some("-2.3 dB")),
        (Role::Slider, "Hear yourself", Some("44%")),
        (Role::CheckBox, "Remove rumble", None),
        (Role::CheckBox, "Remove noise", None),
        (Role::CheckBox, "Speech gate", None),
        (Role::CheckBox, "Quiet cut-off", None),
        (Role::CheckBox, "Hear yourself", None),
        (Role::Link, "DeepFilterNet", None),
    ];
    for dark in [true, false] {
        for passes in [1, 2] {
            for assistive in [false, true] {
                let mut app = App::stopped(config::Settings {
                    input_gain_db: 3.37,
                    highpass_hz: 137.25,
                    strength: 0.74321,
                    voice_threshold: 0.61347,
                    gate_threshold_db: -43.27,
                    output_gain_db: -2.33,
                    monitor_volume: 0.43561,
                    ..Default::default()
                });
                app.settings.setup.dismissed = true;
                app.settings.output = "CABLE Input (VB-Audio Virtual Cable)".into();
                app.outputs = vec![app.settings.output.clone()];
                let original = serde_json::to_value(&app.settings).unwrap();
                let ctx = egui::Context::default();
                ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                ctx.set_visuals(if dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
                widgets::configure_text_styles(&ctx);
                ctx.enable_accesskit();
                let mut ids = Vec::new();
                let mut size = egui::vec2(700.0, 420.0);
                for (transition, zoom) in [1.0, 1.25, 1.0, 1.5, 1.0].into_iter().enumerate() {
                    let keep = (transition > 0).then(|| {
                        let index = [0, 11, 12, 6][transition - 1];
                        (ids[index], controls[index].0, controls[index].1)
                    });
                    if let Some((target_node, _, _)) = keep {
                        draw_voice(
                            &mut app,
                            &ctx,
                            size,
                            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                                action: Action::Focus,
                                target_tree: TreeId::ROOT,
                                target_node,
                                data: None,
                            })],
                        );
                        for _ in 0..8 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                    }
                    ctx.options_mut(|options| options.zoom_factor = zoom);
                    size = egui::vec2(700.0, 420.0) / zoom;
                    for _ in 0..8 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    if let Some((target, role, label)) = keep {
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
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                        );
                        assert!(
                            output
                                .shapes
                                .iter()
                                .any(|shape| shape.clip_rect.contains_rect(rect)
                                    && match &shape.shape {
                                        egui::Shape::Rect(outline) if role != Role::Link =>
                                            outline.rect == rect && outline.stroke.width == 2.0,
                                        egui::Shape::Text(link) if role == Role::Link =>
                                            link.galley.text() == label
                                                && link.underline.width > 0.0,
                                        _ => false,
                                    }),
                            "{label} stays visible when text size changes to {zoom}: {rect:?}"
                        );
                    }
                    for (index, (role, label, value)) in controls.into_iter().enumerate() {
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        let target = *output
                            .platform_output
                            .accesskit_update
                            .unwrap()
                            .nodes
                            .iter()
                            .find(|(_, node)| node.role() == role && node.label() == Some(label))
                            .map(|(id, _)| id)
                            .unwrap();
                        if ids.len() == index {
                            ids.push(target);
                        } else {
                            assert_eq!(ids[index], target, "{label} keeps its identity at {zoom}");
                        }
                        let tab = |modifiers| egui::Event::Key {
                            key: egui::Key::Tab,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers,
                        };
                        if assistive {
                            draw_voice(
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
                            for _ in 0..80 {
                                let output = draw_voice(
                                    &mut app,
                                    &ctx,
                                    size,
                                    vec![tab(egui::Modifiers::NONE)],
                                );
                                if output.platform_output.accesskit_update.unwrap().focus == target
                                {
                                    reached = true;
                                    break;
                                }
                            }
                            assert!(reached, "Tab reaches {label} at {zoom}");
                        }
                        for _ in 0..8 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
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
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                        );
                        assert!(
                            output
                                .shapes
                                .iter()
                                .any(|shape| shape.clip_rect.contains_rect(rect)
                                    && match &shape.shape {
                                        egui::Shape::Rect(outline) if role != Role::Link =>
                                            outline.rect == rect && outline.stroke.width == 2.0,
                                        egui::Shape::Text(link) if role == Role::Link =>
                                            link.galley.text() == label
                                                && link.underline.width > 0.0,
                                        _ => false,
                                    }),
                            "{role:?} {label} fits at {zoom}; passes={passes}, assistive={assistive}: {rect:?}"
                        );
                        if role == Role::Slider {
                            for shape in &output.shapes {
                                if shape.clip_rect == rect
                                    && let egui::Shape::Text(text) = &shape.shape
                                {
                                    assert!(
                                        rect.contains_rect(text.visual_bounding_rect()),
                                        "{label}'s plot hint fits at {zoom}"
                                    );
                                }
                            }
                        }
                        if let Some(value) = value {
                            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text)
                                if text.galley.text() == value && shape.clip_rect.contains_rect(text.visual_bounding_rect()))),
                                "{label}'s displayed {value} is visible beside its control at {zoom}");
                        }
                        assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                        assert!(app.dirty_since.is_none());
                    }
                }
            }
        }
    }
}

#[test]
fn voice_row_focus_stays_visible_when_only_the_window_height_changes() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let controls = [
        (Role::Slider, "Your mic"),
        (Role::Slider, "Remove rumble"),
        (Role::Slider, "Remove noise"),
        (Role::Slider, "Speech gate"),
        (Role::Slider, "Quiet cut-off"),
        (Role::Slider, "Mic output"),
        (Role::Slider, "Hear yourself"),
        (Role::CheckBox, "Remove rumble"),
        (Role::CheckBox, "Remove noise"),
        (Role::CheckBox, "Speech gate"),
        (Role::CheckBox, "Quiet cut-off"),
        (Role::CheckBox, "Hear yourself"),
        (Role::Link, "DeepFilterNet"),
    ];
    for dark in [true, false] {
        for passes in [1, 2] {
            for zoom in [1.0, 1.5] {
                for width in [700.0, 900.0] {
                    for (role, label) in controls {
                        let mut app = routing_app(false);
                        app.settings.input_gain_db = 3.37;
                        app.settings.highpass_hz = 137.25;
                        app.settings.strength = 0.74321;
                        app.settings.voice_threshold = 0.61347;
                        app.settings.gate_threshold_db = -43.27;
                        app.settings.output_gain_db = -2.33;
                        app.settings.monitor_volume = 0.43561;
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
                        let mut size = egui::vec2(width, 880.0) / zoom;
                        for _ in 0..3 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        let target = *output
                            .platform_output
                            .accesskit_update
                            .unwrap()
                            .nodes
                            .iter()
                            .find(|(_, node)| node.role() == role && node.label() == Some(label))
                            .map(|(id, _)| id)
                            .unwrap();
                        draw_voice(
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
                        for _ in 0..8 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        for height in [420.0, 880.0, 420.0] {
                            size.y = height / zoom;
                            for _ in 0..8 {
                                draw_voice(&mut app, &ctx, size, Vec::new());
                            }
                            let output = draw_voice(&mut app, &ctx, size, Vec::new());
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
                            let rect = egui::Rect::from_min_max(
                                egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                                egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                            );
                            assert!(
                                rect.top() >= 44.0
                                    && rect.bottom() <= size.y
                                    && output.shapes.iter().any(|shape| shape
                                        .clip_rect
                                        .contains_rect(rect)
                                        && match &shape.shape {
                                            egui::Shape::Rect(outline) if role != Role::Link =>
                                                outline.rect == rect && outline.stroke.width == 2.0,
                                            egui::Shape::Text(link) if role == Role::Link =>
                                                link.galley.text() == label
                                                    && link.underline.width > 0.0,
                                            _ => false,
                                        }),
                                "{role:?} {label} fits after a height-only resize: width={width}, height={height}, zoom={zoom}, passes={passes}: {rect:?}"
                            );
                            assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                            assert!(app.dirty_since.is_none() && app.engine.is_none());
                        }
                        draw_voice(
                            &mut app,
                            &ctx,
                            size,
                            vec![
                                egui::Event::PointerMoved(egui::pos2(5.0, size.y * 0.6)),
                                egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, 1000.0),
                                    modifiers: egui::Modifiers::NONE,
                                    phase: egui::TouchPhase::Move,
                                },
                            ],
                        );
                        for _ in 0..8 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        let before = output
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
                        // At 900 points the processing column starts at the top.
                        // The final fader still requires a scroll in either layout.
                        if role == Role::Slider && label == "Hear yourself" {
                            assert!(
                                before.y1 > f64::from(size.y),
                                "manual scrolling can leave the focused monitor slider off screen"
                            );
                        }
                        for _ in 0..8 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        let tree = output.platform_output.accesskit_update.unwrap();
                        assert_eq!(tree.focus, target);
                        assert_eq!(
                            tree.nodes
                                .iter()
                                .find(|(id, _)| *id == target)
                                .unwrap()
                                .1
                                .bounds()
                                .unwrap(),
                            before,
                            "manual scrolling does not snap back to {label}"
                        );
                        assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                        assert!(app.dirty_since.is_none() && app.engine.is_none());
                    }
                }
            }
        }
    }
}

#[test]
fn voice_keyboard_controls_scroll_into_view_and_apply_batched_input() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let controls = [
        (Role::Slider, "Your mic"),
        (Role::Slider, "Remove rumble"),
        (Role::Slider, "Remove noise"),
        (Role::Slider, "Speech gate"),
        (Role::Slider, "Quiet cut-off"),
        (Role::Slider, "Mic output"),
        (Role::Slider, "Hear yourself"),
        (Role::CheckBox, "Remove rumble"),
        (Role::CheckBox, "Remove noise"),
        (Role::CheckBox, "Speech gate"),
        (Role::CheckBox, "Quiet cut-off"),
        (Role::CheckBox, "Hear yourself"),
        (Role::Link, "DeepFilterNet"),
    ];
    for (dark, zoom) in [
        (true, 1.0),
        (false, 1.0),
        (true, 1.25),
        (false, 1.25),
        (true, 1.5),
        (false, 1.5),
    ] {
        let mut app = App::stopped(config::Settings::default());
        app.settings.setup.dismissed = true;
        app.settings.input_gain_db = 3.37;
        app.settings.highpass_hz = 137.25;
        app.settings.monitor_volume = 0.43561;
        let original = app.settings.processing();
        let ctx = egui::Context::default();
        ctx.options_mut(|options| {
            options.max_passes = 1.try_into().unwrap();
            options.zoom_factor = zoom;
        });
        ctx.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        ctx.enable_accesskit();
        let size = egui::vec2(700.0, 420.0) / zoom;
        for _ in 0..3 {
            draw_voice(&mut app, &ctx, size, Vec::new());
        }
        let mut visited = std::collections::HashSet::new();
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        for _ in 0..80 {
            let output = draw_voice(
                &mut app,
                &ctx,
                size,
                vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
            );
            if ctx.memory(|memory| memory.focused()).is_none() {
                continue;
            }
            let tree = output.platform_output.accesskit_update.as_ref().unwrap();
            let node = &tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .unwrap()
                .1;
            let role = node.role();
            if !node
                .label()
                .is_some_and(|label| controls.contains(&(role, label)))
            {
                continue;
            }
            let name = node.label().unwrap().to_owned();
            for _ in 0..6 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            let tree = output.platform_output.accesskit_update.as_ref().unwrap();
            let node = &tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .unwrap()
                .1;
            assert_eq!(node.label(), Some(name.as_str()));
            assert_eq!(node.role(), role);
            let bounds = node.bounds().unwrap();
            let rect = egui::Rect::from_min_max(
                egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
            );
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|shape| shape.clip_rect.contains_rect(rect)
                        && match &shape.shape {
                            egui::Shape::Rect(outline) if role != Role::Link =>
                                outline.rect == rect && outline.stroke.width == 2.0,
                            egui::Shape::Text(link) if role == Role::Link =>
                                link.galley.text() == name && link.underline.width > 0.0,
                            _ => false,
                        }),
                "the focused {role:?} {name} and its focus indicator are fully visible"
            );
            visited.insert((role, name));
            if visited.len() == controls.len() {
                break;
            }
        }
        assert_eq!(
            visited,
            controls
                .into_iter()
                .map(|(role, label)| (role, label.to_owned()))
                .collect()
        );
        assert_eq!(app.settings.processing(), original);
        assert_eq!(app.settings.monitor_volume, 0.43561);
        assert!(app.dirty_since.is_none(), "Tab preserves saved values");
        for _ in 0..2 {
            draw_voice(
                &mut app,
                &ctx,
                size,
                vec![key(egui::Key::Tab, egui::Modifiers::SHIFT)],
            );
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
        }
        let output = draw_voice(&mut app, &ctx, size, Vec::new());
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        assert_eq!(
            tree.nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .unwrap()
                .1
                .label(),
            Some("Mic output")
        );
        let rumble_switch = *tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == Role::CheckBox && node.label() == Some("Remove rumble")
            })
            .map(|(id, _)| id)
            .unwrap();
        draw_voice(
            &mut app,
            &ctx,
            size,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: rumble_switch,
                data: None,
            })],
        );
        for _ in 0..2 {
            draw_voice(&mut app, &ctx, size, Vec::new());
        }
        draw_voice(
            &mut app,
            &ctx,
            size,
            vec![
                key(egui::Key::Tab, egui::Modifiers::NONE),
                key(egui::Key::ArrowUp, egui::Modifiers::NONE),
            ],
        );
        for _ in 0..6 {
            draw_voice(&mut app, &ctx, size, Vec::new());
        }
        let mut expected = original;
        expected.highpass_hz = 138.0;
        assert_eq!(
            app.settings.processing(),
            expected,
            "a batched Tab and arrow edits the new control"
        );
        assert_eq!(app.settings.monitor_volume, 0.43561);
        assert!(
            app.dirty_since.is_some(),
            "keyboard edits enter the normal settings save path"
        );
    }
}

#[test]
#[ignore]
fn snapshot_responsive_voice_rows() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for (zoom, scale) in [(1.0, "standard"), (1.25, "medium"), (1.5, "zoomed")] {
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            for live in [false, true] {
                for (role, label, scene) in [
                    (Role::Slider, "Your mic", "mic"),
                    (Role::Link, "DeepFilterNet", "model"),
                    (Role::Slider, "Hear yourself", "monitor"),
                    (Role::Slider, "Your mic", "overview"),
                ] {
                    if scene == "overview" && zoom != 1.5 {
                        continue;
                    }
                    let mut app = App::stopped(config::Settings {
                        microphone: "Test microphone".into(),
                        output: "CABLE Input (VB-Audio Virtual Cable)".into(),
                        input_gain_db: 3.37,
                        highpass_hz: 137.25,
                        strength: 0.74321,
                        voice_threshold: 0.61347,
                        gate_threshold_db: -43.27,
                        output_gain_db: -2.33,
                        monitor_volume: 0.43561,
                        ..Default::default()
                    });
                    app.settings.setup.dismissed = true;
                    app.inputs = vec![app.settings.microphone.clone()];
                    app.outputs = vec![app.settings.output.clone()];
                    if live {
                        app.demo_frames = super::super::snapshot::demo_frames();
                    }
                    let original = serde_json::to_value(&app.settings).unwrap();
                    let size =
                        egui::vec2(700.0, if scene == "overview" { 1600.0 } else { 420.0 }) / zoom;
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
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let mut events = vec![Vec::new(); 3];
                    if scene != "overview" {
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        let target_node = *output
                            .platform_output
                            .accesskit_update
                            .unwrap()
                            .nodes
                            .iter()
                            .find(|(_, node)| node.role() == role && node.label() == Some(label))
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
                    let state = if live { "live" } else { "stopped" };
                    let image = super::super::snapshot::snapshot_with_events(
                        &mut app,
                        &format!("voice-responsive-{scene}-{state}-{scale}-{theme}"),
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
}

#[test]
#[ignore = "writes Voice row focus after height-only resizing"]
fn snapshot_voice_row_focus_after_resizing() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        for zoom in [1.0, 1.5] {
            for width in [700.0, 900.0] {
                for (role, label, scene) in [
                    (Role::Slider, "Remove noise", "noise"),
                    (Role::CheckBox, "Hear yourself", "switch"),
                    (Role::Link, "DeepFilterNet", "model"),
                ] {
                    let mut app = routing_app(false);
                    app.settings.input_gain_db = 3.37;
                    app.settings.highpass_hz = 137.25;
                    app.settings.strength = 0.74321;
                    app.settings.voice_threshold = 0.61347;
                    app.settings.gate_threshold_db = -43.27;
                    app.settings.output_gain_db = -2.33;
                    app.settings.monitor_volume = 0.43561;
                    let original = serde_json::to_value(&app.settings).unwrap();
                    let initial = egui::vec2(width, 880.0) / zoom;
                    let size = egui::vec2(width, 420.0) / zoom;
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| options.zoom_factor = zoom);
                    ctx.enable_accesskit();
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, initial, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, initial, Vec::new());
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.role() == role && node.label() == Some(label))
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
                    inputs.extend((0..8).map(|_| input(size, Vec::new())));
                    let image = super::super::snapshot::snapshot_with_inputs(
                        &mut app,
                        &format!(
                            "voice-row-resize-{scene}-{}-{}-{theme}",
                            width as u32,
                            (zoom * 100.0) as u32
                        ),
                        size,
                        zoom,
                        dark,
                        inputs,
                    );
                    println!("SNAPSHOT {}", image.display());
                    assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                    assert!(app.dirty_since.is_none() && app.engine.is_none());
                }
            }
        }
    }
}

#[test]
#[ignore]
fn snapshot_voice_keyboard_focus() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    for (role, label, name, size, action) in [
        (
            Role::Slider,
            "Your mic",
            "voice-keyboard",
            egui::vec2(760.0, 880.0),
            Action::Focus,
        ),
        (
            Role::Slider,
            "Hear yourself",
            "voice-keyboard-small",
            egui::vec2(700.0, 420.0),
            Action::Focus,
        ),
        (
            Role::CheckBox,
            "Remove rumble",
            "voice-switch",
            egui::vec2(760.0, 880.0),
            Action::Focus,
        ),
        (
            Role::CheckBox,
            "Hear yourself",
            "voice-switch-small",
            egui::vec2(700.0, 420.0),
            Action::Focus,
        ),
        (
            Role::Link,
            "DeepFilterNet",
            "voice-model-small",
            egui::vec2(700.0, 420.0),
            Action::Focus,
        ),
        (
            Role::CheckBox,
            "Remove noise",
            "voice-noise-off",
            egui::vec2(760.0, 880.0),
            Action::Click,
        ),
    ] {
        for (dark, theme) in [(true, "dark"), (false, "light")] {
            let mut app = App::stopped(config::Settings::default());
            app.settings.setup.dismissed = true;
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            let target_node = *output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| node.role() == role && node.label() == Some(label))
                .map(|(id, _)| id)
                .unwrap();
            let mut events = vec![vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })]];
            events.extend(vec![Vec::new(); 6]);
            let path = super::super::snapshot::snapshot_with_events(
                &mut app,
                &format!("{name}-{theme}"),
                size,
                1.5,
                dark,
                events,
            );
            if action == Action::Click {
                assert_eq!(app.settings.strength, 0.0);
            }
            println!("SNAPSHOT {}", path.display());
        }
    }
}

#[test]
fn a_preset_name_accepts_a_batched_backward_tab_edit_and_enter() {
    use eframe::App as _;
    use egui::accesskit::{Action, ActionRequest, TreeId};
    for dark in [true, false] {
        for passes in [1, 2] {
            let mut app = App::stopped(config::Settings::default());
            app.settings.setup.dismissed = true;
            app.preset_name = "Old name".into();
            let processing = app.settings.processing();
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            ctx.enable_accesskit();
            let mut frame = eframe::Frame::_new_kittest();
            let mut draw = |app: &mut App, events| {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(760.0, 880.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| app.ui(ui, &mut frame),
                )
            };
            for _ in 0..3 {
                draw(&mut app, Vec::new());
            }
            let output = draw(&mut app, Vec::new());
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "+" => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            for pressed in [true, false] {
                draw(
                    &mut app,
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
                draw(&mut app, Vec::new());
            }
            let output = draw(&mut app, Vec::new());
            let save = *output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Save"))
                .map(|(id, _)| id)
                .unwrap();
            draw(
                &mut app,
                vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
                    target_tree: TreeId::ROOT,
                    target_node: save,
                    data: None,
                })],
            );
            for _ in 0..2 {
                draw(&mut app, Vec::new());
            }
            let key = |key, modifiers| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            draw(
                &mut app,
                vec![
                    key(egui::Key::Tab, egui::Modifiers::SHIFT),
                    key(egui::Key::A, egui::Modifiers::COMMAND),
                    egui::Event::Text("Studio".into()),
                    key(egui::Key::ArrowLeft, egui::Modifiers::NONE),
                    egui::Event::Text("X".into()),
                    key(egui::Key::Enter, egui::Modifiers::NONE),
                ],
            );
            for _ in 0..4 {
                draw(&mut app, Vec::new());
            }
            let preset = app.settings.presets.iter().find(|preset| preset.name == "StudiXo").unwrap_or_else(|| panic!(
                "the edited name is saved; names={:?}, text={:?}, popup={}, focus={:?}, passes={passes}",
                app.settings.presets.iter().map(|preset| &preset.name).collect::<Vec<_>>(), app.preset_name,
                egui::Popup::is_any_open(&ctx), ctx.memory(|memory| memory.focused())));
            assert_eq!(preset.processing, processing);
            assert_eq!(app.settings.processing(), processing);
            assert!(app.preset_name.is_empty() && app.dirty_since.is_some());
            assert!(!egui::Popup::is_any_open(&ctx));
        }
    }
}

#[test]
fn saved_preset_chips_fit_and_keep_focus_when_the_page_reflows() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let name = "Studio — evening meetings and remote interviews with the microphone on the desk "
        .repeat(4);
    for dark in [true, false] {
        for passes in [1, 2] {
            let mut app = routing_app(false);
            app.settings.presets = (0..8)
                .map(|index| config::Preset {
                    name: if index == 7 {
                        name.clone()
                    } else {
                        format!("Studio {index}")
                    },
                    processing: config::Processing {
                        input_gain_db: index as f32 + 0.12345,
                        ..Default::default()
                    },
                })
                .collect();
            let original = serde_json::to_value(&app.settings).unwrap();
            let ctx = egui::Context::default();
            ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            ctx.enable_accesskit();
            let size = egui::vec2(700.0, 420.0);
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            let target = *output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::Button
                        && node.label().is_some_and(|label| label.contains(&name))
                })
                .map(|(id, _)| id)
                .unwrap();
            draw_voice(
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
            for modifiers in [egui::Modifiers::SHIFT, egui::Modifiers::NONE] {
                draw_voice(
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
                for _ in 0..4 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
            }
            assert_eq!(
                draw_voice(&mut app, &ctx, size, Vec::new())
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .focus,
                target,
                "Shift+Tab and Tab return to the same saved preset"
            );
            for zoom in [1.0, 1.5, 1.25, 1.0] {
                ctx.options_mut(|options| options.zoom_factor = zoom);
                let size = egui::vec2(700.0, 420.0) / zoom;
                for _ in 0..8 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                assert_eq!(
                    tree.focus, target,
                    "resizing keeps focus on the saved preset"
                );
                let node = &tree.nodes.iter().find(|(id, _)| *id == target).unwrap().1;
                assert!(
                    node.label().unwrap().contains(&name),
                    "the full preset name stays accessible"
                );
                let bounds = node.bounds().unwrap();
                assert!(
                    bounds.x0 >= 8.0
                        && bounds.x1 <= f64::from(size.x)
                        && bounds.y0 >= 44.0
                        && bounds.y1 <= f64::from(size.y),
                    "focused preset fits at {zoom}x, passes={passes}: {bounds:?}"
                );
                assert!(
                    bounds.y1 - bounds.y0 <= 30.0,
                    "long saved names stay on one chip row"
                );
                assert!(output.shapes.iter().any(
                    |shape| matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.text() == name && text.galley.elided
                        && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                ));
                assert_eq!(
                    serde_json::to_value(&app.settings).unwrap(),
                    original,
                    "navigation leaves every setting unchanged"
                );
                assert!(app.engine.is_none() && app.dirty_since.is_none());
            }
            // Move away and back by the same amount. Scrolling to the
            // absolute top now places the last saved preset below the fold.
            for (delta, visible) in [(-280.0, false), (280.0, true)] {
                draw_voice(
                    &mut app,
                    &ctx,
                    size,
                    vec![
                        egui::Event::PointerMoved(egui::pos2(198.0, 300.0)),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, delta),
                            modifiers: egui::Modifiers::NONE,
                            phase: egui::TouchPhase::Move,
                        },
                    ],
                );
                for _ in 0..8 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let tree = output.platform_output.accesskit_update.unwrap();
                assert_eq!(tree.focus, target);
                let bounds = tree
                    .nodes
                    .iter()
                    .find(|(id, _)| *id == target)
                    .unwrap()
                    .1
                    .bounds()
                    .unwrap();
                assert_eq!(
                    bounds.y0 >= 44.0 && bounds.y1 <= f64::from(size.y),
                    visible,
                    "manual scrolling can leave and return to a focused preset without snapping back: {bounds:?}"
                );
                assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
            }
            app.settings.presets.remove(0);
            for _ in 0..5 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            assert_eq!(
                output.platform_output.accesskit_update.unwrap().focus,
                target,
                "removing an earlier preset keeps the focused name"
            );
            draw_voice(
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
            assert_eq!(
                app.settings.processing(),
                app.settings.presets.last().unwrap().processing,
                "Enter applies the preset that stayed focused"
            );
        }
    }
}

#[test]
fn keyboard_preset_deletion_targets_the_saved_preset_and_restores_focus() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let key = |key, modifiers| {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            })
            .collect()
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            let mut app = routing_app(false);
            app.settings.presets = vec![
                config::Preset {
                    name: "Shared studio".into(),
                    processing: config::Processing {
                        input_gain_db: 1.2345,
                        ..Default::default()
                    },
                },
                config::Preset {
                    name: "Shared studio".into(),
                    processing: config::Processing {
                        input_gain_db: 2.3456,
                        ..Default::default()
                    },
                },
                config::Preset {
                    name: "Balanced".into(),
                    processing: config::Processing {
                        strength: 0.71347,
                        ..Default::default()
                    },
                },
            ];
            let original = app.settings.clone();
            let ctx = egui::Context::default();
            ctx.options_mut(|options| {
                options.max_passes = passes.try_into().unwrap();
                options.zoom_factor = 1.5;
            });
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            ctx.enable_accesskit();
            let size = egui::vec2(700.0, 420.0) / 1.5;
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            let tree = output.platform_output.accesskit_update.unwrap();
            let mut duplicates: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.role() == Role::Button
                        && node.label() == Some("Apply saved preset: Shared studio")
                })
                .collect();
            duplicates.sort_by(|left, right| {
                let left = left.1.bounds().unwrap();
                let right = right.1.bounds().unwrap();
                left.y0
                    .total_cmp(&right.y0)
                    .then(left.x0.total_cmp(&right.x0))
            });
            assert_eq!(
                duplicates.len(),
                2,
                "duplicate names have distinct controls"
            );
            let target = duplicates[1].0;
            let save = *tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Save preset"))
                .map(|(id, _)| id)
                .unwrap();
            let builtin = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Apply preset: Balanced"))
                .unwrap()
                .0;
            let saved = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Apply saved preset: Balanced"))
                .unwrap()
                .0;
            assert_ne!(builtin, saved, "saved names can also match a built-in name");
            draw_voice(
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
            for _ in 0..8 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            for cancel in [true, false] {
                draw_voice(
                    &mut app,
                    &ctx,
                    size,
                    key(egui::Key::F10, egui::Modifiers::SHIFT),
                );
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let tree = output.platform_output.accesskit_update.unwrap();
                let (remove, node) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some("Delete preset"))
                    .expect("Shift+F10 opens the saved preset menu without a pointer");
                assert_eq!(
                    tree.focus, *remove,
                    "the keyboard menu focuses Delete preset"
                );
                let bounds = node.bounds().unwrap();
                assert!(
                    bounds.x0 >= 0.0
                        && bounds.y0 >= 0.0
                        && bounds.x1 <= f64::from(size.x)
                        && bounds.y1 <= f64::from(size.y)
                );
                draw_voice(
                    &mut app,
                    &ctx,
                    size,
                    key(
                        if cancel {
                            egui::Key::Escape
                        } else {
                            egui::Key::Enter
                        },
                        egui::Modifiers::NONE,
                    ),
                );
                for _ in 0..5 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                assert!(!egui::Popup::is_any_open(&ctx));
                assert_eq!(
                    output.platform_output.accesskit_update.unwrap().focus,
                    if cancel { target } else { save }
                );
                let mut expected = original.clone();
                if !cancel {
                    expected.presets.remove(1);
                }
                assert_eq!(
                    serde_json::to_value(&app.settings).unwrap(),
                    serde_json::to_value(expected).unwrap(),
                    "deleting the second duplicate preserves the first preset and every active setting"
                );
                assert_eq!(app.dirty_since.is_some(), !cancel);
                assert!(app.engine.is_none());
            }
        }
    }
}

#[test]
fn the_named_save_preset_control_supports_keyboard_save_overwrite_and_escape() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let key = |key| {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            })
            .collect()
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            let mut app = routing_app(false);
            app.settings.strength = 0.71347;
            app.settings.highpass_hz = 132.456;
            let ctx = egui::Context::default();
            ctx.options_mut(|options| {
                options.max_passes = passes.try_into().unwrap();
                options.zoom_factor = 1.5;
            });
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            ctx.enable_accesskit();
            let size = egui::vec2(700.0, 420.0) / 1.5;
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            let save = *output
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::Button && node.label() == Some("Save preset")
                })
                .map(|(id, _)| id)
                .expect("the plus button announces its action");
            draw_voice(
                &mut app,
                &ctx,
                size,
                vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
                    target_tree: TreeId::ROOT,
                    target_node: save,
                    data: None,
                })],
            );
            for (name, activation) in [
                ("  Café studio  ", egui::Key::Enter),
                ("café STUDIO", egui::Key::Space),
            ] {
                let processing = app.settings.processing();
                let count = app.settings.presets.len();
                draw_voice(&mut app, &ctx, size, key(activation));
                for _ in 0..4 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let tree = output.platform_output.accesskit_update.unwrap();
                let (field, node) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::TextInput)
                    .unwrap();
                assert_eq!(tree.focus, *field, "opening focuses the preset name");
                assert_eq!(node.value(), Some(""));
                draw_voice(&mut app, &ctx, size, key(egui::Key::Enter));
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                assert!(egui::Popup::is_any_open(&ctx));
                assert_eq!(
                    app.settings.presets.len(),
                    count,
                    "an empty name does not create or replace a preset"
                );
                assert_eq!(
                    output.platform_output.accesskit_update.unwrap().focus,
                    *field,
                    "Enter on an empty name keeps editing"
                );
                draw_voice(&mut app, &ctx, size, vec![egui::Event::Text(name.into())]);
                draw_voice(&mut app, &ctx, size, key(egui::Key::Enter));
                for _ in 0..5 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                assert!(!egui::Popup::is_any_open(&ctx));
                assert_eq!(
                    output.platform_output.accesskit_update.unwrap().focus,
                    save,
                    "saving returns to the stable plus control"
                );
                assert_eq!(
                    app.settings.presets.len(),
                    1,
                    "an ASCII case match replaces the saved preset"
                );
                assert_eq!(app.settings.presets[0].name, name.trim());
                assert_eq!(app.settings.presets[0].processing, processing);
                assert_eq!(
                    app.settings.processing(),
                    processing,
                    "saving does not apply or round a preset"
                );
                assert!(app.preset_name.is_empty());
                app.settings.input_gain_db = 0.98765;
            }
            let original = serde_json::to_value(&app.settings).unwrap();
            draw_voice(&mut app, &ctx, size, key(egui::Key::Enter));
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            draw_voice(
                &mut app,
                &ctx,
                size,
                vec![egui::Event::Text("Unfinished draft".into())],
            );
            draw_voice(&mut app, &ctx, size, key(egui::Key::Escape));
            for _ in 0..3 {
                draw_voice(&mut app, &ctx, size, Vec::new());
            }
            let output = draw_voice(&mut app, &ctx, size, Vec::new());
            assert!(!egui::Popup::is_any_open(&ctx));
            assert_eq!(output.platform_output.accesskit_update.unwrap().focus, save);
            assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
            assert_eq!(
                app.preset_name, "Unfinished draft",
                "Escape keeps the draft for the next opening"
            );
        }
    }
}

#[test]
fn opening_save_preset_with_a_held_key_preserves_the_unfinished_draft() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let key = |key, pressed, repeat| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers: egui::Modifiers::NONE,
    };
    let press = |activation| {
        [true, false]
            .into_iter()
            .map(|pressed| key(activation, pressed, false))
            .collect()
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            for zoom in [1.0, 1.25, 1.5] {
                for activation in [egui::Key::Enter, egui::Key::Space] {
                    for initial in [
                        "",
                        "  Café studio — evening meetings and remote interviews  ",
                        "café STUDIO",
                    ] {
                        let mut app = routing_app(false);
                        app.settings.presets = vec![
                            config::Preset {
                                name: "Café studio".into(),
                                processing: config::Processing {
                                    strength: 0.41357,
                                    ..Default::default()
                                },
                            },
                            config::Preset {
                                name: "Untouched room".into(),
                                processing: config::Processing {
                                    input_gain_db: 2.3456,
                                    ..Default::default()
                                },
                            },
                        ];
                        app.settings.strength = 0.71347;
                        app.settings.highpass_hz = 132.456;
                        app.settings.input_gain_db = 0.98765;
                        app.settings.output_gain_db = -2.3456;
                        let mut expected = app.settings.clone();
                        let original = serde_json::to_value(&expected).unwrap();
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
                        let size = egui::vec2(700.0, 420.0) / zoom;
                        for _ in 0..3 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        let save = *output
                            .platform_output
                            .accesskit_update
                            .unwrap()
                            .nodes
                            .iter()
                            .find(|(_, node)| node.label() == Some("Save preset"))
                            .map(|(id, _)| id)
                            .unwrap();
                        draw_voice(
                            &mut app,
                            &ctx,
                            size,
                            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                                action: Action::Focus,
                                target_tree: TreeId::ROOT,
                                target_node: save,
                                data: None,
                            })],
                        );
                        draw_voice(&mut app, &ctx, size, press(egui::Key::Enter));
                        for _ in 0..4 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        if !initial.is_empty() {
                            draw_voice(
                                &mut app,
                                &ctx,
                                size,
                                vec![egui::Event::Text(initial.into())],
                            );
                        }
                        draw_voice(&mut app, &ctx, size, press(egui::Key::Escape));
                        for _ in 0..4 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        assert!(!egui::Popup::is_any_open(&ctx));
                        assert_eq!(
                            app.preset_name, initial,
                            "Escape preserves the user's draft"
                        );
                        let mut events = vec![key(activation, true, false)];
                        if activation == egui::Key::Space {
                            events.push(egui::Event::Text(" ".into()));
                        }
                        draw_voice(&mut app, &ctx, size, events);
                        for _ in 0..4 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let mut draft = initial.to_owned();
                        let mut field = None;
                        for repeat in 0..4 {
                            if repeat > 0 {
                                let mut events = vec![key(activation, true, true)];
                                if activation == egui::Key::Space {
                                    events.push(egui::Event::Text(" ".into()));
                                }
                                draw_voice(&mut app, &ctx, size, events);
                            }
                            let output = draw_voice(&mut app, &ctx, size, Vec::new());
                            assert!(
                                egui::Popup::is_any_open(&ctx),
                                "holding {activation:?} opens Save once and cannot submit the draft: initial={initial:?}, zoom={zoom}, passes={passes}, repeat={repeat}"
                            );
                            let tree = output.platform_output.accesskit_update.unwrap();
                            let (id, node) = tree
                                .nodes
                                .iter()
                                .find(|(_, node)| node.role() == Role::TextInput)
                                .unwrap();
                            if let Some(field) = field {
                                assert_eq!(*id, field, "repeats keep the same name field");
                            } else {
                                field = Some(*id);
                            }
                            assert_eq!(tree.focus, *id, "the unfinished name keeps focus");
                            assert_eq!(
                                node.value(),
                                Some(draft.as_str()),
                                "the opening Space never becomes part of the name"
                            );
                            let bounds = node.bounds().unwrap();
                            assert!(
                                bounds.x0 >= 0.0
                                    && bounds.x1 <= f64::from(size.x)
                                    && bounds.y0 >= 0.0
                                    && bounds.y1 <= f64::from(size.y),
                                "the focused name fits the viewport: {bounds:?}"
                            );
                            assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                            assert_eq!(app.preset_name, draft);
                            assert!(app.dirty_since.is_none() && app.engine.is_none());
                            if repeat == 0 && draft.is_empty() {
                                draft = "Evening café".into();
                                draw_voice(
                                    &mut app,
                                    &ctx,
                                    size,
                                    vec![egui::Event::Text(draft.clone())],
                                );
                                assert_eq!(
                                    app.preset_name, draft,
                                    "other typing works while the opening key is held"
                                );
                            }
                        }
                        let mut events =
                            vec![key(activation, false, false), key(activation, true, false)];
                        if activation == egui::Key::Space {
                            events.push(egui::Event::Text(" ".into()));
                        }
                        draw_voice(&mut app, &ctx, size, events);
                        if activation == egui::Key::Space {
                            draft.push(' ');
                            assert!(egui::Popup::is_any_open(&ctx));
                            assert_eq!(
                                app.preset_name, draft,
                                "a fresh Space edits the name normally"
                            );
                            assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                            draw_voice(
                                &mut app,
                                &ctx,
                                size,
                                vec![
                                    key(egui::Key::Space, false, false),
                                    key(egui::Key::Enter, true, false),
                                ],
                            );
                        }
                        let preset = config::Preset {
                            name: draft.trim().into(),
                            processing: expected.processing(),
                        };
                        match expected
                            .presets
                            .iter_mut()
                            .find(|preset| preset.name.eq_ignore_ascii_case(draft.trim()))
                        {
                            Some(existing) => *existing = preset,
                            None => expected.presets.push(preset),
                        }
                        for _ in 0..5 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        assert!(
                            !egui::Popup::is_any_open(&ctx),
                            "a fresh Enter saves the finished name"
                        );
                        assert_eq!(output.platform_output.accesskit_update.unwrap().focus, save);
                        assert_eq!(
                            serde_json::to_value(&app.settings).unwrap(),
                            serde_json::to_value(expected).unwrap()
                        );
                        assert!(
                            app.preset_name.is_empty()
                                && app.dirty_since.is_some()
                                && app.engine.is_none()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn saving_a_preset_by_pointer_preserves_the_manual_scroll_position() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    for width in [420.0, 240.0] {
        for dark in [true, false] {
            for passes in [1, 2] {
                for y in [40.0, 170.0] {
                    let mut app = routing_app(false);
                    app.settings.presets = (0..8)
                        .map(|index| config::Preset {
                            name: format!("Studio {index}"),
                            processing: Default::default(),
                        })
                        .collect();
                    app.settings.strength = 0.71347;
                    app.settings.highpass_hz = 132.456;
                    let name = "New studio — evening meetings and remote interviews "
                        .repeat(4)
                        .trim()
                        .to_owned();
                    app.preset_name = name.clone();
                    let mut expected = app.settings.clone();
                    expected.presets.push(config::Preset {
                        name: name.clone(),
                        processing: app.settings.processing(),
                    });
                    let ctx = egui::Context::default();
                    ctx.options_mut(|options| options.max_passes = passes.try_into().unwrap());
                    ctx.set_visuals(if dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                    ctx.enable_accesskit();
                    let draw = |app: &mut App, events, scroll_offset: Option<f32>| {
                        let mut offset = 0.0;
                        let output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(width, 220.0),
                                )),
                                time: Some(ctx.cumulative_frame_nr() as f64 * 0.2),
                                events,
                                ..Default::default()
                            },
                            |ui| {
                                let mut scroll =
                                    egui::ScrollArea::vertical().id_salt("preset-pointer");
                                if let Some(offset) = scroll_offset {
                                    scroll = scroll.vertical_scroll_offset(offset);
                                }
                                let result = scroll.show(ui, |ui| {
                                    ui.add_space(450.0);
                                    app.draw_presets(ui);
                                    ui.add_space(600.0);
                                });
                                offset = result.state.offset.y;
                            },
                        );
                        (output, offset)
                    };
                    for _ in 0..3 {
                        draw(&mut app, Vec::new(), Some(0.0));
                    }
                    let (output, _) = draw(&mut app, Vec::new(), Some(0.0));
                    let tree = output.platform_output.accesskit_update.unwrap();
                    let (target, node) = tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some("Save preset"))
                        .unwrap();
                    let target = *target;
                    let rect = node.bounds().unwrap();
                    let offset = ((rect.y0 + rect.y1) / 2.0) as f32 - y;
                    draw(
                        &mut app,
                        vec![egui::Event::AccessKitActionRequest(ActionRequest {
                            action: Action::Focus,
                            target_tree: TreeId::ROOT,
                            target_node: target,
                            data: None,
                        })],
                        None,
                    );
                    for _ in 0..8 {
                        draw(&mut app, Vec::new(), None);
                    }
                    for _ in 0..3 {
                        draw(&mut app, Vec::new(), Some(offset));
                    }
                    for _ in 0..8 {
                        draw(&mut app, Vec::new(), None);
                    }
                    let (output, before) = draw(&mut app, Vec::new(), None);
                    assert_eq!(
                        output
                            .platform_output
                            .accesskit_update
                            .as_ref()
                            .unwrap()
                            .focus,
                        target
                    );
                    let rect = output
                        .platform_output
                        .accesskit_update
                        .as_ref()
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(id, _)| *id == target)
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    let click = |app: &mut App, rect: egui::accesskit::Rect| {
                        let pos = egui::pos2(
                            ((rect.x0 + rect.x1) / 2.0) as f32,
                            ((rect.y0 + rect.y1) / 2.0) as f32,
                        );
                        assert!(
                            rect.x0 >= 0.0
                                && rect.y0 >= 0.0
                                && rect.x1 <= f64::from(width)
                                && rect.y1 <= 220.0,
                            "the clicked control is visible: {rect:?}"
                        );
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
                                None,
                            );
                        }
                    };
                    click(&mut app, rect);
                    for _ in 0..4 {
                        draw(&mut app, Vec::new(), None);
                    }
                    let (output, opened) = draw(&mut app, Vec::new(), None);
                    assert!(
                        (opened - before).abs() < 0.1,
                        "opening the menu preserves the manual scroll position"
                    );
                    let rect = output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some("Save"))
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    click(&mut app, rect);
                    for _ in 0..8 {
                        draw(&mut app, Vec::new(), None);
                    }
                    let (output, after) = draw(&mut app, Vec::new(), None);
                    assert!(
                        (after - before).abs() < 0.1,
                        "saving by pointer does not recenter the changed toolbar: width={width}, y={y}, passes={passes}: {before} -> {after}"
                    );
                    assert!(!egui::Popup::is_any_open(&ctx));
                    assert_eq!(
                        output.platform_output.accesskit_update.unwrap().focus,
                        target
                    );
                    assert_eq!(
                        serde_json::to_value(&app.settings).unwrap(),
                        serde_json::to_value(&expected).unwrap()
                    );
                    assert!(
                        app.preset_name.is_empty()
                            && app.dirty_since.is_some()
                            && app.engine.is_none()
                    );
                    // Removing the newly saved row must preserve the same scroll position.
                    let (output, _) = draw(&mut app, Vec::new(), None);
                    let rect = output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| {
                            node.label() == Some(format!("Apply saved preset: {name}").as_str())
                        })
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    assert!(
                        rect.y0 >= 0.0 && rect.y1 <= 220.0,
                        "the preset to remove is visible: {rect:?}"
                    );
                    let pos = egui::pos2(
                        ((rect.x0 + rect.x1) / 2.0) as f32,
                        ((rect.y0 + rect.y1) / 2.0) as f32,
                    );
                    for pressed in [true, false] {
                        draw(
                            &mut app,
                            vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Secondary,
                                    pressed,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ],
                            None,
                        );
                    }
                    for _ in 0..3 {
                        draw(&mut app, Vec::new(), None);
                    }
                    let (output, _) = draw(&mut app, Vec::new(), None);
                    let rect = output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some("Delete preset"))
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    click(&mut app, rect);
                    for _ in 0..8 {
                        draw(&mut app, Vec::new(), None);
                    }
                    let (output, after) = draw(&mut app, Vec::new(), None);
                    assert!(
                        (after - before).abs() < 0.1,
                        "pointer deletion does not recenter the smaller toolbar"
                    );
                    assert_eq!(
                        output.platform_output.accesskit_update.unwrap().focus,
                        target
                    );
                    assert!(!egui::Popup::is_any_open(&ctx));
                    assert_eq!(app.settings.presets.len(), 8);
                    assert!(
                        !app.settings
                            .presets
                            .iter()
                            .any(|preset| preset.name == name)
                    );
                    expected.presets.pop();
                    assert_eq!(
                        serde_json::to_value(&app.settings).unwrap(),
                        serde_json::to_value(expected).unwrap()
                    );
                }
            }
        }
    }
}

#[test]
fn preset_focus_stays_visible_when_only_the_window_height_changes() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    for dark in [true, false] {
        for passes in [1, 2] {
            for zoom in [1.0, 1.5] {
                for save_button in [true, false] {
                    let mut app = routing_app(false);
                    app.settings.presets = (0..20)
                        .map(|index| config::Preset {
                            name: format!(
                                "Studio {index} — evening meetings and remote interviews "
                            )
                            .repeat(4),
                            processing: Default::default(),
                        })
                        .collect();
                    let label = if save_button {
                        "Save preset".to_owned()
                    } else {
                        format!(
                            "Apply saved preset: {}",
                            app.settings.presets.last().unwrap().name
                        )
                    };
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
                    let mut size = egui::vec2(700.0, 880.0) / zoom;
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let target = *output
                        .platform_output
                        .accesskit_update
                        .unwrap()
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some(label.as_str()))
                        .map(|(id, _)| id)
                        .unwrap();
                    draw_voice(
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
                    for _ in 0..8 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    for height in [420.0, 880.0, 420.0] {
                        size.y = height / zoom;
                        for _ in 0..8 {
                            draw_voice(&mut app, &ctx, size, Vec::new());
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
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
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                        );
                        assert!(rect.top() >= 44.0 && rect.bottom() <= size.y
                            && output.shapes.iter().any(|shape| shape.clip_rect.contains_rect(rect)
                                && matches!(&shape.shape, egui::Shape::Rect(shape) if shape.rect.intersects(rect))),
                            "focused preset fits after a height-only resize: height={height}, zoom={zoom}, passes={passes}, save={save_button}: {rect:?}");
                        assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                        assert!(app.dirty_since.is_none() && app.engine.is_none());
                    }
                }
            }
        }
    }
}

#[test]
fn keyboard_preset_edits_reveal_save_after_the_list_changes() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let key = |key, modifiers| {
        [true, false]
            .into_iter()
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            })
            .collect()
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            for zoom in [1.0, 1.5] {
                for deleting in [false, true] {
                    let mut app = routing_app(false);
                    app.settings.presets = (0..20)
                        .map(|index| config::Preset {
                            name: format!(
                                "Studio {index} — evening meetings and remote interviews "
                            )
                            .repeat(4),
                            processing: Default::default(),
                        })
                        .collect();
                    app.settings.strength = 0.71347;
                    app.settings.highpass_hz = 132.456;
                    app.preset_name =
                        "New studio — evening meetings and remote interviews ".repeat(4);
                    let mut expected = app.settings.clone();
                    let label = if deleting {
                        format!(
                            "Apply saved preset: {}",
                            app.settings.presets.last().unwrap().name
                        )
                    } else {
                        "Save preset".to_owned()
                    };
                    if deleting {
                        expected.presets.pop();
                    } else {
                        expected.presets.push(config::Preset {
                            name: app.preset_name.trim().into(),
                            processing: app.settings.processing(),
                        });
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
                    ctx.enable_accesskit();
                    let size = egui::vec2(700.0, 420.0) / zoom;
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let tree = output.platform_output.accesskit_update.unwrap();
                    let target = *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some(label.as_str()))
                        .map(|(id, _)| id)
                        .unwrap();
                    let save = *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some("Save preset"))
                        .map(|(id, _)| id)
                        .unwrap();
                    draw_voice(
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
                    for _ in 0..8 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    draw_voice(
                        &mut app,
                        &ctx,
                        size,
                        key(
                            if deleting {
                                egui::Key::F10
                            } else {
                                egui::Key::Enter
                            },
                            if deleting {
                                egui::Modifiers::SHIFT
                            } else {
                                egui::Modifiers::NONE
                            },
                        ),
                    );
                    for _ in 0..4 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    assert!(egui::Popup::is_any_open(&ctx));
                    draw_voice(
                        &mut app,
                        &ctx,
                        size,
                        key(egui::Key::Enter, egui::Modifiers::NONE),
                    );
                    for _ in 0..8 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                    assert_eq!(
                        tree.focus, save,
                        "keyboard edits return to the stable save control"
                    );
                    let bounds = tree
                        .nodes
                        .iter()
                        .find(|(id, _)| *id == save)
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    let rect = egui::Rect::from_min_max(
                        egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                        egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                    );
                    assert!(rect.top() >= 44.0 && rect.bottom() <= size.y
                        && output.shapes.iter().any(|shape| shape.clip_rect.contains_rect(rect)
                            && matches!(&shape.shape, egui::Shape::Rect(shape) if shape.rect.intersects(rect))),
                        "save remains visible after editing the tall toolbar: deleting={deleting}, zoom={zoom}, passes={passes}: {rect:?}");
                    assert!(!egui::Popup::is_any_open(&ctx));
                    assert_eq!(
                        serde_json::to_value(&app.settings).unwrap(),
                        serde_json::to_value(expected).unwrap()
                    );
                    assert!(app.dirty_since.is_some() && app.engine.is_none());
                }
            }
        }
    }
}

#[test]
fn preset_edits_wait_for_the_activation_key_to_be_released() {
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};
    let key = |key, pressed, repeat, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers,
    };
    let focus = |target_node| {
        egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node,
            data: None,
        })
    };
    for dark in [true, false] {
        for passes in [1, 2] {
            for zoom in [1.0, 1.25, 1.5] {
                for (scene, activation, field) in [
                    ("saved", egui::Key::Enter, true),
                    ("saved", egui::Key::Enter, false),
                    ("saved", egui::Key::Space, false),
                    ("overwritten", egui::Key::Enter, false),
                    ("overwritten", egui::Key::Space, false),
                    ("deleted", egui::Key::Enter, false),
                    ("deleted", egui::Key::Space, false),
                ] {
                    let mut app = routing_app(false);
                    app.settings.presets = (0..20)
                        .map(|index| config::Preset {
                            name: format!(
                                "Studio {index} — evening meetings and remote interviews "
                            )
                            .repeat(4)
                            .trim()
                            .into(),
                            processing: config::Processing {
                                input_gain_db: index as f32 + 0.12345,
                                ..Default::default()
                            },
                        })
                        .collect();
                    app.settings.strength = 0.71347;
                    app.settings.highpass_hz = 132.456;
                    app.settings.input_gain_db = 0.98765;
                    app.settings.output_gain_db = -2.3456;
                    let name = if scene == "overwritten" {
                        format!(
                            "  {}  ",
                            app.settings
                                .presets
                                .last()
                                .unwrap()
                                .name
                                .replace("Studio", "STUDIO")
                                .trim()
                        )
                    } else {
                        "  Café studio — evening meetings and remote interviews  ".into()
                    };
                    let mut expected = app.settings.clone();
                    let preset = config::Preset {
                        name: name.trim().into(),
                        processing: app.settings.processing(),
                    };
                    match scene {
                        "deleted" => {
                            expected.presets.pop();
                        }
                        "overwritten" => {
                            *expected.presets.last_mut().unwrap() = preset;
                        }
                        _ => expected.presets.push(preset),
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
                    let size = egui::vec2(700.0, 420.0) / zoom;
                    for _ in 0..3 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let tree = output.platform_output.accesskit_update.unwrap();
                    let save = *tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some("Save preset"))
                        .map(|(id, _)| id)
                        .unwrap();
                    let label = format!(
                        "Apply saved preset: {}",
                        app.settings.presets.last().unwrap().name
                    );
                    let target = if scene == "deleted" {
                        *tree
                            .nodes
                            .iter()
                            .find(|(_, node)| node.label() == Some(label.as_str()))
                            .map(|(id, _)| id)
                            .unwrap()
                    } else {
                        save
                    };
                    draw_voice(&mut app, &ctx, size, vec![focus(target)]);
                    for _ in 0..8 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let opening = if scene == "deleted" {
                        egui::Key::F10
                    } else {
                        egui::Key::Enter
                    };
                    let modifiers = if scene == "deleted" {
                        egui::Modifiers::SHIFT
                    } else {
                        egui::Modifiers::NONE
                    };
                    draw_voice(
                        &mut app,
                        &ctx,
                        size,
                        vec![
                            key(opening, true, false, modifiers),
                            key(opening, false, false, modifiers),
                        ],
                    );
                    for _ in 0..4 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    assert!(egui::Popup::is_any_open(&ctx));
                    if scene != "deleted" {
                        draw_voice(&mut app, &ctx, size, vec![egui::Event::Text(name)]);
                        if !field {
                            let output = draw_voice(&mut app, &ctx, size, Vec::new());
                            let target = *output
                                .platform_output
                                .accesskit_update
                                .unwrap()
                                .nodes
                                .iter()
                                .find(|(_, node)| {
                                    node.role() == Role::Button && node.label() == Some("Save")
                                })
                                .map(|(id, _)| id)
                                .unwrap();
                            draw_voice(&mut app, &ctx, size, vec![focus(target)]);
                        }
                    }
                    draw_voice(
                        &mut app,
                        &ctx,
                        size,
                        vec![key(activation, true, false, egui::Modifiers::NONE)],
                    );
                    for _ in 0..8 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    for repeat in 0..4 {
                        if repeat > 0 {
                            let mut events =
                                vec![key(activation, true, true, egui::Modifiers::NONE)];
                            if activation == egui::Key::Space {
                                events.push(egui::Event::Text(" ".into()));
                            }
                            draw_voice(&mut app, &ctx, size, events);
                        }
                        let output = draw_voice(&mut app, &ctx, size, Vec::new());
                        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                        assert!(
                            !egui::Popup::is_any_open(&ctx),
                            "holding {activation:?} after {scene} must not reopen Save: field={field}, zoom={zoom}, passes={passes}, repeat={repeat}"
                        );
                        assert_eq!(tree.focus, save, "the completed edit keeps focus on +");
                        let bounds = tree
                            .nodes
                            .iter()
                            .find(|(id, _)| *id == save)
                            .unwrap()
                            .1
                            .bounds()
                            .unwrap();
                        assert!(
                            bounds.y0 >= 44.0
                                && bounds.y1 <= f64::from(size.y)
                                && bounds.x0 >= 8.0
                                && bounds.x1 <= f64::from(size.x),
                            "the focused save control stays visible: {bounds:?}"
                        );
                        assert_eq!(
                            serde_json::to_value(&app.settings).unwrap(),
                            serde_json::to_value(&expected).unwrap(),
                            "only the selected saved preset changes; active processing keeps its precision: scene={scene}, activation={activation:?}, field={field}, zoom={zoom}, passes={passes}"
                        );
                        assert!(
                            app.preset_name.is_empty()
                                && app.dirty_since.is_some()
                                && app.engine.is_none()
                        );
                    }
                    draw_voice(
                        &mut app,
                        &ctx,
                        size,
                        vec![
                            key(activation, false, false, egui::Modifiers::NONE),
                            key(activation, true, false, egui::Modifiers::NONE),
                        ],
                    );
                    for _ in 0..4 {
                        draw_voice(&mut app, &ctx, size, Vec::new());
                    }
                    let output = draw_voice(&mut app, &ctx, size, Vec::new());
                    let tree = output.platform_output.accesskit_update.unwrap();
                    let (field, node) = tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.role() == Role::TextInput)
                        .unwrap();
                    assert!(
                        egui::Popup::is_any_open(&ctx),
                        "releasing and pressing again in one batch opens Save"
                    );
                    assert_eq!(tree.focus, *field);
                    assert_eq!(node.value(), Some(""));
                    assert_eq!(
                        serde_json::to_value(&app.settings).unwrap(),
                        serde_json::to_value(&expected).unwrap()
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "writes preset focus after edits and height-only resizing"]
fn snapshot_preset_focus_after_edits_and_resizing() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let key_event = |key, pressed, repeat, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers,
    };
    let key = |key, modifiers| {
        [true, false]
            .into_iter()
            .map(|pressed| key_event(key, pressed, false, modifiers))
            .collect()
    };
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        for zoom in [1.0, 1.25, 1.5] {
            for state in [
                "resize-save",
                "resize-chip",
                "saved",
                "overwritten",
                "deleted",
            ] {
                let mut app = routing_app(false);
                app.settings.presets = (0..20)
                    .map(|index| config::Preset {
                        name: format!("Studio {index} — evening meetings and remote interviews ")
                            .repeat(4),
                        processing: Default::default(),
                    })
                    .collect();
                app.settings.strength = 0.71347;
                app.settings.highpass_hz = 132.456;
                app.preset_name = "New studio — evening meetings and remote interviews ".repeat(4);
                if state == "overwritten" {
                    let preset = app.settings.presets.last_mut().unwrap();
                    preset.name = preset.name.trim().into();
                    app.preset_name = preset.name.replace("Studio", "STUDIO");
                }
                let mut expected = app.settings.clone();
                if state == "saved" {
                    expected.presets.push(config::Preset {
                        name: app.preset_name.trim().into(),
                        processing: app.settings.processing(),
                    });
                } else if state == "overwritten" {
                    *expected.presets.last_mut().unwrap() = config::Preset {
                        name: app.preset_name.trim().into(),
                        processing: app.settings.processing(),
                    };
                } else if state == "deleted" {
                    expected.presets.pop();
                }
                let label = if state == "deleted" || state == "resize-chip" {
                    format!(
                        "Apply saved preset: {}",
                        app.settings.presets.last().unwrap().name
                    )
                } else {
                    "Save preset".to_owned()
                };
                let resize = state.starts_with("resize");
                let size = egui::vec2(700.0, 420.0) / zoom;
                let initial = if resize {
                    egui::vec2(700.0, 880.0) / zoom
                } else {
                    size
                };
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, initial, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, initial, Vec::new());
                let target = *output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(label.as_str()))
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
                if !resize {
                    inputs.push(input(
                        size,
                        key(
                            if state == "deleted" {
                                egui::Key::F10
                            } else {
                                egui::Key::Enter
                            },
                            if state == "deleted" {
                                egui::Modifiers::SHIFT
                            } else {
                                egui::Modifiers::NONE
                            },
                        ),
                    ));
                    inputs.extend((0..4).map(|_| input(size, Vec::new())));
                    let activation = if zoom == 1.25 || state == "overwritten" {
                        egui::Key::Space
                    } else {
                        egui::Key::Enter
                    };
                    if activation == egui::Key::Space && state != "deleted" {
                        inputs.push(input(size, key(egui::Key::Tab, egui::Modifiers::NONE)));
                        inputs.extend((0..3).map(|_| input(size, Vec::new())));
                    }
                    inputs.push(input(
                        size,
                        vec![key_event(activation, true, false, egui::Modifiers::NONE)],
                    ));
                    inputs.extend((0..8).map(|_| input(size, Vec::new())));
                    for _ in 0..3 {
                        let mut events =
                            vec![key_event(activation, true, true, egui::Modifiers::NONE)];
                        if activation == egui::Key::Space {
                            events.push(egui::Event::Text(" ".into()));
                        }
                        inputs.push(input(size, events));
                    }
                    inputs.push(input(
                        size,
                        vec![key_event(activation, false, false, egui::Modifiers::NONE)],
                    ));
                }
                inputs.extend((0..8).map(|_| input(size, Vec::new())));
                let image = super::super::snapshot::snapshot_with_inputs(
                    &mut app,
                    &format!(
                        "voice-preset-reflow-{state}-{}-{theme}",
                        (zoom * 100.0) as u32
                    ),
                    size,
                    zoom,
                    dark,
                    inputs,
                );
                println!("SNAPSHOT {}", image.display());
                assert_eq!(
                    serde_json::to_value(&app.settings).unwrap(),
                    serde_json::to_value(expected).unwrap()
                );
                assert_eq!(app.dirty_since.is_some(), !resize);
                assert!(app.engine.is_none());
                if state == "saved" || state == "overwritten" {
                    assert!(app.preset_name.is_empty());
                }
            }
        }
    }
}

#[test]
#[ignore = "writes preset chip and keyboard menu screenshots"]
fn snapshot_voice_presets_and_keyboard_menus() {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let name = "Studio — evening meetings and remote interviews with the microphone on the desk "
        .repeat(4);
    let key = |key, pressed, repeat, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat,
        modifiers,
    };
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        for zoom in [1.0, 1.25, 1.5] {
            for state in ["chips", "save", "save-space", "save-empty", "delete"] {
                let mut app = routing_app(false);
                app.settings.presets = (0..8)
                    .map(|index| config::Preset {
                        name: if index == 7 {
                            name.clone()
                        } else {
                            format!("Studio {index}")
                        },
                        processing: config::Processing {
                            input_gain_db: index as f32 + 0.12345,
                            ..Default::default()
                        },
                    })
                    .collect();
                let draft = if state == "save-empty" {
                    ""
                } else {
                    "Café studio"
                };
                app.preset_name = draft.into();
                let original = serde_json::to_value(&app.settings).unwrap();
                let saving = state.starts_with("save");
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                let size = egui::vec2(700.0, 420.0) / zoom;
                for _ in 0..3 {
                    draw_voice(&mut app, &ctx, size, Vec::new());
                }
                let output = draw_voice(&mut app, &ctx, size, Vec::new());
                let target = *output
                    .platform_output
                    .accesskit_update
                    .unwrap()
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        if saving {
                            node.label() == Some("Save preset")
                        } else {
                            node.label().is_some_and(|label| label.contains(&name))
                        }
                    })
                    .map(|(id, _)| id)
                    .unwrap();
                let mut events = vec![vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Focus,
                    target_tree: TreeId::ROOT,
                    target_node: target,
                    data: None,
                })]];
                events.extend(std::iter::repeat_n(Vec::new(), 8));
                if saving {
                    let activation = if state == "save-space" || (state == "save-empty" && dark) {
                        egui::Key::Space
                    } else {
                        egui::Key::Enter
                    };
                    let mut opening = vec![key(activation, true, false, egui::Modifiers::NONE)];
                    if activation == egui::Key::Space {
                        opening.push(egui::Event::Text(" ".into()));
                    }
                    events.push(opening);
                    events.extend(std::iter::repeat_n(Vec::new(), 4));
                    for _ in 0..3 {
                        let mut repeat = vec![key(activation, true, true, egui::Modifiers::NONE)];
                        if activation == egui::Key::Space {
                            repeat.push(egui::Event::Text(" ".into()));
                        }
                        events.push(repeat);
                    }
                    events.push(vec![key(activation, false, false, egui::Modifiers::NONE)]);
                } else if state == "delete" {
                    events.push(
                        [true, false]
                            .into_iter()
                            .map(|pressed| {
                                key(egui::Key::F10, pressed, false, egui::Modifiers::SHIFT)
                            })
                            .collect(),
                    );
                }
                let path = super::super::snapshot::snapshot_with_events(
                    &mut app,
                    &format!("voice-presets-{state}-{}-{theme}", (zoom * 100.0) as u32),
                    size,
                    zoom,
                    dark,
                    events,
                );
                println!("SNAPSHOT {}", path.display());
                assert_eq!(serde_json::to_value(&app.settings).unwrap(), original);
                assert_eq!(
                    app.preset_name, draft,
                    "opening and holding the activation key preserves the draft"
                );
                assert!(app.dirty_since.is_none() && app.engine.is_none());
            }
        }
    }
}

#[test]
fn selecting_a_route_reports_a_change() {
    let ctx = egui::Context::default();
    let pool: Vec<String> = ["First mic", "Second mic"].map(String::from).into();
    let mut value = pool[0].clone();
    let mut frame = |events| {
        let mut response = None;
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
                response = Some(combo(ui, 0, &mut value, &pool));
            },
        );
        response.unwrap()
    };
    let response = frame(Vec::new());
    let popup_id = response.id.with("popup");
    egui::Popup::open_id(&ctx, popup_id);
    frame(Vec::new());
    // Let the popup finish its sizing pass before interacting with it.
    frame(Vec::new());
    let menu = egui::AreaState::load(&ctx, popup_id).unwrap().rect();
    let pos = egui::pos2(menu.left() + 20.0, menu.bottom() - 12.0);
    frame(vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    let response = frame(vec![egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(value, pool[1]);
    assert!(
        response.changed(),
        "routing must save and restart when a device is selected"
    );
}
