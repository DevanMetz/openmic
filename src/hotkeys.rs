//! System-wide shortcuts: turn a key press in the window into a shortcut
//! such as "Ctrl+Alt+1", register it with the OS, and deliver presses as
//! app commands even while the window is hidden.
//!
//! Windows and X11 use a global key grab. A Wayland session uses the desktop
//! global-shortcuts portal when that interface is installed, and the X11 grab
//! otherwise.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use crossbeam_channel::Sender;
use eframe::egui;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use parking_lot::Mutex;

use crate::gui::Command;
#[cfg(target_os = "linux")]
use crate::logfile;

/// The registered shortcuts and what each one does.
pub struct Hotkeys {
    backend: Backend,
    /// Read by the event handler, which runs in the window's message loop.
    actions: Arc<Mutex<Actions>>,
    registered: Vec<HotKey>,
    bindings: Vec<(String, Command)>,
}

enum Backend {
    Keys(GlobalHotKeyManager),
    #[cfg(target_os = "linux")]
    Portal(crate::portal_shortcuts::PortalShortcuts),
}

#[derive(Default)]
struct Actions {
    bindings: HashMap<u32, Command>,
    /// A release belongs to the action that handled its press, even if the
    /// shortcut was cleared or reassigned while the key was held.
    pressed: HashMap<u32, Command>,
}

impl Actions {
    fn event(&mut self, id: u32, state: HotKeyState) -> Option<Command> {
        match state {
            HotKeyState::Pressed => {
                let command = self.bindings.get(&id)?.clone();
                self.pressed.insert(id, command.clone());
                Some(command)
            }
            HotKeyState::Released => self.pressed.remove(&id).and_then(|c| c.released()),
        }
    }
}

impl Hotkeys {
    /// Presses are sent to `commands` and wake the app through `ctx`.
    pub fn new(ctx: &egui::Context, commands: Sender<Command>) -> Result<Self> {
        #[cfg(target_os = "linux")]
        if crate::portal_shortcuts::session_wants_portal() {
            match crate::portal_shortcuts::connect(ctx, commands.clone()) {
                Ok(Some(portal)) => {
                    return Ok(Self {
                        backend: Backend::Portal(portal),
                        actions: Arc::default(),
                        registered: Vec::new(),
                        bindings: Vec::new(),
                    });
                }
                Ok(None) => {}
                Err(err) => logfile::warn(format_args!(
                    "Wayland global shortcuts failed ({err:#}); shortcuts only reach X11 windows"
                )),
            }
        }
        let manager = GlobalHotKeyManager::new().context("start global hotkeys")?;
        let actions: Arc<Mutex<Actions>> = Arc::default();
        let lookup = Arc::clone(&actions);
        let ctx = ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            let command = lookup.lock().event(event.id(), event.state());
            if let Some(command) = command {
                let _ = commands.send(command);
                ctx.request_repaint();
            }
        }));
        Ok(Self {
            backend: Backend::Keys(manager),
            actions,
            registered: Vec::new(),
            bindings: Vec::new(),
        })
    }

    /// Fast zero-allocation check for whether `expected` matches the currently
    /// registered bindings in order, so the GUI tick avoids allocating a `Vec`
    /// of cloned `String`/`PathBuf` pairs on every frame.
    pub fn matches<'a>(
        &self,
        expected: impl IntoIterator<Item = (&'a str, Option<&'a std::path::Path>, u8)>,
    ) -> bool {
        let mut iter = expected.into_iter();
        for (key, cmd) in &self.bindings {
            let Some((exp_key, exp_path, exp_tag)) = iter.next() else {
                return false;
            };
            if key != exp_key {
                return false;
            }
            let same_cmd = match (cmd, exp_tag, exp_path) {
                (Command::ToggleMute, 0, None)
                | (Command::ToggleBypass, 1, None)
                | (Command::StopClips, 2, None)
                | (Command::Dictate, 3, None)
                | (Command::PushToTalk(true), 5, None)
                | (Command::PushToMute(true), 6, None) => true,
                (Command::PlayPad(path), 4, Some(exp)) => path.as_path() == exp,
                _ => false,
            };
            if !same_cmd {
                return false;
            }
        }
        iter.next().is_none()
    }

    /// Register exactly `bindings` (if they changed since the last call).
    /// Returns the shortcuts the system refused, usually because another app
    /// already owns them. Wayland results are reported asynchronously.
    pub fn set(&mut self, bindings: Vec<(String, Command)>) -> Vec<String> {
        if bindings == self.bindings {
            return Vec::new();
        }
        match &mut self.backend {
            Backend::Keys(manager) => {
                let _ = manager.unregister_all(&self.registered);
                self.registered.clear();
                let mut actions = HashMap::new();
                let mut refused = Vec::new();
                for (text, command) in &bindings {
                    match text.parse::<HotKey>() {
                        Ok(hotkey) if manager.register(hotkey).is_ok() => {
                            actions.insert(hotkey.id(), command.clone());
                            self.registered.push(hotkey);
                        }
                        _ => refused.push(text.clone()),
                    }
                }
                self.actions.lock().bindings = actions;
                self.bindings = bindings;
                refused
            }
            #[cfg(target_os = "linux")]
            Backend::Portal(portal) => {
                let (actions, planned, refused) = crate::portal_shortcuts::plan(&bindings);
                portal.replace(planned);
                self.actions.lock().bindings = actions;
                self.bindings = bindings;
                refused
            }
        }
    }

    pub fn pending(&self) -> bool {
        #[cfg(target_os = "linux")]
        if let Backend::Portal(portal) = &self.backend {
            return portal.pending();
        }
        false
    }

    pub fn any_refused(&self) -> bool {
        self.bindings
            .iter()
            .any(|(text, action)| self.was_refused(text, action))
    }

    pub fn retry(&mut self, _ctx: &egui::Context, _commands: Sender<Command>) -> Result<()> {
        #[cfg(target_os = "linux")]
        if let Backend::Portal(portal) = &mut self.backend
            && portal.stopped()
        {
            *portal = crate::portal_shortcuts::connect(_ctx, _commands)?
                .context("Shortcut portal unavailable")?;
        }
        let bindings = std::mem::take(&mut self.bindings);
        self.set(bindings);
        Ok(())
    }

    /// Whether the last registration attempted this exact binding but
    /// could not activate it. An edit not yet passed to `set` is pending.
    pub fn was_refused(&self, shortcut: &str, command: &Command) -> bool {
        if !self
            .bindings
            .iter()
            .any(|(text, action)| text == shortcut && action == command)
        {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Backend::Portal(portal) = &self.backend
            && portal.refused(command)
        {
            return true;
        }
        match shortcut.parse::<HotKey>() {
            Ok(key) => self.actions.lock().bindings.get(&key.id()) != Some(command),
            Err(_) => true,
        }
    }
}

/// The shortcut for `key` pressed with `mods`, as "Ctrl+Shift+M".
///
/// Ordinary keys need Ctrl or Alt so a shortcut can't swallow normal
/// typing; F13-F24 (spare keys on macro pads and stream decks) work alone.
/// A key to `hold` while talking can also be a plain function key or Insert.
pub fn combo(key: egui::Key, mods: egui::Modifiers, hold: bool) -> Result<String, &'static str> {
    let name = match key.name() {
        "Equals" | "Plus" => "Equal",
        "Backtick" => "Backquote",
        "OpenBracket" => "BracketLeft",
        "CloseBracket" => "BracketRight",
        name => name,
    };
    let spare = matches!(
        name.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()),
        Some(n) if (13..=24).contains(&n) || hold && n <= 12
    ) || hold && name == "Insert";
    if !spare && !mods.ctrl && !mods.alt {
        return Err(if hold {
            "Hold Ctrl or Alt with the key (F1-F24 and Insert work alone)"
        } else {
            "Hold Ctrl or Alt with the key (F13-F24 work alone)"
        });
    }
    let mut text = String::new();
    for (held, label) in [
        (mods.ctrl, "Ctrl+"),
        (mods.alt, "Alt+"),
        (mods.shift, "Shift+"),
    ] {
        if held {
            text.push_str(label);
        }
    }
    text.push_str(name);
    match text.parse::<HotKey>() {
        Ok(_) => Ok(text),
        Err(_) => Err("That key can't be a shortcut"),
    }
}

/// Whether two shortcut strings mean the same key combination.
pub fn same(a: &str, b: &str) -> bool {
    match (a.parse::<HotKey>(), b.parse::<HotKey>()) {
        (Ok(a), Ok(b)) => a.id() == b.id(),
        _ => a.eq_ignore_ascii_case(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL_ALT: egui::Modifiers = egui::Modifiers {
        alt: true,
        ctrl: true,
        shift: false,
        mac_cmd: false,
        command: true,
    };

    #[test]
    fn combos_read_naturally_and_parse() {
        assert_eq!(
            combo(egui::Key::Num1, CTRL_ALT, false).unwrap(),
            "Ctrl+Alt+1"
        );
        assert_eq!(
            combo(
                egui::Key::M,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                false
            )
            .unwrap(),
            "Ctrl+Shift+M"
        );
        assert_eq!(
            combo(egui::Key::Equals, egui::Modifiers::ALT, false).unwrap(),
            "Alt+Equal"
        );
        assert_eq!(
            combo(egui::Key::F13, egui::Modifiers::NONE, false).unwrap(),
            "F13"
        );
    }

    #[test]
    fn plain_typing_keys_are_refused() {
        assert!(combo(egui::Key::M, egui::Modifiers::NONE, false).is_err());
        assert!(combo(egui::Key::M, egui::Modifiers::SHIFT, false).is_err());
        assert!(combo(egui::Key::F5, egui::Modifiers::NONE, false).is_err());
        assert!(
            combo(egui::Key::F30, CTRL_ALT, false).is_err(),
            "Windows has no F30 shortcut"
        );
    }

    #[test]
    fn keys_to_hold_can_be_plain_function_keys_but_never_typing_keys() {
        for (key, name) in [
            (egui::Key::F1, "F1"),
            (egui::Key::F8, "F8"),
            (egui::Key::F13, "F13"),
            (egui::Key::Insert, "Insert"),
        ] {
            assert_eq!(combo(key, egui::Modifiers::NONE, true).unwrap(), name);
        }
        for key in [egui::Key::M, egui::Key::Space, egui::Key::Home] {
            assert!(combo(key, egui::Modifiers::NONE, true).is_err());
            assert!(combo(key, egui::Modifiers::SHIFT, true).is_err());
        }
        assert!(combo(egui::Key::Insert, egui::Modifiers::NONE, false).is_err());
        assert_eq!(combo(egui::Key::M, CTRL_ALT, true).unwrap(), "Ctrl+Alt+M");
    }

    #[test]
    fn held_microphone_keys_release_even_after_being_reassigned() {
        for (press, release) in [
            (Command::PushToTalk(true), Command::PushToTalk(false)),
            (Command::PushToMute(true), Command::PushToMute(false)),
        ] {
            let mut actions = Actions::default();
            actions.bindings.insert(1, press.clone());
            assert_eq!(actions.event(1, HotKeyState::Pressed), Some(press));
            actions.bindings.insert(1, Command::ToggleBypass);
            assert_eq!(actions.event(1, HotKeyState::Released), Some(release));
        }
    }

    #[test]
    fn same_ignores_spelling() {
        assert!(same("Ctrl+Alt+1", "control+alt+Digit1"));
        assert!(!same("Ctrl+Alt+1", "Ctrl+Alt+2"));
    }

    #[test]
    fn held_dictation_releases_after_shortcuts_are_cleared_or_reassigned() {
        let mut actions = Actions::default();
        actions.bindings.insert(1, Command::Dictate);
        assert_eq!(
            actions.event(1, HotKeyState::Pressed),
            Some(Command::Dictate)
        );
        actions.bindings.clear();
        assert_eq!(
            actions.event(1, HotKeyState::Released),
            Some(Command::DictateReleased)
        );

        actions.bindings.insert(1, Command::Dictate);
        actions.event(1, HotKeyState::Pressed);
        actions.bindings.insert(1, Command::ToggleMute);
        assert_eq!(
            actions.event(1, HotKeyState::Released),
            Some(Command::DictateReleased)
        );
        assert_eq!(
            actions.event(1, HotKeyState::Released),
            None,
            "a release is handled only once"
        );
    }

    #[test]
    fn rebinding_a_held_key_does_not_release_the_new_action() {
        let mut actions = Actions::default();
        actions.bindings.insert(1, Command::ToggleMute);
        assert_eq!(
            actions.event(1, HotKeyState::Pressed),
            Some(Command::ToggleMute)
        );
        actions.bindings.insert(1, Command::Dictate);
        assert_eq!(actions.event(1, HotKeyState::Released), None);
    }
}
