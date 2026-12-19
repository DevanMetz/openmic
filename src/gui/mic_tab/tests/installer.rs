use super::{App, draw_voice, egui, routing_app};
use crate::voice_install::fixture::{LIB_NAME, Server};
use serde_json::json;
use std::{
    fs,
    time::{Duration, Instant},
};

const SIZE: egui::Vec2 = egui::vec2(1080., 1120.);

fn settle(app: &mut App, ctx: &egui::Context) -> egui::FullOutput {
    for _ in 0..4 {
        draw_voice(app, ctx, SIZE, vec![]);
    }
    draw_voice(app, ctx, SIZE, vec![])
}

fn click(app: &mut App, ctx: &egui::Context, label: &str) {
    let frame = settle(app, ctx);
    let tree = frame.platform_output.accesskit_update.unwrap();
    let rect = tree
        .nodes
        .iter()
        .find_map(|(_, n)| {
            if n.label() == Some(label)
                && !n.is_disabled()
                && n.supports_action(egui::accesskit::Action::Click)
            {
                n.bounds()
                    .map(|r| egui::pos2((r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.))
            } else {
                None
            }
        })
        .or_else(|| {
            frame.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
        })
        .unwrap_or_else(|| panic!("missing {label}"));
    for pressed in [true, false] {
        draw_voice(
            app,
            ctx,
            SIZE,
            vec![
                egui::Event::PointerMoved(rect),
                egui::Event::PointerButton {
                    pos: rect,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
}

fn finish(app: &mut App, ctx: &egui::Context) -> String {
    let until = Instant::now() + Duration::from_secs(15);
    while app.voice_install.is_some() {
        assert!(Instant::now() < until, "installer did not finish");
        app.poll_voice_install();
        draw_voice(app, ctx, SIZE, vec![]);
        std::thread::sleep(Duration::from_millis(5));
    }
    app.voice_install_status.as_ref().unwrap().0.clone()
}

fn capture(app: &mut App, ctx: &egui::Context, name: &str, ready: bool) -> serde_json::Value {
    let frame = settle(app, ctx);
    let tree = frame.platform_output.accesskit_update.unwrap();
    let controls = [
        "Download AI Voices",
        "Cancel download",
        "Use AI voice",
        "Preview voice",
    ];
    let mut states = serde_json::Map::new();
    for (_, node) in &tree.nodes {
        if let Some(label) = node.label()
            && controls.contains(&label)
        {
            states.insert(label.to_string(), json!(!node.is_disabled()));
        }
    }
    assert_eq!(states["Use AI voice"], ready);
    let action = if app.voice_install.is_some() {
        "Cancel download"
    } else {
        "Download AI Voices"
    };
    assert_eq!(states[action], true);
    assert_eq!(states.contains_key("Preview voice"), ready);
    crate::gui::snapshot::snapshot(app, name, SIZE, 1., true);
    json!({"state":name,"enabled":states,"selected":app.selected_voice().map(|m| &m.label)})
}

#[test]
#[ignore = "isolated UI and loopback installer, run with scripts/verify.py voice-install"]
fn voice_install_flow() {
    let root = crate::rvc::root();
    assert_eq!(
        Some(root.clone().into_os_string()),
        std::env::var_os("OPENMIC_TEST_VOICE_ROOT")
    );
    assert!(!root.exists() && root.is_absolute());
    let server = Server::start();
    let mut app = routing_app(false);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut trace = vec![capture(&mut app, &ctx, "01-empty", false)];
    click(&mut app, &ctx, "Download AI Voices");
    assert!(app.voice_install.is_some());
    if server.paused.recv_timeout(Duration::from_secs(10)).is_err() {
        app.poll_voice_install();
        panic!(
            "No loopback request reached the pause point: {:?}",
            app.voice_install_status
        );
    }
    trace.push(capture(&mut app, &ctx, "02-downloading", false));
    let progress = app.voice_install.as_ref().unwrap().progress.status();
    assert!(progress.0 > 0. && progress.0 < 1.);
    click(&mut app, &ctx, "Cancel download");
    assert!(
        app.voice_install
            .as_ref()
            .unwrap()
            .progress
            .cancel
            .load(std::sync::atomic::Ordering::Relaxed)
    );
    server.resume.send(()).unwrap();
    let cancelled = finish(&mut app, &ctx);
    assert!(cancelled.starts_with("Cancelled"), "{cancelled}");
    trace.push(capture(&mut app, &ctx, "03-cancelled", false));
    let dir = root.join("MeanVC2");
    let complete: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(complete, ["content_160ms.onnx"]);
    let first: Vec<_> = server.requests.try_iter().collect();
    assert_eq!(
        first,
        ["/wheel", "/int8/content_160ms.onnx", "/int8/speaker.onnx"]
    );

    click(&mut app, &ctx, "Download AI Voices");
    let status = finish(&mut app, &ctx);
    assert!(status.contains("ready"), "{status}");
    let retry: Vec<_> = server.requests.try_iter().collect();
    assert_eq!(
        retry,
        [
            "/int8/speaker.onnx",
            "/int8/dit_120ms.onnx",
            "/int8/vocoder.onnx"
        ]
    );
    assert_eq!(app.ai_models.len(), 16);
    click(&mut app, &ctx, "Heart · US English");
    click(&mut app, &ctx, "Bella · US English");
    assert!(app.selected_voice().unwrap().path.ends_with("af_bella.wav"));
    trace.push(capture(&mut app, &ctx, "04-ready", true));

    let lib = root.join("runtime").join(LIB_NAME);
    let model = dir.join("speaker.onnx");
    let graph = dir.join("vocoder.static.onnx");
    for file in [&lib, &model, &graph] {
        let len = fs::metadata(file).unwrap().len() as usize;
        fs::write(file, vec![0; len]).unwrap();
    }
    let reference = dir.join("af_bella.wav");
    let preview = dir.join("previews/af_bella.wav");
    let custom = fs::read(dir.join("af_heart.wav")).unwrap();
    for path in [&reference, &preview] {
        fs::write(path, &custom).unwrap();
    }
    click(&mut app, &ctx, "Download AI Voices");
    let status = finish(&mut app, &ctx);
    assert!(status.contains("ready"), "{status}");
    let repair: Vec<_> = server.requests.try_iter().collect();
    assert_eq!(repair, ["/wheel", "/int8/speaker.onnx"]);
    assert_eq!(fs::read(lib).unwrap(), b"test runtime");
    for path in [model, graph] {
        assert_eq!(fs::read(path).unwrap(), [0x3a, 0]);
    }
    for path in [reference, preview] {
        assert_eq!(fs::read(path).unwrap(), custom);
    }
    assert!(app.selected_voice().unwrap().path.ends_with("af_bella.wav"));
    assert!(!app.ai_enabled);
    trace.push(capture(&mut app, &ctx, "05-repaired", true));
    crate::evidence("accessibility.json", json!(trace));
    crate::evidence(
        "installation.json",
        json!({"source":"loopback fixture","progress":progress,
        "cancelled":cancelled,"completed_files":complete,"initial_requests":first,"retry_requests":retry,
        "repair_requests":repair,"repaired":["runtime","speaker.onnx","vocoder.static.onnx"],
        "custom_files_preserved":true,"voices":app.ai_models.len()}),
    );
}
