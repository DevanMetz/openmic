//! Native Wayland dictation requires a keyboard grant from the desktop portal.
use anyhow::{Context, Result, bail};
use ashpd::desktop::{
    PersistMode, Session,
    remote_desktop::{DeviceType, KeyState, RemoteDesktop},
};
use std::io::Write;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const KEY_INTERVAL: Duration = Duration::from_millis(12);

type PortalKeyboard = (
    RemoteDesktop<'static>,
    Session<'static, RemoteDesktop<'static>>,
);
// Keep the grant alive even on older portals without persistent restore tokens.
static PORTAL: futures_util::lock::Mutex<Option<PortalKeyboard>> =
    futures_util::lock::Mutex::new(None);
static CONTEXT: OnceLock<eframe::egui::Context> = OnceLock::new();

pub(crate) fn observe_context(ctx: &eframe::egui::Context) {
    CONTEXT.get_or_init(|| ctx.clone());
}

pub(crate) fn is_wayland() -> bool {
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
}

fn safe_to_type(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        bail!("Transcription cancelled");
    }
    let ctx = CONTEXT.get().context("OpenMic focus is unknown")?;
    if openmic_focused(ctx) {
        bail!("Focus another app to type dictation");
    }
    Ok(())
}

fn openmic_focused(ctx: &eframe::egui::Context) -> bool {
    ctx.input(|i| i.focused || i.raw.viewports.values().any(|v| v.focused == Some(true)))
}

fn keysyms(text: &str) -> Result<Vec<u32>> {
    text.chars()
        .map(|ch| {
            let ch = if matches!(ch, '\r' | '\n') { ' ' } else { ch };
            if ch.is_control() {
                bail!("can't type control character {ch:?}");
            }
            let sym = xkeysym::Keysym::from_char(ch);
            if sym == xkeysym::Keysym::NoSymbol {
                bail!("can't type {ch:?}");
            }
            Ok(sym.raw())
        })
        .collect()
}

pub(crate) fn type_text(text: &str, cancel: &AtomicBool) -> Result<()> {
    let symbols = keysyms(text)?;
    if symbols.is_empty() {
        return Ok(());
    }
    safe_to_type(cancel)?;
    pollster::block_on(async {
        let mut cached = PORTAL.lock().await;
        if cached.is_none() {
            // A declined, cancelled or unavailable session is copy-only.
            // Never try a second keyboard backend after a portal decision.
            *cached = Some(
                portal_session()
                    .await
                    .context("Keyboard access unavailable. Copy the transcript instead")?,
            );
        }
        let (portal, session) = cached.as_ref().expect("portal session was established");
        let result = async {
            // Approval can change focus. Recheck after setup and before every key.
            for sym in symbols {
                safe_to_type(cancel)?;
                let pressed = portal
                    .notify_keyboard_keysym(session, sym as i32, KeyState::Pressed)
                    .await;
                // Even a failed D-Bus reply can follow a delivered press.
                let released = portal
                    .notify_keyboard_keysym(session, sym as i32, KeyState::Released)
                    .await;
                if released.is_err() {
                    let _ = portal
                        .notify_keyboard_keysym(session, sym as i32, KeyState::Released)
                        .await;
                }
                pressed?;
                released?;
                std::thread::sleep(KEY_INTERVAL);
            }
            Ok(())
        }
        .await;
        if result.is_err() {
            let _ = session.close().await;
            *cached = None;
        }
        result
    })
}
async fn portal_session() -> Result<PortalKeyboard> {
    let portal = RemoteDesktop::new().await?;
    let session = portal.create_session().await?;
    let result = async {
        let path = crate::config::settings_path().with_file_name("dictation-remote-desktop-token");
        let token = std::fs::read_to_string(&path).ok();
        portal
            .select_devices(
                &session,
                DeviceType::Keyboard.into(),
                token.as_deref(),
                PersistMode::ExplicitlyRevoked,
            )
            .await?
            .response()?;
        let devices = portal.start(&session, None).await?.response()?;
        if !devices.devices().contains(DeviceType::Keyboard) {
            bail!("keyboard access was not granted");
        }
        if let Some(token) = devices.restore_token()
            && let Err(err) = save_token(&path, token)
        {
            crate::logfile::warn(format_args!(
                "could not save the Wayland keyboard grant: {err}"
            ));
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        let _ = session.close().await;
        return Err(err);
    }
    Ok((portal, session))
}

fn save_token(path: &std::path::Path, token: &str) -> Result<()> {
    // Atomic replacement also gives the token private permissions on Unix.
    let parent = path.parent().context("token directory")?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(token.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restore_token_replacement_stays_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir_in(".").unwrap();
        let path = dir.path().join("config/remote-desktop-token");
        save_token(&path, "first").unwrap();
        save_token(&path, "replacement").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "replacement");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
            0
        );
    }

    #[test]
    fn focus_guard_includes_secondary_windows() {
        use eframe::egui::{Context, RawInput, ViewportId, ViewportInfo};
        let ctx = Context::default();
        ctx.begin_pass(RawInput::default());
        assert!(openmic_focused(&ctx));
        let _ = ctx.end_pass();
        let mut input = RawInput {
            focused: false,
            ..Default::default()
        };
        input.viewports.get_mut(&ViewportId::ROOT).unwrap().focused = Some(false);
        ctx.begin_pass(input.clone());
        assert!(!openmic_focused(&ctx));
        let _ = ctx.end_pass();
        input.viewports.insert(
            ViewportId::from_hash_of("strip"),
            ViewportInfo {
                focused: Some(true),
                ..Default::default()
            },
        );
        ctx.begin_pass(input);
        assert!(openmic_focused(&ctx));
        let _ = ctx.end_pass();
    }

    #[test]
    fn cancelled_and_empty_text_need_no_desktop() {
        type_text("", &AtomicBool::new(false)).unwrap();
        assert!(
            type_text("hello", &AtomicBool::new(true))
                .unwrap_err()
                .to_string()
                .contains("cancelled")
        );
    }

    #[test]
    fn unicode_keysyms_round_trip() {
        let text = "Hello, café Ελληνικά 中文 🎵";
        let back: String = keysyms(text)
            .unwrap()
            .into_iter()
            .map(|s| xkeysym::Keysym::new(s).key_char().unwrap())
            .collect();
        assert_eq!(back, text);
        assert_eq!(keysyms("🎵").unwrap(), [0x0101f3b5]);
    }
    #[test]
    fn normalize_and_validate_before_typing() {
        assert_eq!(keysyms("a\r\nb").unwrap(), keysyms("a  b").unwrap());
        assert!(keysyms("\t").is_err());
        assert!(keysyms("\u{fdd0}").is_err());
        assert!(keysyms("").unwrap().is_empty());
    }
}
