//! Soundboard tab: recording clips, the pads (with per-pad volume and
//! hotkeys), and playback.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use crossbeam_channel::{Receiver, TryRecvError};
use eframe::egui::{self, Color32, ComboBox, RichText, ScrollArea};

use super::routes::{default_microphone_label, default_output_label};
use super::{
    AMBER, App, Binding, CYAN, CachedClip, GREEN, MUTED, RED, VIOLET, clip_key, clock_time,
    file_name, number_field, number_text_edit, short, volume_slider, volume_slider_up_to,
};
use crate::config::{BoardPage, Pad, PadColor};
use crate::record::{self, PEAKS_PER_SECOND, Recorder, Source};
use crate::widgets;

#[cfg(windows)]
fn computer_audio_available(_inputs: &[String], _monitors: &[String]) -> bool {
    true
}

#[cfg(not(windows))]
fn computer_audio_available(inputs: &[String], monitors: &[String]) -> bool {
    inputs.iter().any(|name| {
        monitors.iter().any(|monitor| monitor == name) || record::is_monitor_source(name)
    })
}

pub(super) struct PadRename {
    path: PathBuf,
    text: String,
    focus: bool,
}

#[derive(Default)]
pub(super) struct ClipImport {
    /// The first path belongs to the current job unless it was cancelled.
    files: VecDeque<PathBuf>,
    /// The page each queued file was dropped on, if any.
    pages: std::collections::HashMap<PathBuf, u32>,
    job: Option<Receiver<anyhow::Result<CachedClip>>>,
    cancel: Arc<AtomicBool>,
    total: usize,
    added: usize,
    invalid: Vec<String>,
}

impl ClipImport {
    pub(super) fn has_pending_files(&self) -> bool {
        !self.files.is_empty()
    }
}

impl Drop for ClipImport {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(super) struct RecordingSave {
    job: Receiver<anyhow::Result<PathBuf>>,
    add_to_board: bool,
    page: Option<u32>,
}

enum RecordingDestination {
    Wav(PathBuf),
    Soundboard(String),
}

pub(super) fn focus_soundboard_control(ctx: &egui::Context, target: egui::Id) {
    widgets::finish_keyboard_activation(ctx);
    ctx.memory_mut(|memory| memory.request_focus(target));
    ctx.data_mut(|data| {
        data.insert_temp(egui::Id::new("soundboard-focus-reveal"), target);
        data.insert_temp(egui::Id::new("soundboard-explicit-focus"), target);
    });
    ctx.request_repaint();
}

fn add_clips_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.scope_builder(
        egui::UiBuilder::new().id(egui::Id::new("soundboard-add")),
        |ui| ui.add(egui::Button::new(RichText::new(label).color(Color32::BLACK)).fill(CYAN)),
    )
    .inner
    .on_hover_text("Up to 10 minutes per clip (5 minutes at 192 kHz)")
}

/// Views are temporary. Pad order, hotkeys and playback always use the
/// original board index, even when the visible grid is filtered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PadView {
    All,
    Starred,
    Active,
}

pub(super) fn pad_color(color: PadColor) -> Color32 {
    match color {
        PadColor::Mint => CYAN,
        PadColor::Sky => Color32::from_rgb(101, 199, 255),
        PadColor::Violet => VIOLET,
        PadColor::Gold => AMBER,
        PadColor::Rose => RED,
    }
}

impl App {
    fn draw_pad_color(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(pad) = self.settings.sounds.get_mut(index) else {
            return;
        };
        let original = pad.color;
        ui.horizontal(|ui| {
            ui.label("Pad color");
            for (color, name) in [
                (PadColor::Mint, "Mint"),
                (PadColor::Sky, "Sky"),
                (PadColor::Violet, "Violet"),
                (PadColor::Gold, "Gold"),
                (PadColor::Rose, "Rose"),
            ] {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(28., 28.), egui::Sense::click());
                let response = response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(name);
                if response.clicked() {
                    widgets::finish_keyboard_activation(ui.ctx());
                    pad.color = color;
                }
                let selected = pad.color == color;
                response.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::RadioButton,
                        true,
                        selected,
                        format!("{name} pad color"),
                    )
                });
                if response.has_focus() {
                    ui.painter().rect_stroke(
                        rect,
                        5.,
                        ui.visuals().selection.stroke,
                        egui::StrokeKind::Inside,
                    );
                }
                let center = rect.center();
                let p = ui.painter();
                p.circle_filled(
                    center,
                    if response.hovered() { 11. } else { 9. },
                    pad_color(color),
                );
                if selected {
                    let mark =
                        [(-4., 0.), (-1., 3.), (4., -3.)].map(|(x, y)| center + egui::vec2(x, y));
                    p.add(egui::Shape::line(
                        mark.to_vec(),
                        egui::Stroke::new(2., Color32::from_gray(22)),
                    ));
                }
            }
        });
        if original != pad.color {
            self.touch();
        }
    }

    fn clear_pad_filters(&mut self) {
        self.pad_filter.clear();
        self.pad_view = PadView::All;
    }

    /// The named page, also the destination for new clips.
    fn board_page(&self) -> Option<u32> {
        self.settings
            .board_page
            .filter(|id| self.settings.board_pages.iter().any(|page| page.id == *id))
    }

    fn show_board_page(&mut self, page: Option<u32>) {
        if self.settings.board_page != page || self.settings.board_unassigned {
            self.settings.board_page = page;
            self.settings.board_unassigned = false;
            self.touch();
        }
    }

    fn showing_unassigned(&self) -> bool {
        self.settings.board_unassigned
            && self.settings.board_page.is_none()
            && !self.settings.board_pages.is_empty()
    }

    fn pad_on_current_page(&self, page: Option<u32>) -> bool {
        if self.showing_unassigned() {
            page.is_none_or(|id| !self.settings.board_pages.iter().any(|p| p.id == id))
        } else {
            self.board_page().is_none_or(|id| page == Some(id))
        }
    }

    /// Add a page and show it. A name already in use shows that page instead.
    fn add_board_page(&mut self) {
        let name = self.page_name.trim().to_owned();
        let pages = &mut self.settings.board_pages;
        let existing = pages.iter().find(|p| p.name.eq_ignore_ascii_case(&name));
        let id = existing.map(|page| page.id).unwrap_or_else(|| {
            let mut id = pages
                .iter()
                .map(|page| page.id)
                .max()
                .unwrap_or(0)
                .wrapping_add(1);
            while id == 0 || pages.iter().any(|page| page.id == id) {
                id = id.wrapping_add(1);
            }
            pages.push(BoardPage { id, name });
            id
        });
        self.page_name.clear();
        self.clear_pad_filters();
        self.show_board_page(Some(id));
        self.touch();
    }

    /// Delete a page. Its pads stay on the board.
    fn delete_board_page(&mut self, id: u32) {
        self.settings.board_pages.retain(|page| page.id != id);
        // A later page may reuse the ID. Detach pending and removed clips too.
        for pad in self
            .settings
            .sounds
            .iter_mut()
            .chain(self.removed_pads.iter_mut().map(|(_, pad)| pad))
        {
            pad.page = pad.page.filter(|page| *page != id);
        }
        if let Some(import) = &mut self.clip_import {
            import.pages.retain(|_, page| *page != id);
        }
        if let Some(save) = &mut self.recording_save {
            save.page = save.page.filter(|page| *page != id);
        }
        if self.settings.board_page == Some(id) {
            self.settings.board_page = None;
        }
        if self.settings.board_pages.is_empty() {
            self.settings.board_unassigned = false;
        }
        self.touch();
    }

    fn set_pad_page(&mut self, index: usize, page: Option<u32>) {
        if let Some(pad) = self.settings.sounds.get_mut(index)
            && pad.page != page
        {
            pad.page = page;
            let destination = self
                .settings
                .board_pages
                .iter()
                .find(|p| Some(p.id) == page)
                .map_or_else(|| "Unassigned".to_owned(), page_label);
            self.sound_status = (
                format!("Moved {} to {destination}", pad.display_name()),
                GREEN,
            );
            self.touch();
        }
    }

    /// Page tabs. Drop a pad on one to move it there.
    fn draw_board_pages(&mut self, ui: &mut egui::Ui) {
        let current = self.board_page();
        let unassigned = self.showing_unassigned();
        let mut show = None;
        let mut dropped = None;
        let mut rename = None;
        let mut delete = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            if !self.settings.board_pages.is_empty() {
                let all = ui
                    .selectable_label(current.is_none() && !unassigned, "All pads")
                    .on_hover_text("Show the pads from every page");
                widgets::scroll_on_focus(&all);
                if all.clicked() {
                    show = Some(None);
                }
                let none = ui.selectable_label(unassigned, "Unassigned").on_hover_text(
                    "Show pads without a page. Drop a pad here to take it off its page.",
                );
                widgets::scroll_on_focus(&none);
                if none.clicked() {
                    widgets::finish_keyboard_activation(ui.ctx());
                    self.settings.board_page = None;
                    self.settings.board_unassigned = true;
                    self.touch();
                }
                if let Some(index) = pad_dropped_on_tab(ui, &none) {
                    dropped = Some((index, None));
                }
            }
            for page in &self.settings.board_pages {
                let tab = ui
                    .scope_builder(
                        egui::UiBuilder::new().id(egui::Id::new(("board-page", page.id))),
                        |ui| {
                            ui.add(
                                egui::Button::selectable(
                                    current == Some(page.id),
                                    page_label(page),
                                )
                                .truncate(),
                            )
                        },
                    )
                    .inner;
                widgets::scroll_on_focus(&tab);
                if tab.clicked() {
                    show = Some(Some(page.id));
                }
                if let Some(index) = pad_dropped_on_tab(ui, &tab) {
                    dropped = Some((index, Some(page.id)));
                }
                let menu_id = egui::Popup::default_response_id(&tab);
                let keyboard = tab.has_focus()
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::SHIFT, egui::Key::F10)
                    });
                if keyboard {
                    egui::Popup::open_id(ui.ctx(), menu_id);
                }
                let opening = keyboard || tab.secondary_clicked();
                if opening {
                    self.page_name.clone_from(&page.name);
                }
                let menu = egui::Popup::context_menu(&tab)
                    .anchor(&tab)
                    .width(220.)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        if page_name_form(
                            ui,
                            &mut self.page_name,
                            opening,
                            &self.settings.board_pages,
                            Some(page.id),
                        ) {
                            rename = Some(page.id);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Delete page").clicked() {
                            delete = Some(page.id);
                            ui.close();
                        }
                        ui.weak("Its pads stay under All pads.");
                    });
                if menu.is_some()
                    && !egui::Popup::is_id_open(ui.ctx(), menu_id)
                    && ui.input(|input| input.key_pressed(egui::Key::Escape))
                {
                    tab.request_focus();
                }
                tab.on_hover_text("Drop a pad here to move it. Right-click to rename or delete.");
            }
            let new_page = self.draw_new_page(ui);
            if delete.is_some() && self.settings.sounds.is_empty() {
                focus_soundboard_control(ui.ctx(), new_page);
            }
        });
        if let Some(page) = show {
            widgets::finish_keyboard_activation(ui.ctx());
            self.show_board_page(page);
        }
        if let Some(id) = rename {
            widgets::finish_keyboard_activation(ui.ctx());
            let name = self.page_name.trim().to_owned();
            if let Some(page) = self.settings.board_pages.iter_mut().find(|p| p.id == id)
                && page.name != name
            {
                page.name = name;
                self.touch();
            }
            self.page_name.clear();
        }
        if let Some(id) = delete {
            widgets::finish_keyboard_activation(ui.ctx());
            self.delete_board_page(id);
            if !self.settings.sounds.is_empty() {
                focus_soundboard_control(ui.ctx(), egui::Id::new("soundboard-search"));
            }
        }
        if let Some((index, page)) = dropped {
            self.set_pad_page(index, page);
        }
    }

    fn draw_new_page(&mut self, ui: &mut egui::Ui) -> egui::Id {
        let button = ui
            .scope_builder(
                egui::UiBuilder::new().id(egui::Id::new("board-page-new")),
                |ui| ui.button("New page"),
            )
            .inner
            .on_hover_text("Group pads, such as games, music or memes");
        widgets::scroll_on_focus(&button);
        let menu_id = egui::Popup::default_response_id(&button);
        let opening = button.clicked() && !egui::Popup::is_id_open(ui.ctx(), menu_id);
        if opening {
            widgets::finish_keyboard_activation(ui.ctx());
            self.page_name.clear();
        }
        let mut add = false;
        let menu = egui::Popup::menu(&button)
            .width(220.)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                add = page_name_form(
                    ui,
                    &mut self.page_name,
                    opening,
                    &self.settings.board_pages,
                    None,
                );
                if add {
                    ui.close();
                }
            });
        if add {
            widgets::finish_keyboard_activation(ui.ctx());
            self.add_board_page();
        }
        if menu.is_some()
            && !egui::Popup::is_id_open(ui.ctx(), menu_id)
            && (add || ui.input(|input| input.key_pressed(egui::Key::Escape)))
        {
            button.request_focus();
        }
        button.id
    }

    /// Choose a pad's page in its menus.
    fn draw_pad_page(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(pad) = self.settings.sounds.get(index) else {
            return;
        };
        if self.settings.board_pages.is_empty() {
            return;
        }
        let current = pad.page;
        let mut chosen = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.label("Page");
            let none = ui.selectable_label(current.is_none(), "Unassigned");
            if none.clicked() {
                chosen = Some((None, none.has_focus()));
            }
            for page in &self.settings.board_pages {
                let choice = ui.add(
                    egui::Button::selectable(current == Some(page.id), page_label(page)).truncate(),
                );
                if choice.clicked() {
                    chosen = Some((Some(page.id), choice.has_focus()));
                }
            }
        });
        if let Some((page, focused)) = chosen {
            self.set_pad_page(index, page);
            if !self.pad_on_current_page(page) {
                // The pad leaves the page being shown, and its menu with it.
                ui.close();
                if focused {
                    widgets::finish_keyboard_activation(ui.ctx());
                    focus_soundboard_control(ui.ctx(), egui::Id::new("soundboard-search"));
                }
            }
        }
    }

    fn pad_matches(&self, pad: &Pad, query: &str) -> bool {
        if !self.pad_on_current_page(pad.page) {
            return false;
        }
        let visible = match self.pad_view {
            PadView::All => true,
            PadView::Starred => pad.starred,
            PadView::Active => {
                self.pad_progress.contains_key(&clip_key(&pad.path)) || self.clip_loading(&pad.path)
            }
        };
        visible
            && (query.is_empty()
                || pad.display_name().to_lowercase().contains(query)
                || pad
                    .hotkey
                    .as_ref()
                    .is_some_and(|k| k.to_lowercase().contains(query)))
    }

    fn draw_pad_filters(&mut self, ui: &mut egui::Ui, reveal: Option<egui::Id>) -> bool {
        let id = egui::Id::new("soundboard-search");
        let find = self.capturing.is_none()
            && self.renaming_pad.is_none()
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F));
        let to_first = self.capturing.is_none()
            && ui.memory(|m| m.has_focus(id))
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
        ui.horizontal_wrapped(|ui| {
            let width = ui.available_width();
            ui.spacing_mut().item_spacing.x = 6.;
            for (view, label, hint) in [
                (PadView::All, "All", "Show the full board"),
                (
                    PadView::Starred,
                    "On strip",
                    "Show starred pads on the floating strip",
                ),
                (
                    PadView::Active,
                    "Active",
                    "Show playing, paused and loading clips",
                ),
            ] {
                let tab = ui
                    .selectable_value(&mut self.pad_view, view, label)
                    .on_hover_text(hint);
                widgets::scroll_on_focus(&tab);
            }
            let search = ui
                .add(
                    egui::TextEdit::singleline(&mut self.pad_filter)
                        .id(id)
                        .hint_text("Search clips")
                        .desired_width((width - 236.).clamp(118., 260.)),
                )
                .on_hover_text(
                    "Ctrl+F searches names and hotkeys. Press Down to focus the first match.",
                );
            if find {
                search.request_focus();
            }
            widgets::scroll_on_focus(&search);
            if find || reveal == Some(search.id) {
                search.scroll_to_me(Some(egui::Align::Center));
            }
            if !self.pad_filter.is_empty() {
                let clear = ui.button("×").on_hover_text("Clear search");
                clear.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clear search")
                });
                widgets::scroll_on_focus(&clear);
                if clear.clicked() {
                    widgets::finish_keyboard_activation(ui.ctx());
                    self.pad_filter.clear();
                    search.request_focus();
                }
            }
            if width >= 815. {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak("Click a name to rename or drag a pad to reorder.");
                });
            }
        });
        to_first
    }

    pub(super) fn reveal_pad(&mut self, index: usize, ctx: &egui::Context) {
        if self.quitting {
            return;
        }
        let Some(path) = self.settings.sounds.get(index).map(|pad| pad.path.clone()) else {
            return;
        };
        self.finish_pad_rename(true);
        self.capturing = None;
        self.close_trim_editor();
        egui::Popup::close_all(ctx);
        self.clear_pad_filters();
        // Show the pad where it lives, unless every pad is already showing.
        if !self.pad_on_current_page(self.settings.sounds[index].page) {
            self.show_board_page(self.settings.sounds[index].page);
        }
        self.pad_to_reveal = Some(path);
        self.page = super::Page::Soundboard;
        self.set_collapsed(ctx, false);
    }

    pub(super) fn begin_pad_rename(&mut self, pad: &Pad) {
        self.finish_pad_rename(true);
        self.capturing = None;
        self.renaming_pad = Some(PadRename {
            path: pad.path.clone(),
            text: pad.display_name(),
            focus: true,
        });
    }

    pub(super) fn finish_pad_rename(&mut self, save: bool) {
        let Some(edit) = self.renaming_pad.take() else {
            return;
        };
        if !save {
            return;
        }
        let Some(pad) = self
            .settings
            .sounds
            .iter_mut()
            .find(|pad| pad.path == edit.path)
        else {
            return;
        };
        let name = edit.text.trim();
        if name == pad.display_name() {
            return;
        }
        let name = (!name.is_empty()).then(|| name.to_owned());
        if pad.name != name {
            pad.name = name;
            if pad.starred && self.settings.strip_width.is_none() {
                // Fit the new label when the strip hasn't been resized by hand.
                self.overlay_placement = Default::default();
            }
            self.touch();
        }
    }

    fn draw_pad_rename(&mut self, ui: &mut egui::Ui, path: &Path, rect: egui::Rect) {
        let Some(edit) = self.renaming_pad.as_mut().filter(|edit| edit.path == path) else {
            return;
        };
        let first_frame = std::mem::take(&mut edit.focus);
        let pending = if first_frame {
            let name_id = ui.id().with(("sound_name", path));
            ui.input_mut(|input| {
                let opening = input.events.iter().position(|event| match event {
                    egui::Event::Key {
                        key: egui::Key::Enter | egui::Key::Space,
                        pressed: true,
                        ..
                    } => true,
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    } => rect.contains(*pos),
                    egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                        action: egui::accesskit::Action::Click,
                        target_tree: egui::accesskit::TreeId::ROOT,
                        target_node,
                        ..
                    }) => *target_node == name_id.accesskit_id(),
                    _ => false,
                });
                opening.map_or_else(Vec::new, |opening| {
                    let space = matches!(
                        input.events[opening],
                        egui::Event::Key {
                            key: egui::Key::Space,
                            ..
                        }
                    );
                    let mut pending = input.events.split_off(opening + 1);
                    // Space opens the editor; its native text event is not a new name.
                    if space
                        && matches!(pending.first(), Some(egui::Event::Text(text)) if text == " ")
                    {
                        pending.remove(0);
                    }
                    pending
                })
            })
        } else {
            Vec::new()
        };
        // Preserve deferred typing before consuming the action opening the editor.
        if first_frame {
            widgets::finish_keyboard_activation(ui.ctx());
        }
        let response = ui
            .place(
                rect,
                egui::TextEdit::singleline(&mut edit.text)
                    .id(ui.id().with(("rename_pad", path)))
                    .font(egui::FontId::proportional(14.0))
                    .desired_width(rect.width()),
            )
            .on_hover_text("Enter to save, Esc to cancel. Leave blank to use the filename.");
        if first_frame {
            response.request_focus();
            if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), response.id) {
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(edit.text.chars().count()),
                    )));
                state.store(ui.ctx(), response.id);
            }
            // Focus and select the existing name before applying input that
            // arrived in the same batch as the action opening this editor.
            super::defer_keyboard_input(ui, Some(response.id), pending);
        }
        let cancel = ui.input(|input| input.key_pressed(egui::Key::Escape));
        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
        if cancel || (!first_frame && (response.lost_focus() || enter)) {
            let restore = ui.input(|input| {
                input.focused
                    && (cancel || enter)
                    && !input.pointer.any_down()
                    && !input.pointer.any_released()
            }) && (response.has_focus()
                || (response.lost_focus() && ui.memory(|memory| memory.focused()).is_none()));
            response.surrender_focus();
            self.finish_pad_rename(!cancel);
            if restore {
                let filter = self.pad_filter.trim().to_lowercase();
                let hidden = self
                    .settings
                    .sounds
                    .iter()
                    .find(|pad| pad.path == path)
                    .is_some_and(|pad| !self.pad_matches(pad, &filter));
                let target = if hidden {
                    egui::Id::new("soundboard-search")
                } else {
                    ui.id().with(("sound_name", path))
                };
                focus_soundboard_control(ui.ctx(), target);
            }
        }
    }

    fn add_sounds(&mut self, ctx: &egui::Context) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("Audio files", &["wav", "flac", "ogg", "mp3", "aiff", "aif"])
            .add_filter("All files", &["*"])
            .pick_files()
        else {
            return;
        };
        self.import_sounds(paths, ctx);
    }

    /// Re-adding the same file supersedes any removed version of that pad.
    fn add_new_pad(&mut self, path: PathBuf, page: Option<u32>) -> bool {
        if self.settings.sounds.iter().any(|pad| pad.path == path) {
            return false;
        }
        self.removed_pads.retain(|(_, pad)| pad.path != path);
        self.settings.sounds.push(Pad {
            page,
            ..Pad::new(path)
        });
        self.touch();
        true
    }

    /// Both the file picker and native file drops validate and cache clips
    /// before adding pads. Existing pads keep their names, trims and hotkeys.
    fn import_sounds(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let page = self.board_page();
        let import = self.clip_import.get_or_insert_with(ClipImport::default);
        for path in paths {
            if self.settings.sounds.iter().any(|p| p.path == path) || import.files.contains(&path) {
                continue;
            }
            if let Some(page) = page {
                import.pages.insert(path.clone(), page);
            }
            import.files.push_back(path);
            import.total += 1;
        }
        self.poll_clip_import(ctx);
    }

    pub(super) fn poll_clip_import(&mut self, ctx: &egui::Context) {
        let Some(mut import) = self.clip_import.take() else {
            return;
        };
        let result = import.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("clip decoder stopped unexpectedly")))
            }
        });
        if let Some(result) = result {
            import.job = None;
            if import.cancel.load(Ordering::Relaxed) {
                // New files can queue while cancellation finishes. The old result
                // must not consume one of them or overwrite the cancellation status.
                import.cancel = Arc::default();
                if import.files.is_empty() {
                    return;
                }
            } else {
                let path = import.files.pop_front().expect("an import job has a path");
                let page = import.pages.remove(&path);
                let result = result.and_then(|clip| {
                    clip.validate_source(&path)?;
                    Ok(clip)
                });
                match result {
                    Ok(clip) => {
                        self.cache_clip(path.clone(), clip);
                        if self.add_new_pad(path, page) {
                            if !ctx.memory(|memory| {
                                memory.has_focus(egui::Id::new("soundboard-search"))
                            }) {
                                self.clear_pad_filters();
                            }
                            import.added += 1;
                        }
                    }
                    Err(error) => {
                        crate::logfile::error(format_args!(
                            "could not import {}: {error:#}",
                            path.display()
                        ));
                        let mut name = file_name(&path);
                        if error.is::<crate::decode::ClipTooLong>() {
                            name.push_str(&format!(" · {error}"));
                        }
                        import.invalid.push(name);
                    }
                }
            }
        }

        while import.job.is_none()
            && let Some(path) = import.files.front().cloned()
        {
            let (done, job) = crossbeam_channel::bounded(1);
            let cancel = Arc::clone(&import.cancel);
            let wake = ctx.clone();
            let file = path.clone();
            let spawned = std::thread::Builder::new()
                .name("openmic-clip-import".into())
                .spawn(move || {
                    let result = CachedClip::read(&file, &cancel);
                    let _ = done.send(result);
                    wake.request_repaint();
                });
            match spawned {
                Ok(_) => import.job = Some(job),
                Err(error) => {
                    crate::logfile::error(format_args!("could not start clip import: {error}"));
                    import.files.pop_front();
                    import.pages.remove(&path);
                    import.invalid.push(file_name(&path));
                }
            }
        }
        if import.job.is_some() {
            self.clip_import = Some(import);
            return;
        }
        let added_message = format!(
            "Added {} clip{}",
            import.added,
            if import.added == 1 { "" } else { "s" }
        );
        self.sound_status = match (import.added, import.invalid.is_empty()) {
            (0, false) => (
                format!("Could not read: {}", import.invalid.join(", ")),
                RED,
            ),
            (_, false) => (
                format!(
                    "{added_message} · Could not read: {}",
                    import.invalid.join(", ")
                ),
                AMBER,
            ),
            (0, true) => ("These clips are already on the soundboard".into(), MUTED),
            (_, true) => (added_message, GREEN),
        };
    }

    fn cancel_clip_import(&mut self) {
        let Some(import) = &mut self.clip_import else {
            return;
        };
        import.cancel.store(true, Ordering::Relaxed);
        import.files.clear();
        import.pages.clear();
        import.total = 0;
        import.added = 0;
        import.invalid.clear();
        if import.job.is_none() {
            self.clip_import = None;
        }
        self.sound_status = (
            "Import cancelled · clips already added are kept".into(),
            AMBER,
        );
    }

    pub(super) fn import_dropped_sounds(&mut self, ctx: &egui::Context) {
        let paths: Vec<_> = ctx
            .input_mut(|input| std::mem::take(&mut input.raw.dropped_files))
            .into_iter()
            .map(|file| file.path().to_owned())
            .collect();
        if paths.is_empty() {
            return;
        }
        self.finish_pad_rename(true);
        self.capturing = None;
        self.page = super::Page::Soundboard;
        self.clear_pad_filters();
        self.import_sounds(paths, ctx);
    }

    pub(super) fn remove_clip(&mut self, index: usize) {
        if index >= self.settings.sounds.len() {
            return;
        }
        let removed = self.settings.sounds.remove(index);
        if self.settings.sounds.is_empty() {
            self.clear_pad_filters();
        }
        self.cancel_clip_loading(&removed.path);
        if self
            .renaming_pad
            .as_ref()
            .is_some_and(|edit| edit.path == removed.path)
        {
            self.renaming_pad = None;
        }
        let key = clip_key(&removed.path);
        if let Some(engine) = &self.engine {
            engine.stop_sound(key);
        }
        self.playing.retain(|&k| k != key);
        self.pad_progress.remove(&key);
        self.forget_clip(&removed.path);
        if self.capturing == Some(Binding::Pad(removed.path.clone())) {
            self.capturing = None;
        }
        self.sound_status = (format!("Removed {}", removed.display_name()), MUTED);
        self.removed_pads.push_back((index, removed));
        if self.removed_pads.len() > 20 {
            self.removed_pads.pop_front();
        }
        self.touch();
    }

    fn undo_pad_removal(&mut self, ctx: &egui::Context) {
        let Some((index, mut pad)) = self.removed_pads.pop_back() else {
            return;
        };
        // A reassigned shortcut belongs to its new owner, even during capture.
        let taken = pad.hotkey.take_if(|key| {
            self.configured_shortcuts()
                .any(|(other, _, _)| crate::hotkeys::same(key, other))
        });
        let name = pad.display_name();
        self.sound_status = match taken {
            Some(key) => (
                format!("{key} in use · Restored {name} without a shortcut"),
                AMBER,
            ),
            None => (format!("Restored {name}"), GREEN),
        };
        self.finish_pad_rename(true);
        self.capturing = None;
        self.close_trim_editor();
        egui::Popup::close_all(ctx);
        if !self.pad_on_current_page(pad.page) {
            self.show_board_page(pad.page);
        }
        if !self.pad_matches(&pad, &self.pad_filter.trim().to_lowercase()) {
            self.clear_pad_filters();
        }
        self.pad_to_reveal = Some(pad.path.clone());
        self.settings
            .sounds
            .insert(index.min(self.settings.sounds.len()), pad);
        self.touch();
        widgets::finish_keyboard_activation(ctx);
        ctx.request_repaint();
    }

    fn removal_shortcut(&self, ctx: &egui::Context) -> bool {
        if self.removed_pads.is_empty()
            || self.capturing.is_some()
            || self.renaming_pad.is_some()
            || self.confirm_quit
            || self.show_release_notes
            || ctx.text_edit_focused()
            || egui::Popup::is_any_open(ctx)
        {
            return false;
        }
        ctx.input_mut(|input| {
            input.focused && input.events.iter().any(|event| matches!(
                event, egui::Event::Key { key: egui::Key::Z, pressed: true, repeat: false, modifiers, .. }
                if modifiers.command_only()
            )) && input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)
        })
    }

    fn set_pad_volume(&mut self, index: usize, volume: f32) {
        let Some(pad) = self.settings.sounds.get_mut(index) else {
            return;
        };
        pad.volume = volume;
        if let Some(engine) = &self.engine {
            engine.set_sound_gain(clip_key(&pad.path), volume);
        }
        self.touch();
    }

    fn start_recording(&mut self) {
        if self.recorder.is_some() || self.take.is_some() {
            return;
        }
        let device = match self.record_source {
            Source::Microphone => self.settings.microphone.as_str(),
            Source::Computer => self.record_output.as_str(),
        };
        match Recorder::start(self.record_source, device) {
            Ok(recorder) => {
                self.recorder = Some(recorder);
                self.record_name = match self.record_source {
                    Source::Microphone => "Mic recording",
                    Source::Computer => "Computer recording",
                }
                .into();
                self.record_status = ("Recording…".into(), RED);
            }
            Err(err) => self.record_status = (format!("{err:#}"), RED),
        }
    }

    fn stop_recording(&mut self) {
        if let Some(recorder) = &mut self.recorder {
            recorder.stop_capture();
            self.record_status = ("Finishing recording…".into(), CYAN);
            self.poll_recording();
        }
    }

    fn finish_recording(&mut self) {
        if let Some(recorder) = self.recorder.take() {
            let full = recorder.is_full();
            self.record_status = match recorder.finish() {
                Ok(Some(take)) => {
                    let duration = clock_time(take.duration());
                    let status = match take.warning() {
                        Some(warning) => (
                            format!("Partial take ready · {duration} · {warning}"),
                            AMBER,
                        ),
                        None if full => (
                            "Reached the 4 GB WAV size limit; your take is ready".into(),
                            AMBER,
                        ),
                        None => (format!("Take ready · {duration}"), GREEN),
                    };
                    self.take = Some(Arc::new(take));
                    status
                }
                Ok(None) => (
                    "No audio was captured. Try again while sound is playing.".into(),
                    AMBER,
                ),
                Err(err) => {
                    self.confirm_quit = false;
                    (format!("{err:#}"), RED)
                }
            };
        }
    }

    pub(super) fn poll_recording(&mut self) {
        if self.recorder.as_ref().is_some_and(Recorder::is_stopping) {
            if self
                .recorder
                .as_ref()
                .is_some_and(Recorder::ready_to_finish)
            {
                self.finish_recording();
            }
            return;
        }
        let error = self.recorder.as_ref().and_then(Recorder::error);
        if let Some(error) = error {
            crate::logfile::error(format_args!("recording stopped: {error}"));
            self.stop_recording();
            if self.recorder.is_some() {
                self.record_status = (format!("Finishing partial take · {error}"), AMBER);
            }
        } else if self.recorder.as_ref().is_some_and(Recorder::is_full) {
            self.stop_recording();
            if self.recorder.is_some() {
                self.record_status = (
                    "WAV size limit reached · finishing your take…".into(),
                    AMBER,
                );
            }
        } else if self.recorder.as_mut().is_some_and(Recorder::take_skipped) {
            self.record_status = (
                "The disk fell behind, so a moment of audio was skipped".into(),
                AMBER,
            );
        }
    }

    fn save_recording(&mut self, ctx: &egui::Context) {
        if self.take.is_none() || self.recording_save.is_some() {
            return;
        }
        let default_name = format!("{}.wav", record::safe_stem(&self.record_name));
        let Some(path) = rfd::FileDialog::new()
            .add_filter("WAV audio", &["wav"])
            .set_file_name(&default_name)
            .save_file()
        else {
            return;
        };
        if !path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
        {
            self.record_status = ("Choose a .wav filename".into(), AMBER);
            return;
        }
        self.start_recording_save(RecordingDestination::Wav(path), ctx);
    }

    fn start_recording_save(&mut self, destination: RecordingDestination, ctx: &egui::Context) {
        if self.recording_save.is_some() {
            return;
        }
        let Some(take) = self.take.clone() else {
            return;
        };
        let add_to_board = matches!(destination, RecordingDestination::Soundboard(_));
        let (done, job) = crossbeam_channel::bounded(1);
        let wake = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("openmic-save-recording".into())
            .spawn(move || {
                let result = match destination {
                    RecordingDestination::Wav(path) => take.save_wav(&path).map(|()| path),
                    RecordingDestination::Soundboard(name) => take.add_to_library(&name),
                };
                let _ = done.send(result);
                wake.request_repaint();
            });
        match spawned {
            Ok(_) => {
                self.recording_save = Some(RecordingSave {
                    job,
                    add_to_board,
                    page: self.board_page(),
                });
                self.record_status = ("Saving recording…".into(), CYAN);
                if self.page == super::Page::Record
                    && ctx.input(|input| {
                        input.focused && !input.pointer.any_down() && !input.pointer.any_released()
                    })
                    && let Some(owner) = ctx.memory(|memory| memory.focused())
                    && let Some((controls, status)) = ctx.data(|data| {
                        data.get_temp::<(Vec<egui::Id>, egui::Id)>(egui::Id::new(
                            "recording-controls",
                        ))
                    })
                    && controls.contains(&owner)
                {
                    ctx.data_mut(|data| {
                        data.insert_temp(egui::Id::new("recording-save-return"), owner);
                        data.insert_temp(
                            egui::Id::new("recording-next-focus"),
                            (owner, Some(status)),
                        );
                    });
                    ctx.request_repaint();
                }
            }
            Err(error) => self.record_status = (format!("Could not start saving: {error}"), RED),
        }
    }

    pub(super) fn poll_recording_save(&mut self, ctx: &egui::Context) {
        let Some(save) = &self.recording_save else {
            return;
        };
        let result = match save.job.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!(
                "Recording save stopped unexpectedly; try again"
            )),
        };
        let add_to_board = save.add_to_board;
        let page = save.page;
        let controls = ctx.data(|data| {
            data.get_temp::<(Vec<egui::Id>, egui::Id)>(egui::Id::new("recording-controls"))
        });
        let (return_focus, pending_focus) = ctx.data_mut(|data| {
            let return_focus = data.get_temp::<egui::Id>(egui::Id::new("recording-save-return"));
            let pending_focus = data
                .get_temp::<(egui::Id, Option<egui::Id>)>(egui::Id::new("recording-next-focus"));
            data.remove::<egui::Id>(egui::Id::new("recording-save-return"));
            data.remove::<(egui::Id, Option<egui::Id>)>(egui::Id::new("recording-next-focus"));
            (return_focus, pending_focus)
        });
        let focused = ctx.memory(|memory| memory.focused());
        // A fast save may finish before the pending move to its status is drawn.
        let focus_owner = controls
            .as_ref()
            .and_then(|(_, status)| {
                if focused == Some(*status) {
                    Some(*status)
                } else {
                    pending_focus
                        .filter(|(owner, target)| {
                            focused == Some(*owner) && *target == Some(*status)
                        })
                        .map(|(owner, _)| owner)
                }
            })
            .filter(|_| self.page == super::Page::Record);
        let succeeded = result.is_ok();
        self.recording_save = None;
        match result {
            Ok(path) => {
                if add_to_board {
                    self.record_status =
                        (format!("Added {} to your pads", file_name(&path)), GREEN);
                    self.add_new_pad(path, page);
                    if !ctx.memory(|memory| memory.has_focus(egui::Id::new("soundboard-search"))) {
                        self.clear_pad_filters();
                    }
                } else {
                    self.record_status = (format!("Saved {}", file_name(&path)), GREEN);
                }
                self.take = None;
            }
            Err(error) => {
                self.confirm_quit = false;
                crate::logfile::error(format_args!("recording was not saved: {error:#}"));
                self.record_status = (format!("{error:#}"), RED);
            }
        }
        if let Some(owner) = focus_owner {
            let target = if succeeded {
                None
            } else {
                return_focus.or_else(|| {
                    controls
                        .as_ref()
                        .and_then(|(controls, _)| controls.first().copied())
                })
            };
            ctx.data_mut(|data| {
                data.insert_temp(egui::Id::new("recording-next-focus"), (owner, target))
            });
            ctx.request_repaint();
        }
    }

    fn draw_recording(&mut self, ui: &mut egui::Ui) {
        let active = self.recorder.is_some();
        let finishing = self.recorder.as_ref().is_some_and(Recorder::is_stopping);
        let take_ready = self.take.is_some();
        let partial = self
            .take
            .as_ref()
            .is_some_and(|take| take.warning().is_some());
        let saving = self.recording_save.is_some();
        let outputs = self.outputs.clone();
        let computer_audio = computer_audio_available(&self.inputs, &self.monitor_inputs);
        let mut start = false;
        let mut stop = false;
        let mut save = false;
        let mut add = false;
        let mut discard = false;
        let mut discard_focus = None;
        let mut record_button = None;
        let mut stop_control = None;
        let mut take_controls = Vec::new();
        let capture_transition = ui
            .data(|data| {
                data.get_temp::<(bool, bool, Option<egui::Id>)>(egui::Id::new(
                    "recording-capture-focus",
                ))
            })
            .filter(|(was_active, was_finishing, _)| {
                *was_active && (!active || finishing != *was_finishing)
            })
            .and_then(|(_, was_finishing, stop)| {
                let status = ui
                    .data(|data| {
                        data.get_temp::<(Vec<egui::Id>, egui::Id)>(egui::Id::new(
                            "recording-controls",
                        ))
                    })
                    .map(|(_, status)| status);
                let owner = if was_finishing { status } else { stop }?;
                let target = if finishing {
                    status
                } else if take_ready {
                    Some(egui::Id::new("recording-name"))
                } else {
                    None
                };
                Some((owner, target))
            });
        let next_focus = ui
            .data_mut(|data| {
                let id = egui::Id::new("recording-next-focus");
                let focus = data.get_temp::<(egui::Id, Option<egui::Id>)>(id);
                data.remove::<(egui::Id, Option<egui::Id>)>(id);
                focus
            })
            .or(capture_transition)
            .filter(|(owner, _)| {
                ui.memory(|memory| memory.has_focus(*owner))
                    && ui.input(|input| {
                        input.focused && !input.pointer.any_down() && !input.pointer.any_released()
                    })
            });
        let spacious = ui.available_width() >= 720. && ui.ctx().content_rect().height() >= 580.;
        let transport_size = if spacious {
            egui::vec2(148., 38.)
        } else {
            egui::Vec2::ZERO
        };
        widgets::card(
            ui,
            "RECORD A CLIP",
            if finishing {
                CYAN
            } else if active {
                RED
            } else {
                VIOLET
            },
            |ui| {
                widgets::badge(
                    ui,
                    if finishing {
                        "Finishing"
                    } else if active {
                        "Recording"
                    } else if saving {
                        "Saving"
                    } else if partial {
                        "Partial take"
                    } else if take_ready {
                        "Take ready"
                    } else {
                        "Local only"
                    },
                    if finishing {
                        CYAN
                    } else if active {
                        RED
                    } else if partial {
                        AMBER
                    } else {
                        VIOLET
                    },
                );
            },
            |ui| {
                if spacious {
                    ui.spacing_mut().interact_size.y = 29.;
                    ui.spacing_mut().item_spacing.y = 7.;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(54.0, ui.spacing().interact_size.y),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.label(RichText::new("Source").weak());
                        },
                    );
                    ui.add_enabled_ui(!active && !take_ready, |ui| {
                        let microphone = ui.selectable_value(
                            &mut self.record_source,
                            Source::Microphone,
                            "Microphone",
                        );
                        widgets::scroll_on_focus(&microphone);
                        if computer_audio {
                            let computer = ui.selectable_value(
                                &mut self.record_source,
                                Source::Computer,
                                "Computer audio",
                            );
                            widgets::scroll_on_focus(&computer);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    let device = ui
                        .allocate_ui_with_layout(
                            egui::vec2(54.0, ui.spacing().interact_size.y),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| ui.label(RichText::new("Device").weak()),
                        )
                        .inner;
                    let recorded_device = self
                        .recorder
                        .as_ref()
                        .map(Recorder::device_name)
                        .or_else(|| self.take.as_ref().map(|take| take.device_name()));
                    match (self.record_source, recorded_device) {
                        (_, Some(name)) => {
                            ui.add(egui::Label::new(name).truncate())
                                .on_hover_text(name);
                        }
                        (Source::Microphone, None) => {
                            let name = if self.settings.microphone.is_empty() {
                                default_microphone_label()
                            } else {
                                &self.settings.microphone
                            };
                            ui.add(egui::Label::new(name).truncate())
                                .on_hover_text(name);
                        }
                        (Source::Computer, None) => {
                            let label = if self.record_output.is_empty() {
                                default_output_label().to_owned()
                            } else {
                                self.record_output.clone()
                            };
                            ui.add_enabled_ui(!active && !take_ready, |ui| {
                                let mut selected = false;
                                let output = ComboBox::from_id_salt("record-output")
                                    .width(ui.available_width().min(360.0))
                                    .selected_text(label.as_str())
                                    .truncate()
                                    .show_ui(ui, |ui| {
                                        ui.style_mut().wrap_mode =
                                            Some(egui::TextWrapMode::Truncate);
                                        for (value, name) in
                                            std::iter::once(("", default_output_label())).chain(
                                                outputs
                                                    .iter()
                                                    .map(|name| (name.as_str(), name.as_str())),
                                            )
                                        {
                                            let choice = ui
                                                .selectable_value(
                                                    &mut self.record_output,
                                                    value.to_owned(),
                                                    name,
                                                )
                                                .on_hover_text(name);
                                            widgets::scroll_on_focus(&choice);
                                            if choice.clicked() {
                                                selected = true;
                                                ui.close();
                                            }
                                        }
                                    })
                                    .response
                                    .on_hover_text(label)
                                    .labelled_by(device.id);
                                if selected {
                                    output.request_focus();
                                }
                                widgets::scroll_on_focus(&output);
                            });
                        }
                    }
                });
                if matches!(self.record_source, Source::Computer) {
                    let selected = self
                        .recorder
                        .as_ref()
                        .map(Recorder::device_name)
                        .or_else(|| self.take.as_ref().map(|take| take.device_name()))
                        .unwrap_or(&self.record_output);
                    if !selected.is_empty() {
                        ui.add(egui::Label::new(format!("Recording source · {selected}")).wrap());
                    }
                }
                ui.weak(match self.record_source {
                    Source::Microphone => "Records the raw mic, before OpenMic processing.",
                    Source::Computer => "Records everything playing through the selected output.",
                });
                ui.add_space(8.0);
                if let Some(recorder) = &self.recorder {
                    let elapsed = recorder.elapsed();
                    let window = 6 * PEAKS_PER_SECOND;
                    let peaks = recorder.recent_peaks(window);
                    ui.scope_builder(
                        egui::UiBuilder::new().id(egui::Id::new("recording-capture")),
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if finishing {
                                    ui.spinner();
                                    ui.colored_label(
                                        widgets::text_color(ui, CYAN),
                                        "Finishing your take…",
                                    );
                                } else {
                                    let stop_button = ui.add(
                                        egui::Button::new(
                                            RichText::new("Stop recording")
                                                .font(widgets::heading(ui, 14.))
                                                .color(Color32::BLACK),
                                        )
                                        .min_size(transport_size)
                                        .fill(RED),
                                    );
                                    widgets::scroll_on_focus(&stop_button);
                                    stop = stop_button.clicked();
                                    stop_control = Some(stop_button.id);
                                    let pulse =
                                        0.55 + 0.45 * (ui.input(|i| i.time) * 4.0).sin() as f32;
                                    ui.label(RichText::new("⏺").color(RED.gamma_multiply(pulse)));
                                    ui.label(
                                        RichText::new(clock_time(elapsed))
                                            .color(widgets::text_color(ui, RED))
                                            .font(egui::FontId::monospace(if spacious {
                                                19.
                                            } else {
                                                13.
                                            })),
                                    );
                                }
                                ui.weak(format!("· {}", file_size(recorder.bytes())));
                            })
                        },
                    );
                    ui.add_space(6.0);
                    // The last six seconds, scrolling in from the right.
                    let color = if finishing { CYAN } else { RED };
                    if spacious {
                        recording_monitor(ui, &peaks, color);
                    } else {
                        widgets::waveform(ui, &peaks, Some(window), 64., color);
                    }
                    ui.add_space(6.0);
                    let level = peaks.iter().rev().take(5).fold(0.0f32, |m, &p| m.max(p));
                    let width = ui.available_width();
                    widgets::level_meter(ui, "Level", Some(level), &mut self.record_hold, width);
                    if !finishing
                        && peaks.len() >= 2 * PEAKS_PER_SECOND
                        && is_silent(&peaks[peaks.len() - 2 * PEAKS_PER_SECOND..])
                    {
                        ui.colored_label(
                            widgets::text_color(ui, AMBER),
                            match self.record_source {
                                Source::Microphone => "No sound from the microphone yet.",
                                Source::Computer => "Nothing is playing through this output yet.",
                            },
                        );
                    }
                } else if let Some(take) = &self.take {
                    widgets::waveform(
                        ui,
                        take.peaks(),
                        None,
                        if spacious { 136. } else { 56. },
                        widgets::text_color(ui, VIOLET),
                    );
                    if is_silent(take.peaks()) {
                        ui.colored_label(widgets::text_color(ui, AMBER), "This take is silent.");
                    }
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let label = ui.label("Name");
                        let name = ui
                            .add_enabled(
                                !saving,
                                egui::TextEdit::singleline(&mut self.record_name)
                                    .id(egui::Id::new("recording-name"))
                                    .desired_width(260.0),
                            )
                            .labelled_by(label.id);
                        take_controls.push(name.id);
                        widgets::scroll_on_focus(&name);
                        ui.weak(clock_time(take.duration()));
                    });
                    ui.scope_builder(
                        egui::UiBuilder::new().id(egui::Id::new("recording-actions")),
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.add_enabled_ui(!saving, |ui| {
                                    let fits = take.fits_soundboard();
                                    let add_button = ui
                                        .add_enabled(fits, egui::Button::new("Add to soundboard"));
                                    widgets::scroll_on_focus(&add_button);
                                    add = add_button.clicked();
                                    let save_button = ui.button("Save WAV…");
                                    widgets::scroll_on_focus(&save_button);
                                    save = save_button.clicked();
                                    let discard_button = ui.small_button("Discard take");
                                    widgets::scroll_on_focus(&discard_button);
                                    discard = discard_button.clicked();
                                    if discard && discard_button.has_focus() {
                                        discard_focus = Some(discard_button.id);
                                    }
                                    if !fits {
                                        ui.weak("Too long for a pad. Save the full WAV instead.");
                                    }
                                    take_controls.extend([
                                        add_button.id,
                                        save_button.id,
                                        discard_button.id,
                                    ]);
                                });
                                if saving {
                                    ui.spinner();
                                }
                            })
                        },
                    );
                } else {
                    ui.scope_builder(
                        egui::UiBuilder::new().id(egui::Id::new("recording-start")),
                        |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let record = ui.add(
                                    egui::Button::new(
                                        RichText::new("⏺  Record")
                                            .font(widgets::heading(ui, 14.))
                                            .color(Color32::BLACK),
                                    )
                                    .min_size(transport_size)
                                    .fill(RED),
                                );
                                widgets::scroll_on_focus(&record);
                                start = record.clicked();
                                record_button = Some(record);
                                ui.weak("Recording stays on this computer.");
                            })
                        },
                    );
                    if spacious {
                        ui.add_space(6.);
                        recording_monitor(ui, &[], RED);
                    }
                }
                ui.add_space(4.0);
                let mut label = egui::Label::new(
                    RichText::new(&self.record_status.0)
                        .color(widgets::text_color(ui, self.record_status.1)),
                )
                .truncate()
                .show_tooltip_when_elided(false);
                if saving || finishing {
                    label = label
                        .sense(egui::Sense::focusable_noninteractive())
                        .selectable(false);
                }
                let status = ui
                    .scope_builder(
                        egui::UiBuilder::new().id(egui::Id::new("recording-status")),
                        |ui| ui.add(label),
                    )
                    .inner
                    .on_hover_text(&self.record_status.0);
                widgets::scroll_on_focus(&status);
                ui.data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new("recording-controls"),
                        (std::mem::take(&mut take_controls), status.id),
                    );
                    // Track the rendered phase even if the writer finishes between frames.
                    data.insert_temp(
                        egui::Id::new("recording-capture-focus"),
                        (active, finishing, stop_control),
                    );
                });
            },
        );
        if let Some((owner, target)) = next_focus
            && ui.memory(|memory| memory.focused().is_none_or(|focused| focused == owner))
            && let Some(response) = target
                .and_then(|target| ui.ctx().read_response(target))
                .or_else(|| {
                    if target.is_none() {
                        record_button
                    } else {
                        None
                    }
                })
            && response.enabled()
            && response.sense.is_focusable()
        {
            widgets::finish_keyboard_activation(ui.ctx());
            response.request_focus();
            response.scroll_to_me(Some(egui::Align::Center));
        }
        if start {
            self.start_recording();
        }
        if stop {
            widgets::finish_keyboard_activation(ui.ctx());
            self.stop_recording();
        }
        if add || save {
            widgets::finish_keyboard_activation(ui.ctx());
        }
        if add {
            self.start_recording_save(
                RecordingDestination::Soundboard(self.record_name.clone()),
                ui.ctx(),
            );
        }
        if save {
            self.save_recording(ui.ctx());
        }
        if discard {
            if let Some(owner) = discard_focus
                && ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released())
            {
                widgets::finish_keyboard_activation(ui.ctx());
                ui.data_mut(|data| {
                    data.insert_temp(
                        egui::Id::new("recording-next-focus"),
                        (owner, None::<egui::Id>),
                    )
                });
                ui.ctx().request_repaint();
            }
            self.take = None;
            self.record_status = ("Take discarded".into(), MUTED);
        }
    }

    /// A pad's volume, hotkey, strip visibility, trim and removal.
    fn pad_menu(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        remove: &mut Option<(usize, bool)>,
        focus_volume: bool,
    ) {
        ui.set_width(320.0);
        let max_height = ui.ctx().content_rect().height()
            - egui::Frame::popup(ui.style()).total_margin().sum().y;
        // Areas remember their previous height. Allow newly loaded trim controls
        // to grow the menu, while auto-shrink keeps short menus compact.
        ScrollArea::vertical()
            .id_salt("pad-menu-scroll")
            .min_scrolled_height(max_height)
            .max_height(max_height)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                self.pad_menu_contents(ui, index, remove, focus_volume);
                let layout_id = ui.make_persistent_id("pad-menu-layout");
                let layout = (ui.min_size().round(), max_height.round());
                let reflowed = ui.data_mut(|data| {
                    let previous = data.get_temp::<(egui::Vec2, f32)>(layout_id);
                    data.insert_temp(layout_id, layout);
                    previous != Some(layout)
                });
                if let Some(focused) = ui
                    .memory(|memory| memory.focused())
                    .and_then(|id| ui.ctx().read_response(id))
                    && focused.layer_id == ui.layer_id()
                    && (focused.gained_focus() || (focused.has_focus() && reflowed))
                    && ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released())
                {
                    focused.scroll_to_me(Some(egui::Align::Center));
                }
            });
    }

    fn pad_menu_contents(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        remove: &mut Option<(usize, bool)>,
        focus_volume: bool,
    ) {
        let Some(pad) = self.settings.sounds.get(index).cloned() else {
            return;
        };
        ui.add(egui::Label::new(RichText::new(pad.display_name()).strong()).truncate());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let label = ui.label("Volume");
            let mut volume = pad.volume;
            let slider = volume_slider_up_to(ui, &mut volume, 5.0).labelled_by(label.id);
            if focus_volume {
                slider.request_focus();
            }
            if volume != pad.volume {
                self.set_pad_volume(index, volume);
            }
        });
        self.draw_pad_hotkey(ui, &pad);
        let mut starred = pad.starred;
        if menu_control(
            ui,
            "strip",
            egui::Checkbox::new(&mut starred, "Show on the strip"),
        )
        .changed()
        {
            self.toggle_star(index);
        }
        ui.separator();
        ui.scope_builder(
            egui::UiBuilder::new().id(ui.make_persistent_id("pad-trim")),
            |ui| self.trim_editor(ui, index),
        );
        self.draw_pad_loop(ui, index);
        self.draw_pad_page(ui, index);
        ui.separator();
        let remove_button = menu_control(ui, "remove", egui::Button::new("Remove from soundboard"));
        if remove_button.clicked() {
            let keyboard = remove_button.has_focus()
                && ui.input(|input| {
                    input.focused && !input.pointer.any_down() && !input.pointer.any_released()
                });
            *remove = Some((index, keyboard));
            ui.close();
        }
    }

    fn draw_pad_loop(&mut self, ui: &mut egui::Ui, index: usize) {
        let pad = &mut self.settings.sounds[index];
        if menu_control(ui, "loop", egui::Checkbox::new(&mut pad.looping, "Loop"))
            .on_hover_text("Repeat the selected audio until you press the pad or its hotkey again.")
            .changed()
        {
            if let Some(engine) = &self.engine {
                engine.set_sound_looping(clip_key(&pad.path), pad.looping);
            }
            self.touch();
        }
    }

    fn draw_pad_hotkey(&mut self, ui: &mut egui::Ui, pad: &Pad) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Hotkey");
            ui.monospace(pad.hotkey.as_deref().unwrap_or("none"));
            let set = ui
                .add_enabled(self.hotkeys.is_some(), egui::Button::new("Set…"))
                .on_hover_text("Plays this pad from any app")
                .on_disabled_hover_text(
                    "Global shortcuts are unavailable; restart OpenMic to retry",
                );
            if set.clicked() {
                widgets::finish_keyboard_activation(ui.ctx());
                self.start_capture(Binding::Pad(pad.path.clone()));
                ui.close();
            } else {
                super::shortcut_capture_opener(&set);
            }
        });
        if pad.hotkey.is_some() {
            let clear = menu_control(ui, "clear-shortcut", egui::Button::new("Clear"));
            if clear.clicked() {
                self.assign_hotkey(&Binding::Pad(pad.path.clone()), None);
                if clear.has_focus() {
                    let keyboard = ui
                        .input(|input| !input.pointer.any_down() && !input.pointer.any_released());
                    clear.surrender_focus();
                    if keyboard {
                        widgets::finish_keyboard_activation(ui.ctx());
                        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::Next));
                    }
                }
            }
        }
        if let Some(hotkeys) = &self.hotkeys {
            if let Some(shortcut) = &pad.hotkey
                && hotkeys.was_refused(shortcut, &super::Command::PlayPad(pad.path.clone()))
            {
                ui.colored_label(
                    widgets::text_color(ui, AMBER),
                    "This shortcut is unavailable. Choose another combination.",
                );
            }
        } else {
            ui.colored_label(
                widgets::text_color(ui, AMBER),
                "Global shortcuts are unavailable. Restart OpenMic to retry.",
            );
        }
    }

    /// A clip's full length in seconds, using decoded audio when available
    /// because container headers can be approximate.
    fn pad_length(&mut self, path: &Path) -> Option<f32> {
        if let Some(clip) = self.clip_cache.get(path) {
            return Some(clip.samples.len() as f32 / crate::dsp::SR as f32);
        }
        self.pad_durations.get(path)
    }

    fn toggle_star(&mut self, index: usize) {
        if let Some(pad) = self.settings.sounds.get_mut(index) {
            pad.starred = !pad.starred;
            self.touch();
        }
    }

    /// Move the pad at `from` to `to` (both board positions).
    fn move_pad(&mut self, from: usize, to: usize) {
        let pads = &mut self.settings.sounds;
        if from == to || from >= pads.len() || to >= pads.len() {
            return;
        }
        let pad = pads.remove(from);
        pads.insert(to, pad);
        self.touch();
    }

    /// Trim a pad: drag the start and end on its waveform, or type them.
    fn trim_editor(&mut self, ui: &mut egui::Ui, index: usize) {
        let Some(pad) = self.settings.sounds.get(index).cloned() else {
            return;
        };
        ui.set_min_width(300.0);
        ui.label(RichText::new("Trim").strong());
        let Some((length, peaks)) = self.trim_waveform(&pad.path, ui.ctx()) else {
            if let Some(error) = self.clip_errors.get(&pad.path) {
                ui.colored_label(widgets::text_color(ui, RED), short(error))
                    .on_hover_text(error);
                if menu_control(ui, "retry-waveform", egui::Button::new("Retry waveform")).clicked()
                {
                    self.clip_errors.remove(&pad.path);
                    ui.ctx().request_repaint();
                }
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading waveform…");
                });
            }
            return;
        };
        let (mut start, mut end) = (pad.start, pad.end.unwrap_or(length));
        let (mut start_changed, mut end_changed) = (false, false);
        let min_trim = MIN_TRIM.min(length);

        // Drag near either edge of the kept part to move it.
        let wave = widgets::waveform(ui, &peaks, None, 44.0, CYAN);
        let rect = wave.rect.shrink2(egui::vec2(4.0, 0.0));
        // Start and End provide keyboard editing; the waveform uses the pointer.
        let drag = ui.interact(
            wave.rect,
            ui.id().with(("trim", index)),
            egui::Sense::CLICK | egui::Sense::DRAG,
        );
        let time_at = |x: f32| ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * length;
        let x_of =
            |t: f32| rect.left() + t.clamp(0.0, length) / length.max(f32::EPSILON) * rect.width();
        if (drag.dragged_by(egui::PointerButton::Primary)
            || drag.drag_stopped_by(egui::PointerButton::Primary))
            && let Some(pos) = drag.interact_pointer_pos()
        {
            let t = time_at(pos.x);
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
            let grab_start = ui.memory_mut(|m| {
                let id = ui.id().with(("trim grab", index));
                if drag.drag_started() {
                    m.data.insert_temp(
                        id,
                        (origin.x - x_of(start)).abs() <= (origin.x - x_of(end)).abs(),
                    );
                }
                m.data.get_temp::<bool>(id).unwrap_or(true)
            });
            if grab_start {
                start = t.min((end.min(length) - min_trim).max(0.0));
                start_changed = true;
            } else {
                end = t.max((start + min_trim).min(length));
                end_changed = true;
            }
        }
        if drag.hovered() || drag.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        // Shade what's cut, and mark the edges.
        let painter = ui.painter_at(wave.rect);
        let shade = ui.visuals().extreme_bg_color.gamma_multiply(0.85);
        painter.rect_filled(
            egui::Rect::from_x_y_ranges(wave.rect.left()..=x_of(start), wave.rect.y_range()),
            0.0,
            shade,
        );
        painter.rect_filled(
            egui::Rect::from_x_y_ranges(x_of(end)..=wave.rect.right(), wave.rect.y_range()),
            0.0,
            shade,
        );
        for x in [x_of(start), x_of(end)] {
            painter.line_segment(
                [
                    egui::pos2(x, wave.rect.top()),
                    egui::pos2(x, wave.rect.bottom()),
                ],
                egui::Stroke::new(2.0, AMBER),
            );
        }
        if let Some(Ok(player)) = &self.trim_preview {
            let x = x_of(start + (end.min(length) - start) * player.progress());
            painter.vline(
                x,
                wave.rect.y_range(),
                egui::Stroke::new(2.0, ui.visuals().strong_text_color()),
            );
        }

        // DragValue also parses its displayed (rounded) number on blur. Ignore
        // that alone, but accept typed input and explicit accessibility edits
        // even when focus has just moved away from the field.
        let entered_text = number_text_edit(ui);
        let edited = |response: egui::Response, focus_before: Option<egui::Id>| {
            use egui::accesskit::Action;
            response.changed()
                && (!response.lost_focus()
                    || response.has_focus()
                    || response.dragged()
                    || response.ctx.input(|input| {
                        (entered_text
                            && focus_before == Some(response.id)
                            && input.key_pressed(egui::Key::Enter)
                            && !input.key_pressed(egui::Key::Tab))
                            || [Action::SetValue, Action::Increment, Action::Decrement]
                                .into_iter()
                                .any(|action| {
                                    input.has_accesskit_action_request(response.id, action)
                                })
                    }))
        };
        ui.horizontal(|ui| {
            let start_label = ui.label("Start");
            // A shorter source or a previously saved narrow trim must not be
            // rewritten just because the controls are drawn.
            let focus_before = ui.memory(|memory| memory.focused());
            start_changed |= edited(
                number_field(
                    ui,
                    egui::DragValue::new(&mut start)
                        .range(0.0..=(end.min(length) - min_trim).max(0.0))
                        .clamp_existing_to_range(false)
                        .speed(0.01)
                        .suffix(" s")
                        .max_decimals(3),
                )
                .labelled_by(start_label.id),
                focus_before,
            );
            let end_label = ui.label("End");
            let focus_before = ui.memory(|memory| memory.focused());
            end_changed |= edited(
                number_field(
                    ui,
                    egui::DragValue::new(&mut end)
                        .range((start + min_trim).min(length)..=length)
                        .clamp_existing_to_range(false)
                        .speed(0.01)
                        .suffix(" s")
                        .max_decimals(3),
                )
                .labelled_by(end_label.id),
                focus_before,
            );
            if (start > 0.0 || pad.end.is_some())
                && menu_control(ui, "reset-trim", egui::Button::new("Reset").small()).clicked()
            {
                (start, end) = (0.0, length);
                (start_changed, end_changed) = (true, true);
            }
        });
        start = if start_changed {
            start.clamp(0.0, (end.min(length) - min_trim).max(0.0))
        } else {
            pad.start
        };
        end = if end_changed {
            end.clamp((start + min_trim).min(length), length)
        } else {
            pad.end.unwrap_or(length)
        };
        if start > length || end > length {
            ui.add(
                egui::Label::new(
                    RichText::new("Saved trim extends past this clip. Adjust it or Reset.")
                        .color(widgets::text_color(ui, AMBER)),
                )
                .wrap(),
            );
        }
        let new_end = if end_changed {
            (end < length - 0.005).then_some(end)
        } else {
            pad.end
        };
        let new_start = if start_changed {
            if start < 0.005 { 0.0 } else { start }
        } else {
            pad.start
        };
        if (new_start - pad.start).abs() > 1e-4 || new_end != pad.end {
            let pad = &mut self.settings.sounds[index];
            pad.start = new_start;
            pad.end = new_end;
            self.touch();
            self.trim_preview = None;
        }
        if let Some(Ok(player)) = &self.trim_preview {
            if let Some(error) = player.take_error() {
                self.trim_preview = Some(Err(error));
            } else if player.finished() {
                self.trim_preview = None;
            }
        }
        let playing = matches!(self.trim_preview, Some(Ok(_)));
        ui.horizontal_wrapped(|ui| {
            let label = if playing {
                "Stop preview"
            } else {
                "Preview locally"
            };
            let preview = ui
                .add_enabled_ui(end.min(length) > start, |ui| {
                    menu_control(
                        ui,
                        "preview",
                        egui::Button::new(label)
                            .fill(CYAN.gamma_multiply(0.15))
                            .stroke(egui::Stroke::new(1.0, widgets::text_color(ui, CYAN))),
                    )
                })
                .inner
                .on_hover_text("Listen to this selection on your headphones or speakers");
            if preview.clicked() {
                self.toggle_trim_preview(index);
            }
            ui.weak(format!(
                "Plays {} of {}",
                clock_seconds((end.min(length) - start.min(length)).max(0.0)),
                clock_seconds(length)
            ));
        });
        if ui
            .add_enabled_ui(self.export.is_none() && end.min(length) > start, |ui| {
                menu_control(ui, "export", egui::Button::new("Export Sound…"))
            })
            .inner
            .on_hover_text("Save the trimmed selection as WAV at original volume")
            .clicked()
        {
            self.export_pad(index, ui.ctx());
            ui.close();
        }
        if let Some(Err(error)) = &self.trim_preview {
            ui.colored_label(widgets::text_color(ui, RED), format!("Preview: {error}"));
        }
    }

    fn export_pad(&mut self, index: usize, ctx: &egui::Context) {
        let pad = &self.settings.sounds[index];
        let Some(cached) = self.clip_cache.get(&pad.path) else {
            return;
        };
        let clip =
            crate::dsp::Clip::new(0, Arc::clone(&cached.samples), 1.).with_trim(pad.start, pad.end);
        let Some(path) = rfd::FileDialog::new()
            .add_filter("WAV audio", &["wav"])
            .set_file_name(format!(
                "{}-export.wav",
                record::safe_stem(&pad.display_name())
            ))
            .save_file()
        else {
            return;
        };
        let source = pad.path.clone();
        let ctx = ctx.clone();
        let (tx, rx) = crossbeam_channel::bounded(1);
        match std::thread::Builder::new()
            .name("export-pad".into())
            .spawn(move || {
                let result = record::export_pad(&path, &source, &clip)
                    .map(|_| format!("Exported {}", path.display()))
                    .map_err(|e| format!("Export failed: {e:#}"));
                let _ = tx.send(result);
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.export = Some(rx);
                self.sound_status = ("Exporting WAV…".into(), CYAN);
            }
            Err(e) => self.sound_status = (e.to_string(), RED),
        }
    }

    pub(super) fn poll_export(&mut self) {
        let Some(rx) = &self.export else { return };
        self.sound_status = match rx.try_recv() {
            Ok(Ok(s)) => (s, GREEN),
            Ok(Err(e)) => (e, RED),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => ("Export interrupted".into(), RED),
        };
        self.export = None;
    }

    /// Record a clip from the microphone or computer audio.
    pub(super) fn draw_record_page(&mut self, ui: &mut egui::Ui) {
        ui.weak("Record your microphone or what's playing on your computer, then save it or add it to your pads.");
        ui.add_space(8.0);
        self.draw_recording(ui);
    }

    pub(super) fn draw_sound_tab(&mut self, ui: &mut egui::Ui) {
        let page_top = ui.cursor().top();
        let viewport_h = ui.clip_rect().height();
        let focus_to_reveal = ui
            .data_mut(|data| {
                let id = egui::Id::new("soundboard-focus-reveal");
                let target = data.get_temp::<egui::Id>(id);
                data.remove::<egui::Id>(id);
                target
            })
            .filter(|target| {
                ui.memory(|memory| memory.has_focus(*target))
                    && ui.input(|input| {
                        input.focused
                            && !input.pointer.any_down()
                            && !input.pointer.any_released()
                            && !input.key_pressed(egui::Key::Tab)
                    })
            });
        let reveal = self.pad_to_reveal.take();
        let compact = ui.ctx().content_rect().height() < 480.;
        if !compact {
            ui.weak("Drop audio files to add clips. Click a pad to play, pause or resume.");
        }
        if let Some(import) = &self.clip_import {
            let mut cancel = false;
            let cancelling = import.cancel.load(Ordering::Relaxed);
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(if cancelling {
                    "Finishing cancellation…".into()
                } else {
                    format!(
                        "Adding clips · {} of {}",
                        import.total - import.files.len(),
                        import.total
                    )
                });
                let response = ui.add_enabled(
                    import.has_pending_files(),
                    egui::Button::new("Cancel import"),
                );
                widgets::scroll_on_focus(&response);
                cancel = response.clicked();
            });
            if let Some(path) = import.files.front() {
                let name = if cancelling {
                    format!("Next: {}", file_name(path))
                } else {
                    file_name(path)
                };
                ui.add(egui::Label::new(RichText::new(&name).weak()).truncate())
                    .on_hover_text(name);
            }
            if cancel {
                self.cancel_clip_import();
            }
        }
        if self.engine.is_none() && !self.settings.sounds.is_empty() {
            ui.add_space(6.0);
            ui.colored_label(
                widgets::text_color(ui, AMBER),
                if self.waiting_for_device {
                    "Waiting for your audio device before clips can play."
                } else {
                    "Use Start above to play clips."
                },
            );
        }
        if let Some(Binding::Pad(path)) = &self.capturing {
            let name = self
                .settings
                .sounds
                .iter()
                .find(|pad| &pad.path == path)
                .map_or_else(|| file_name(path), Pad::display_name);
            ui.add_space(6.0);
            ui.colored_label(
                widgets::text_color(ui, CYAN),
                format!(
                    "Press the hotkey for {name}, or Esc to cancel. {}",
                    self.hotkey_status.0
                ),
            );
        }
        if !compact {
            ui.add_space(6.0);
        }

        let playing: Vec<String> = self
            .settings
            .sounds
            .iter()
            .filter(|pad| self.playing.contains(&clip_key(&pad.path)))
            .map(Pad::display_name)
            .collect();
        let engine_running = self.engine.is_some();
        let loading = self.has_pending_playback();
        let waiting_for_device = self.waiting_for_device;
        let paused = self.pad_progress.len().saturating_sub(playing.len());
        let title = match playing.len() {
            0 if self.settings.sounds.is_empty() => "Add a clip to get started".to_owned(),
            0 if loading => "Loading audio…".to_owned(),
            0 if paused == 1 => "1 clip paused".to_owned(),
            0 if paused > 1 => format!("{paused} clips paused"),
            0 => "Choose a pad below".to_owned(),
            1 => playing[0].clone(),
            n => format!("{n} clips playing"),
        };
        let single = if self.playing.len() == 1 {
            self.pad_progress.get(&self.playing[0]).copied()
        } else if self.pad_progress.len() == 1 {
            self.pad_progress.values().next().copied()
        } else {
            None
        };
        // Header status changes must not replace focused playback controls.
        ui.scope_builder(
            egui::UiBuilder::new().id(egui::Id::new("soundboard-playback")),
            |ui| {
                let width_id = ui.id().with("width");
                let width = ui.available_width();
                let reflowed = ui.data_mut(|data| {
                    let previous = data.get_temp::<f32>(width_id);
                    data.insert_temp(width_id, width);
                    previous.is_some_and(|previous| previous != width)
                });
                widgets::card(
                    ui,
                    "PLAYBACK",
                    VIOLET,
                    |ui| {
                        if !playing.is_empty() {
                            widgets::badge(ui, "Playing", GREEN);
                        } else if loading {
                            widgets::badge(ui, "Loading", CYAN);
                        } else if paused > 0 {
                            widgets::badge(ui, "Paused", AMBER);
                        } else if engine_running {
                            widgets::badge(ui, "Ready", GREEN);
                        } else if waiting_for_device {
                            widgets::badge(ui, "Waiting for device", AMBER);
                        } else {
                            widgets::badge(ui, "OpenMic stopped", AMBER);
                        }
                    },
                    |ui| {
                        let stop = ui
                            .horizontal_wrapped(|ui| {
                                let wide = ui.available_width() >= 740.;
                                let title_width = if wide {
                                    ui.available_width() * 0.39
                                } else {
                                    (ui.available_width() - 116.).max(140.)
                                };
                                ui.vertical(|ui| {
                                    ui.set_width(title_width);
                                    ui.add(
                                        egui::Label::new(RichText::new(title).font(widgets::heading(ui,16.0)))
                                            .truncate(),
                                    );
                                    let (subtitle, subtitle_color) =
                                        if self.sound_status.0 != "Ready"
                                            && !self.sound_status.0.starts_with("Playing ·")
                                        {
                                            (
                                                self.sound_status.0.as_str(),
                                                widgets::text_color(ui, self.sound_status.1),
                                            )
                                        } else if self.settings.sounds.is_empty() {
                                            (
                                                "WAV, FLAC, OGG, MP3, and AIFF supported",
                                                ui.visuals().weak_text_color(),
                                            )
                                        } else if loading {
                                            (
                                                "Click a loading pad to cancel.",
                                                ui.visuals().weak_text_color(),
                                            )
                                        } else {
                                            (
                                                "Clips play through your processed output.",
                                                ui.visuals().weak_text_color(),
                                            )
                                        };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(subtitle).color(subtitle_color),
                                        )
                                        .truncate(),
                                    );
                                });
                                if wide {
                                    let width = (ui.available_width() - title_width - 146.).max(100.);
                                    draw_playback_progress(ui, width, single);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let mut stop=egui::Button::new("Stop clips");
                                        if wide {
                                            stop=stop.min_size(egui::vec2(108.,32.));
                                            if !self.pad_progress.is_empty() || loading {
                                                stop=stop.fill(RED.gamma_multiply(0.13)).stroke(egui::Stroke::new(1.,RED.gamma_multiply(0.55)));
                                            }
                                        }
                                        let response = ui.add_enabled(
                                            !self.pad_progress.is_empty() || loading,stop,
                                        ).on_hover_text("Stop all playing, paused and loading pads");
                                        if response.clicked() {
                                            self.stop_clips();
                                        }
                                        response
                                    },
                                )
                                .inner
                            })
                            .inner;
                        ui.add_space(4.0);
                        let (volume,hear_clips,local_volume,overlap,duck,matching) = ui
                            .horizontal_wrapped(|ui| {
                                ui.spacing_mut().slider_width = (ui.available_width()*0.21).clamp(90.,240.);
                                let label = ui.label("Clip volume");
                                let original = self.settings.sound_volume;
                                let response = volume_slider(ui, &mut self.settings.sound_volume)
                                    .labelled_by(label.id);
                                if self.settings.sound_volume != original {
                                    self.apply_live();
                                }
                                if ui.max_rect().width()<700. {ui.end_row();} else {ui.add_space(16.);}
                                let hear_clips = ui
                                    .checkbox(&mut self.settings.monitor_clips, "Hear soundboard")
                                    .on_hover_text("Play clips through the monitor output selected on the Voice page. Monitor volume also applies.");
                                if hear_clips.changed() {
                                    self.apply_live();
                                    self.sync_monitor();
                                }
                                let before=self.settings.clip_monitor_volume;
                                let local_volume=volume_slider(ui,&mut self.settings.clip_monitor_volume)
                                    .labelled_by(hear_clips.id)
                                    .on_hover_text("Only changes how loud soundboard clips are in your headphones. Others hear the same volume.");
                                if before!=self.settings.clip_monitor_volume {
                                    self.apply_live();
                                }
                                ui.add_space(8.0);
                                let overlap = ui
                                    .checkbox(&mut self.settings.overlap_clips, "Let clips overlap")
                                    .on_hover_text(
                                        "Play pads over each other instead of replacing the current clip",
                                    );
                                if overlap.changed() {
                                    self.touch();
                                }
                                let duck = ui
                                    .checkbox(&mut self.settings.duck_clips, "Lower clips while I talk")
                                    .on_hover_text(
                                        "Turn clips down to a quarter of their volume while your microphone picks up speech, then bring them back. Applies to your output and headphones.",
                                    );
                                if duck.changed() {
                                    self.apply_live();
                                }
                                let matching = ui
                                    .checkbox(&mut self.settings.match_clips, "Match clip volumes")
                                    .on_hover_text(
                                        "Even out quiet and loud clips. Pad volumes still apply on top.",
                                    );
                                if matching.changed() {
                                    self.apply_live();
                                }
                                (response,hear_clips,local_volume,overlap,duck,matching)
                            })
                            .inner;
                        for response in [&stop, &volume, &hear_clips, &local_volume, &overlap, &duck, &matching] {
                            if reflowed
                                && response.has_focus()
                                && ui.input(|input| {
                                    !input.pointer.any_down() && !input.pointer.any_released()
                                })
                            {
                                response.scroll_to_me(Some(egui::Align::Center));
                            } else {
                                widgets::scroll_on_focus(response);
                            }
                        }
                    },
                );
            },
        );

        ui.add_space(8.0);

        let sounds = self.settings.sounds.clone();
        let filtered = self.pad_view != PadView::All
            || !self.pad_filter.trim().is_empty()
            || self.showing_unassigned()
            || self.board_page().is_some();
        let mut add_header = None;
        let mut add_empty = None;
        let mut remove_index = None;
        let mut undo = false;
        let mut pad_scope = None;
        let mut trim_open = false;
        let mut large_pads = self.settings.large_pads;
        widgets::card(
            ui,
            "SOUND PADS",
            CYAN,
            |ui| {
                if !sounds.is_empty() {
                    let response = add_clips_button(ui, "Add clips");
                    widgets::scroll_on_focus(&response);
                    if focus_to_reveal == Some(response.id) {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    add_header = Some(response);
                    let size = ui
                        .checkbox(&mut large_pads, "Large pads")
                        .on_hover_text("Use a wider grid with larger play buttons");
                    widgets::scroll_on_focus(&size);

                    let count = sounds.len();
                    let unit = match (filtered, count) {
                        (true, _) => "total",
                        (_, 1) => "clip",
                        _ => "clips",
                    };
                    widgets::badge(ui, &format!("{count} {unit}"), CYAN);
                }
            },
            |ui| {
                let removed = self.removed_pads.back().map(|(_, pad)| pad.display_name());
                if !sounds.is_empty()
                    && let Some(name) = &removed
                {
                    ui.horizontal(|ui| {
                        undo = removal_undo_button(ui, name);
                        ui.weak("Ctrl+Z");
                        ui.add(egui::Label::new(name).truncate())
                            .on_hover_text(name);
                    });
                }
                self.draw_board_pages(ui);
                if sounds.is_empty() {
                    let remaining = (viewport_h - (ui.cursor().top() - page_top) - 20.0).max(150.0);
                    let empty_content_h = 112.0;
                    let pad_y = ((remaining - empty_content_h - 36.0) * 0.5).max(16.0);
                    egui::Frame::new()
                        .fill(CYAN.gamma_multiply(0.08))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add_space(pad_y);
                            ui.vertical_centered(|ui| {
                                if let Some(name) = &removed {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("Removed {name}"))
                                                .size(17.)
                                                .strong(),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(name);
                                    undo = removal_undo_button(ui, name);
                                } else {
                                    ui.label(RichText::new("No clips yet").size(17.0).strong());
                                    ui.weak("Drop audio files here, or choose a few below.");
                                }
                                ui.add_space(10.0);
                                let response = add_clips_button(ui, "Add your first clips");
                                widgets::scroll_on_focus(&response);
                                if focus_to_reveal == Some(response.id) {
                                    response.scroll_to_me(Some(egui::Align::Center));
                                }
                                add_empty = Some(response);
                                ui.add_space(6.0);
                                ui.weak("WAV, FLAC, OGG, MP3, and AIFF");
                            });
                            ui.add_space(pad_y);
                        });
                } else {
                    let to_first = self.draw_pad_filters(ui, focus_to_reveal);
                    if !compact {
                        ui.add_space(8.0);
                    }
                    let filter = self.pad_filter.trim().to_lowercase();
                    let shown: Vec<_> = sounds
                        .iter()
                        .enumerate()
                        .filter_map(|(i, pad)| self.pad_matches(pad, &filter).then_some(i))
                        .collect();
                    if shown.is_empty() {
                        ui.add_space(10.);
                        ui.horizontal_wrapped(|ui| {
                            let message = if !filter.is_empty() {
                                "No clips match this search."
                            } else if self.pad_view == PadView::Starred {
                                "Star a pad to put it on the floating strip."
                            } else if self.pad_view == PadView::Active {
                                "No clips are playing, paused or loading."
                            } else if self.showing_unassigned() {
                                "Every pad is on a page. Drop a pad onto Unassigned to take it off its page."
                            } else {
                                "This page is empty. Drop audio files here, or drag pads onto its name from All pads."
                            };
                            ui.weak(message);
                            let all = ui.button("Show all clips");
                            widgets::scroll_on_focus(&all);
                            if all.clicked() {
                                widgets::finish_keyboard_activation(ui.ctx());
                                self.clear_pad_filters();
                                self.show_board_page(None);
                                focus_soundboard_control(
                                    ui.ctx(),
                                    egui::Id::new("soundboard-search"),
                                );
                            }
                        });
                    }
                    let mut moved = None;
                    // The whole workspace scrolls as one surface. A second scroll
                    // area here traps wheel input at the first and last pad.
                    ui.scope(|ui| {
                            let gap = 8.0;
                            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                            // Keep a readable name beside the play and remove controls.
                            let min_width = if self.settings.large_pads {292.} else {205.};
                            let columns = ((ui.available_width() + gap) / (min_width + gap))
                                .floor()
                                .clamp(1.0, 6.0) as usize;
                            let width = (ui.available_width() - (columns - 1) as f32 * gap)
                                / columns as f32;
                            for (row_number, row) in shown.chunks(columns).enumerate() {
                                ui.horizontal(|ui| {
                                    pad_scope = Some(ui.id());
                                    for (column, &i) in row.iter().enumerate() {
                                        let pad = &sounds[i];
                                        let key = clip_key(&pad.path);
                                        let loaded = self.pad_progress.get(&key).copied();
                                        let length =
                                            loaded.map(|clip| clip.duration).or_else(|| {
                                                self.pad_length(&pad.path).map(|full| {
                                                    trimmed_length(full, pad.start, pad.end)
                                                })
                                            });
                                        let state = PadState {
                                            large: self.settings.large_pads,
                                            loading: self.clip_loading(&pad.path),
                                            error: self
                                                .clip_errors
                                                .get(&pad.path)
                                                .map(String::as_str),
                                            playing: self.playing.contains(&key),
                                            progress: loaded.map(|clip| clip.fraction),
                                            length,
                                            hotkey: pad.hotkey.as_deref(),
                                            starred: pad.starred,
                                            capturing: self.capturing
                                                == Some(Binding::Pad(pad.path.clone())),
                                            renaming: self
                                                .renaming_pad
                                                .as_ref()
                                                .is_some_and(|edit| edit.path == pad.path),
                                        };
                                        let PadControls { play, remove, star, name, edit, stop, pad_rect } =
                                            clip_pad(
                                                ui,
                                                i,
                                                pad,
                                                width,
                                                state,
                                                (row_number, column),
                                            );
                                        if focus_to_reveal.is_some_and(|target| {
                                            [&play, &remove, &star, &name, &edit].into_iter().chain(stop.iter())
                                                .any(|response| response.id == target)
                                        }) {
                                            ui.scroll_to_rect(pad_rect, None);
                                        }
                                        if reveal.as_deref() == Some(pad.path.as_path()) || (to_first && row_number == 0 && column == 0) {
                                            ui.scroll_to_rect(pad_rect, Some(egui::Align::Center));
                                            play.request_focus();
                                        }
                                        if let Some(stop) = &stop && stop.clicked() {
                                            self.stop_pad(&pad.path);
                                            if stop.has_focus() {
                                                widgets::finish_keyboard_activation(ui.ctx());
                                                let target = if self.pad_view == PadView::Active {
                                                    egui::Id::new("soundboard-search")
                                                } else { play.id };
                                                focus_soundboard_control(ui.ctx(),target);
                                            }
                                        } else if name.clicked() {
                                            self.begin_pad_rename(pad);
                                        } else if star.clicked() {
                                            self.toggle_star(i);
                                            if self.pad_view == PadView::Starred && star.has_focus() {
                                                widgets::finish_keyboard_activation(ui.ctx());
                                                focus_soundboard_control(ui.ctx(),egui::Id::new("soundboard-search"));
                                            }
                                        } else if play.clicked() {
                                            let stopping_loop = pad.looping && state.playing;
                                            self.toggle_clip(i, ui.ctx());
                                            if stopping_loop && play.has_focus() && self.pad_view == PadView::Active {
                                                widgets::finish_keyboard_activation(ui.ctx());
                                                focus_soundboard_control(ui.ctx(), egui::Id::new("soundboard-search"));
                                            }
                                        }
                                        if remove.clicked() {
                                            let keyboard = remove.has_focus()
                                                && ui.input(|input| {
                                                    input.focused
                                                        && !input.pointer.any_down()
                                                        && !input.pointer.any_released()
                                                });
                                            remove_index = Some((i, keyboard));
                                        }
                                        self.draw_pad_rename(ui, &pad.path, name.rect);
                                        // Drag a pad onto another to move it there.
                                        play.dnd_set_drag_payload(i);
                                        if let Some(from) = play.dnd_release_payload::<usize>() {
                                            moved = Some((*from, i));
                                        }
                                        let edit_was_open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&edit));
                                        egui::Popup::menu(&edit)
                                            .close_behavior(
                                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                            )
                                            .show(|ui| {
                                                trim_open = true;
                                                ui.set_width(320.0);
                                                let max_height = (ui.ctx().content_rect().height()
                                                    - egui::Frame::popup(ui.style()).total_margin().sum().y)
                                                    .max(1.0);
                                                ScrollArea::vertical()
                                                    .max_height(max_height)
                                                    .scroll_bar_visibility(
                                                        egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                                    )
                                                    .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(pad.display_name()).strong(),
                                                    );
                                                    ui.horizontal(|ui| {
                                                        let label = ui.label("Clip volume");
                                                        let mut volume = pad.volume;
                                                        let slider = volume_slider_up_to(ui, &mut volume, 5.0)
                                                            .labelled_by(label.id);
                                                        if edit.clicked() && ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released()) {
                                                            widgets::finish_keyboard_activation(ui.ctx());
                                                            slider.request_focus();
                                                        }
                                                        if volume != pad.volume {
                                                            self.set_pad_volume(i, volume);
                                                        }
                                                    });
                                                    self.draw_pad_loop(ui, i);
                                                    self.draw_pad_page(ui, i);
                                                    ui.weak(
                                                        "Drag the markers to keep part of the clip. Very loud peaks are turned down.",
                                                    );
                                                    ui.separator();
                                                    // Keep the controls below the waveform in place
                                                    // while the clip decodes in the background.
                                                    ui.scope(|ui| {
                                                        ui.set_min_height(108.);
                                                        self.trim_editor(ui, i);
                                                    });
                                                    ui.separator();
                                                    self.draw_pad_color(ui, i);
                                                    self.draw_pad_hotkey(ui, pad);
                                                    if let Some(focused) = ui.memory(|memory| memory.focused())
                                                        .and_then(|id| ui.ctx().read_response(id))
                                                        && focused.layer_id == ui.layer_id()
                                                        && focused.gained_focus()
                                                    {
                                                        focused.scroll_to_me(Some(egui::Align::Center));
                                                    }
                                                });
                                            });
                                        if edit_was_open && self.capturing.as_ref() == Some(&Binding::Pad(pad.path.clone()))
                                            && ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released()) {
                                            focus_soundboard_control(ui.ctx(),edit.id);
                                        }
                                        if edit_was_open
                                            && ui
                                                .input(|input| input.key_pressed(egui::Key::Escape))
                                        {
                                            edit.request_focus();
                                        }
                                        let menu_id = egui::Popup::default_response_id(&play);
                                        let origin_id = menu_id.with("keyboard-origin");
                                        let keyboard_owner = [&play, &remove, &star, &name, &edit]
                                            .into_iter().chain(stop.iter())
                                            .find(|response| response.has_focus())
                                            .filter(|_| {
                                                ui.input_mut(|input| {
                                                    input.consume_key(
                                                        egui::Modifiers::SHIFT,
                                                        egui::Key::F10,
                                                    )
                                                })
                                            });
                                        if let Some(owner) = keyboard_owner {
                                            // A fixed anchor keeps the menu beside the pad even
                                            // when the keyboard user has no pointer position.
                                            egui::Popup::open_id(ui.ctx(), menu_id);
                                            ui.data_mut(|data| {
                                                data.insert_temp(
                                                    origin_id,
                                                    (owner.id, play.interact_rect.left_bottom()),
                                                )
                                            });
                                        } else if play.secondary_clicked() {
                                            ui.data_mut(|data| {
                                                data.remove::<(egui::Id, egui::Pos2)>(origin_id)
                                            });
                                        }
                                        let mut popup = egui::Popup::context_menu(&play)
                                            .close_behavior(
                                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                            );
                                        if let Some((_, position)) = ui.data(|data| {
                                            data.get_temp::<(egui::Id, egui::Pos2)>(origin_id)
                                        }) {
                                            popup = popup.at_position(position);
                                        }
                                        let menu = popup.show(|ui| {
                                            trim_open = true;
                                            self.pad_menu(
                                                ui,
                                                i,
                                                &mut remove_index,
                                                keyboard_owner.is_some(),
                                            );
                                        });
                                        if !egui::Popup::is_id_open(ui.ctx(), menu_id) {
                                            let owner = ui.data_mut(|data| {
                                                let origin = data
                                                    .get_temp::<(egui::Id, egui::Pos2)>(origin_id);
                                                data.remove::<(egui::Id, egui::Pos2)>(origin_id);
                                                origin.map(|(owner, _)| owner)
                                            });
                                            if let Some(owner) = owner
                                                && menu.is_some()
                                            {
                                                if self.capturing.as_ref()
                                                    == Some(&Binding::Pad(pad.path.clone()))
                                                {
                                                    focus_soundboard_control(ui.ctx(), owner);
                                                } else if ui.input(|input| {
                                                    input.key_pressed(egui::Key::Escape)
                                                }) {
                                                    ui.memory_mut(|memory| {
                                                        memory.request_focus(owner)
                                                    });
                                                }
                                            }
                                        }
                                    }
                                });
                            }
                        });
                    if let Some((from, to)) = moved {
                        self.move_pad(from, to);
                    }
                }
            },
        );
        if large_pads != self.settings.large_pads {
            self.settings.large_pads = large_pads;
            self.touch();
        }
        let add = add_header.as_ref().or(add_empty.as_ref());
        if add.is_some_and(|response| response.clicked()) {
            self.add_sounds(ui.ctx());
        }
        if undo || self.removal_shortcut(ui.ctx()) {
            self.undo_pad_removal(ui.ctx());
        } else if let Some((index, keyboard)) = remove_index {
            self.remove_clip(index);
            if keyboard && let Some(scope) = pad_scope {
                let filter = self.pad_filter.trim().to_lowercase();
                let mut remaining = self
                    .settings
                    .sounds
                    .iter()
                    .enumerate()
                    .filter(|(_, pad)| self.pad_matches(pad, &filter));
                let next = remaining
                    .clone()
                    .find(|(i, _)| *i >= index)
                    .or_else(|| remaining.next_back());
                let target = next
                    .map(|(_, pad)| scope.with(("sound_play", &pad.path)))
                    .or_else(|| {
                        if self.settings.sounds.is_empty() {
                            add.map(|response| response.id)
                        } else {
                            Some(egui::Id::new("soundboard-search"))
                        }
                    });
                if let Some(target) = target {
                    focus_soundboard_control(ui.ctx(), target);
                }
            }
        }
        if !trim_open {
            self.close_trim_editor();
        }
    }
}

/// The live window is anchored at the right. Leave the trace empty until
/// recording starts so this cannot be mistaken for a microphone preview.
fn recording_monitor(ui: &mut egui::Ui, peaks: &[f32], color: Color32) {
    let (axis, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.), egui::Sense::hover());
    let wave = widgets::waveform(ui, peaks, Some(6 * PEAKS_PER_SECOND), 109., color).rect;
    let rect = axis.union(wave);
    let weak = ui.visuals().weak_text_color();
    let p = ui.painter_at(rect);
    p.rect_filled(
        egui::Rect::from_min_max(rect.min, wave.right_top() + egui::vec2(0., 7.)),
        6.,
        ui.visuals().extreme_bg_color,
    );
    for tick in 0..=24 {
        let x = rect.left() + 6. + (rect.width() - 12.) * tick as f32 / 24.;
        let whole = tick % 4 == 0;
        let y = rect.top() + if whole { 13. } else { 8. };
        p.vline(
            x,
            rect.top() + 3. ..=y,
            egui::Stroke::new(1., weak.gamma_multiply(0.54)),
        );
        if whole && (1..24).contains(&tick) {
            p.vline(
                x,
                wave.top()..=rect.bottom() - 6.,
                egui::Stroke::new(1., weak.gamma_multiply(0.13)),
            );
            p.text(
                egui::pos2(x, y + 4.),
                egui::Align2::CENTER_TOP,
                format!("−{} s", 6 - tick / 4),
                egui::FontId::monospace(10.5),
                weak,
            );
        }
    }
    p.text(
        rect.right_top() + egui::vec2(-9., 17.),
        egui::Align2::RIGHT_TOP,
        "Now",
        egui::FontId::monospace(10.5),
        weak,
    );
}

/// "12.4 MB" for a byte count.
fn file_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.2} GB", b as f64 / f64::from(1u32 << 30)),
        b => format!("{:.1} MB", b as f64 / f64::from(1u32 << 20)),
    }
}

/// Whether every block is below -60 dBFS.
fn is_silent(peaks: &[f32]) -> bool {
    peaks.iter().all(|&p| p < 1e-3)
}

/// The shortest a trimmed clip can be, seconds.
const MIN_TRIM: f32 = 0.05;

fn draw_playback_progress(ui: &mut egui::Ui, width: f32, clip: Option<crate::dsp::ClipProgress>) {
    // Reserve the same area when idle so the stop button stays in place.
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 36.), egui::Sense::hover());
    let Some(clip) = clip else { return };
    let fraction = clip.fraction.clamp(0., 1.);
    let painter = ui.painter();
    let ink = if clip.paused { AMBER } else { CYAN };
    let line = egui::Rect::from_min_size(
        rect.left_bottom() - egui::vec2(0., 9.),
        egui::vec2(rect.width(), 5.),
    );
    painter.rect_filled(line, 3., ui.visuals().extreme_bg_color);
    painter.rect_filled(
        egui::Rect::from_min_size(line.min, egui::vec2(line.width() * fraction, line.height())),
        3.,
        ink,
    );
    let font = egui::FontId::monospace(12.);
    painter.text(
        rect.left_top(),
        egui::Align2::LEFT_TOP,
        clock_seconds(clip.duration * fraction),
        font.clone(),
        widgets::text_color(ui, ink),
    );
    painter.text(
        rect.right_top(),
        egui::Align2::RIGHT_TOP,
        clock_seconds(clip.duration),
        font,
        ui.visuals().weak_text_color(),
    );
}

/// Show milliseconds for very short clips, seconds below ten, then minutes.
fn clock_seconds(seconds: f32) -> String {
    let seconds = seconds.max(0.0);
    if seconds > 0.0 && seconds < 0.001 {
        "<1 ms".into()
    } else if (0.001..0.1).contains(&seconds) {
        format!("{:.0} ms", seconds * 1000.0)
    } else if seconds < 10.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{}:{:02}", (seconds / 60.0) as u32, seconds as u32 % 60)
    }
}

/// How long a pad plays with its trim points.
fn trimmed_length(full: f32, start: f32, end: Option<f32>) -> f32 {
    (end.unwrap_or(full).min(full) - start.max(0.0)).max(0.0)
}

#[derive(Clone, Copy, Default)]
struct PadState<'a> {
    large: bool,
    loading: bool,
    error: Option<&'a str>,
    playing: bool,
    /// How far through the clip playback is, including while paused.
    progress: Option<f32>,
    /// How long the pad plays, seconds (after trimming).
    length: Option<f32>,
    hotkey: Option<&'a str>,
    /// Shown on the collapsed strip.
    starred: bool,
    /// Waiting for the user to press this pad's new hotkey.
    capturing: bool,
    renaming: bool,
}

fn removal_undo_button(ui: &mut egui::Ui, name: &str) -> bool {
    let undo = ui
        .button("Undo removal")
        .on_hover_text(format!("Restore {name} and its settings (Ctrl+Z)"));
    widgets::scroll_on_focus(&undo);
    undo.clicked()
}

fn pad_dropped_on_tab(ui: &egui::Ui, tab: &egui::Response) -> Option<usize> {
    if tab.dnd_hover_payload::<usize>().is_some() {
        ui.painter().rect_stroke(
            tab.rect.expand(2.),
            5.,
            egui::Stroke::new(2., CYAN),
            egui::StrokeKind::Inside,
        );
    }
    tab.dnd_release_payload::<usize>().map(|pad| *pad)
}

fn reserved_page_name(name: &str) -> bool {
    ["All pads", "Unassigned", "New page"]
        .iter()
        .any(|label| name.eq_ignore_ascii_case(label))
}

/// Distinguish previously saved pages that share a name with a built-in tab.
fn page_label(page: &BoardPage) -> String {
    if reserved_page_name(&page.name) {
        format!("{} (page)", page.name)
    } else {
        page.name.clone()
    }
}

/// Creating an existing page opens it. Renaming must not create a twin.
fn page_name_form(
    ui: &mut egui::Ui,
    name: &mut String,
    opening: bool,
    pages: &[BoardPage],
    renaming: Option<u32>,
) -> bool {
    let field = ui.add(
        egui::TextEdit::singleline(name)
            .id_salt("page-name")
            .hint_text("Page name")
            .desired_width(180.),
    );
    if opening {
        field.request_focus();
    }
    let name = name.trim();
    let reserved = reserved_page_name(name);
    let duplicate = renaming.is_some_and(|id| {
        pages
            .iter()
            .any(|p| p.id != id && p.name.eq_ignore_ascii_case(name))
    });
    if reserved || duplicate {
        ui.weak("That name is in use. Choose another.");
    }
    let named = !name.is_empty() && !reserved && !duplicate;
    let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    if enter && !named {
        field.request_focus();
    }
    let action = if renaming.is_some() {
        "Rename"
    } else {
        "Create"
    };
    let button = ui.add_enabled(named, egui::Button::new(action));
    button.clicked() || (named && enter)
}

/// Menu actions keep their IDs when preceding controls appear or disappear.
fn menu_control(ui: &mut egui::Ui, name: &str, widget: impl egui::Widget) -> egui::Response {
    ui.scope_builder(
        egui::UiBuilder::new().id(ui.make_persistent_id(("pad-menu", name))),
        |ui| ui.add(widget),
    )
    .inner
}

struct PadControls {
    play: egui::Response,
    remove: egui::Response,
    star: egui::Response,
    name: egui::Response,
    edit: egui::Response,
    stop: Option<egui::Response>,
    pad_rect: egui::Rect,
}

fn clip_pad(
    ui: &mut egui::Ui,
    index: usize,
    pad: &Pad,
    width: f32,
    state: PadState,
    position: (usize, usize),
) -> PadControls {
    let playing = state.playing;
    let paused = !playing && state.progress.is_some();
    let failed = state.error.is_some() && !state.loading && !playing && !paused;
    let action = if state.loading {
        "Cancel loading"
    } else if playing && pad.looping {
        "Stop loop"
    } else if playing {
        "Pause"
    } else if paused {
        "Resume"
    } else if failed {
        "Retry"
    } else {
        "Play"
    };
    let path = &pad.path;
    let name = pad.display_name();
    let format = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_uppercase())
        .unwrap_or_else(|| "AUDIO".into());
    let extra = if state.large { 24. } else { 0. };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 108.0 + extra), egui::Sense::hover());
    let body = egui::Rect::from_min_size(rect.min, egui::vec2(width, 76.0 + extra));
    let name_left = rect.left() + 44. + extra * 0.6;
    let play_rect =
        egui::Rect::from_min_max(body.min, egui::pos2(body.right() - 28.0, body.bottom()));
    let remove_rect =
        egui::Rect::from_min_max(egui::pos2(rect.right() - 28.0, rect.top()), body.max);
    let play_response = ui.interact(
        play_rect,
        ui.id().with(("sound_play", path)),
        egui::Sense::click_and_drag(),
    );
    let name_rect = egui::Rect::from_min_max(
        egui::pos2(name_left - 1., rect.top() + 16.0 + extra * 0.5),
        egui::pos2(play_rect.right() - 2.0, rect.top() + 40.0 + extra * 0.5),
    );
    let name_response = ui
        .interact(
            name_rect,
            ui.id().with(("sound_name", &pad.path)),
            if state.renaming {
                egui::Sense::hover()
            } else {
                egui::Sense::click()
            },
        )
        .on_hover_cursor(egui::CursorIcon::Text);
    name_response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("Rename {name}"),
        )
    });
    let active = playing || paused || state.loading;
    let star_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 8.0, body.bottom() + 2.0),
        egui::pos2(
            rect.right() - if active { 106. } else { 57. },
            rect.bottom() - 6.0,
        ),
    );
    let edit_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - 53.0, body.bottom() + 2.0),
        egui::pos2(rect.right() - 8.0, rect.bottom() - 6.0),
    );
    let star_response = ui
        .interact(
            star_rect,
            ui.id().with(("sound_star", path)),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    star_response.widget_info(|| {
        let label = if state.starred {
            format!("Remove {name} from the strip")
        } else {
            format!("Add {name} to the strip")
        };
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            state.starred,
            label,
        )
    });
    // Another pad is being dragged over this one: it will land here.
    let drop_here = play_response
        .dnd_hover_payload::<usize>()
        .is_some_and(|from| *from != index);
    let remove_response = ui.interact(
        remove_rect,
        ui.id().with(("sound_remove", path)),
        egui::Sense::click(),
    );
    let edit_response = ui.interact(
        edit_rect,
        ui.id().with(("sound_edit", path)),
        egui::Sense::click(),
    );
    let stop = active.then(|| {
        let area = edit_rect.translate(egui::vec2(-49., 0.));
        let response = ui
            .interact(
                area,
                ui.id().with(("sound_stop", path)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Stop just this pad and reset playback");
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                ui.is_enabled(),
                format!("Stop {name}"),
            )
        });
        response
    });
    edit_response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("Edit {name}"),
        )
    });
    play_response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("{action} {name}"),
        )
    });
    remove_response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            ui.is_enabled(),
            format!("Remove {name}"),
        )
    });

    let rename_response = state
        .renaming
        .then(|| ui.ctx().read_response(ui.id().with(("rename_pad", path))))
        .flatten();
    if let Some(response) = [
        &play_response,
        &remove_response,
        &star_response,
        &name_response,
        &edit_response,
    ]
    .into_iter()
    .chain(stop.iter())
    .chain(rename_response.iter())
    .find(|response| response.has_focus())
    {
        // Track the grid position and viewport height, so wheel scrolling
        // can move away from a focused pad without snapping back.
        let position_id = ui.make_persistent_id("focused-sound-pad-position");
        let position = (
            response.id,
            position.0,
            position.1,
            egui::vec2(width, ui.ctx().content_rect().height()),
        );
        let moved = ui.data_mut(|data| {
            let previous = data.get_temp::<(egui::Id, usize, usize, egui::Vec2)>(position_id);
            data.insert_temp(position_id, position);
            previous != Some(position)
        });
        let reveal_id = egui::Id::new("sound-pad-reveal-frames");
        let newly_focused = response.gained_focus();
        let remaining = ui.data_mut(|data| {
            let remaining = if newly_focused || moved {
                3u8
            } else {
                data.get_temp::<u8>(reveal_id).unwrap_or(0)
            };
            data.insert_temp(reveal_id, remaining.saturating_sub(1));
            remaining
        });
        let explicit_focus = ui
            .data(|data| data.get_temp::<egui::Id>(egui::Id::new("soundboard-explicit-focus")))
            == Some(response.id);
        let activation_held =
            ui.input(|input| input.key_down(egui::Key::Enter) || input.key_down(egui::Key::Space));
        if (if activation_held || explicit_focus {
            newly_focused || moved
        } else {
            remaining > 0
        }) && ui.input(|input| !input.pointer.any_down() && !input.pointer.any_released())
        {
            ui.scroll_to_rect(rect, None);
            ui.ctx().request_repaint();
        }
    }

    let visuals = ui.visuals();
    let tint = pad_color(pad.color);
    let accent = if state.loading {
        CYAN
    } else if playing {
        GREEN
    } else if paused {
        AMBER
    } else if failed {
        RED
    } else {
        tint
    };
    let base = visuals
        .widgets
        .inactive
        .weak_bg_fill
        .lerp_to_gamma(tint, 0.045);
    let fill = if playing || paused || state.loading || failed {
        base.lerp_to_gamma(accent, 0.12)
    } else if play_response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        base
    };
    let border = if drop_here {
        AMBER
    } else if playing
        || paused
        || state.loading
        || failed
        || play_response.hovered()
        || state.capturing
    {
        accent
    } else {
        visuals.widgets.noninteractive.bg_stroke.color
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        10.0,
        fill,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    if play_response.has_focus() {
        painter.rect_stroke(
            rect.expand(2.0),
            12.0,
            visuals.selection.stroke,
            egui::StrokeKind::Outside,
        );
    }

    let center = egui::pos2(rect.left() + 23.0 + extra * 0.3, body.center().y);
    let idle = !playing && !paused && !state.loading && !failed && !play_response.hovered();
    let disc = if idle && visuals.dark_mode {
        visuals.extreme_bg_color.lerp_to_gamma(tint, 0.16)
    } else {
        accent
    };
    painter.circle_filled(center, 15.0 + extra * 0.25, disc);
    let accent_line =
        egui::Rect::from_min_size(rect.min + egui::vec2(10., 5.), egui::vec2(30. + extra, 2.5));
    painter.rect_filled(accent_line, 2., tint);
    if state.loading || (playing && pad.looping) {
        painter.rect_filled(
            egui::Rect::from_center_size(center, egui::vec2(8.5, 8.5)),
            1.5,
            Color32::from_gray(18),
        );
    } else if playing {
        for dx in [-3.2, 3.2] {
            let bar =
                egui::Rect::from_center_size(center + egui::vec2(dx, 0.0), egui::vec2(2.6, 10.5));
            painter.rect_filled(bar, 1.0, Color32::from_gray(18));
        }
    } else {
        painter.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(center.x - 2.5, center.y - 5.2),
                egui::pos2(center.x + 6.0, center.y),
                egui::pos2(center.x - 2.5, center.y + 5.2),
            ],
            if idle && visuals.dark_mode {
                tint
            } else {
                Color32::from_gray(18)
            },
            egui::Stroke::NONE,
        ));
    }

    let text_area = egui::Rect::from_min_max(
        egui::pos2(name_left, rect.top() + 8.0),
        egui::pos2(rect.right() - 32.0, body.bottom() - 8.0),
    );
    let text_painter = painter.with_clip_rect(text_area);
    let paint_text = |text: String, y: f32, size: f32, color| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text,
            if size >= 14. {
                widgets::heading(ui, size)
            } else {
                egui::FontId::proportional(size)
            },
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_area.width());
        let galley = text_painter.layout_job(job);
        text_painter.galley(
            egui::pos2(text_area.left(), rect.top() + y - galley.size().y / 2.0),
            galley,
            color,
        );
    };
    if !state.renaming {
        if name_response.hovered() || name_response.has_focus() {
            painter.rect_filled(name_rect, 3.0, visuals.widgets.hovered.weak_bg_fill);
        }
        paint_text(
            name.clone(),
            30.0 + extra * 0.5,
            if state.large { 17. } else { 14. },
            if name_response.hovered() || name_response.has_focus() {
                widgets::text_color(ui, CYAN)
            } else {
                visuals.text_color()
            },
        );
    }
    let format = if pad.looping {
        format!("Loop · {format}")
    } else {
        format
    };
    let format = match state.length {
        Some(length) => format!("{format} · {}", clock_seconds(length)),
        None => format,
    };
    let (detail, detail_color) = if state.capturing {
        ("Press a hotkey…".to_owned(), CYAN)
    } else if state.loading {
        ("Loading…".to_owned(), CYAN)
    } else if drop_here {
        ("Move here".to_owned(), AMBER)
    } else if playing || paused {
        let (label, color) = if playing && pad.looping {
            ("Looping", GREEN)
        } else if playing {
            ("Playing", GREEN)
        } else {
            ("Paused", AMBER)
        };
        let detail = match state.length {
            Some(length) => format!("{label} · {}", clock_seconds(length)),
            None => label.to_owned(),
        };
        (detail, color)
    } else if failed {
        ("Failed".to_owned(), RED)
    } else if let Some(hotkey) = state.hotkey {
        (format!("{format} · {hotkey}"), visuals.weak_text_color())
    } else {
        (format, visuals.weak_text_color())
    };
    // Playback progress along the bottom of the pad.
    if let Some(progress) = state.progress {
        let track = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 10.0, body.bottom() - 6.0),
            egui::pos2(remove_rect.left() - 8.0, body.bottom() - 3.0),
        );
        painter.rect_filled(track, 1.5, accent.gamma_multiply(0.2));
        let done = egui::Rect::from_min_max(
            track.min,
            egui::pos2(
                track.left() + track.width() * progress.clamp(0.0, 1.0),
                track.bottom(),
            ),
        );
        painter.rect_filled(done, 1.5, accent);
    }
    paint_text(
        detail,
        55.0 + extra * 0.5,
        if state.large { 12.5 } else { 11. },
        widgets::text_color(ui, detail_color),
    );
    painter.line_segment(
        [
            egui::pos2(remove_rect.left(), rect.top() + 8.0),
            egui::pos2(remove_rect.left(), body.bottom() - 8.0),
        ],
        egui::Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color),
    );
    if remove_response.hovered() {
        painter.rect_filled(remove_rect.shrink(4.0), 6.0, RED.gamma_multiply(0.14));
    }
    if remove_response.has_focus() {
        painter.rect_stroke(
            remove_rect.shrink(3.0),
            6.0,
            visuals.selection.stroke,
            egui::StrokeKind::Outside,
        );
    }
    painter.text(
        remove_rect.center(),
        egui::Align2::CENTER_CENTER,
        "×",
        egui::FontId::proportional(18.0),
        if remove_response.hovered() {
            widgets::text_color(ui, RED)
        } else {
            visuals.weak_text_color()
        },
    );
    // A separate, labeled strip toggle below the playback hit target.
    let star_visuals = ui.style().interact(&star_response);
    let star_color = if state.starred {
        widgets::text_color(ui, AMBER)
    } else {
        star_visuals.text_color()
    };
    painter.rect(
        star_rect,
        4.0,
        if state.starred {
            visuals.extreme_bg_color
        } else {
            star_visuals.weak_bg_fill
        },
        if state.starred {
            egui::Stroke::NONE
        } else {
            star_visuals.bg_stroke
        },
        egui::StrokeKind::Inside,
    );
    if star_response.has_focus() {
        painter.rect_stroke(
            star_rect.expand(2.0),
            6.0,
            visuals.selection.stroke,
            egui::StrokeKind::Outside,
        );
    }
    painter.text(
        star_rect.center(),
        egui::Align2::CENTER_CENTER,
        if state.starred {
            "★ On strip"
        } else {
            "☆ Add to strip"
        },
        egui::FontId::proportional(11.0),
        star_color,
    );
    if let Some(stop) = &stop {
        let color = widgets::text_color(ui, RED);
        let bg = visuals
            .extreme_bg_color
            .lerp_to_gamma(RED, if stop.hovered() { 0.23 } else { 0.10 });
        painter.rect_filled(stop.rect, 4., bg);
        painter.text(
            stop.rect.center(),
            egui::Align2::CENTER_CENTER,
            "Stop",
            widgets::heading(ui, 11.5),
            color,
        );
        if stop.has_focus() {
            painter.rect_stroke(
                stop.rect.expand(2.),
                6.,
                visuals.selection.stroke,
                egui::StrokeKind::Outside,
            );
        }
    }
    let edit_visuals = ui.style().interact(&edit_response);
    painter.rect(
        edit_rect,
        4.0,
        edit_visuals.weak_bg_fill,
        edit_visuals.bg_stroke,
        egui::StrokeKind::Inside,
    );
    if edit_response.has_focus() {
        painter.rect_stroke(
            edit_rect.expand(2.0),
            6.0,
            visuals.selection.stroke,
            egui::StrokeKind::Outside,
        );
    }
    painter.text(
        edit_rect.center(),
        egui::Align2::CENTER_CENTER,
        "Edit",
        egui::FontId::proportional(11.0),
        edit_visuals.text_color(),
    );
    let edit_response = edit_response.on_hover_text("Edit volume, loop, trim, color and hotkey");
    let star_response = star_response.on_hover_text(if state.starred {
        "Remove this pad from the strip"
    } else {
        "Add this pad to the strip"
    });
    let mut hint = format!(
        "Click to {}, drag to reorder, right-click or press Shift+F10 for volume, hotkey and trim\n{}",
        action.to_lowercase(),
        path.display()
    );
    if let Some(error) = state.error {
        hint.push_str(&format!("\n\nCould not load this clip: {error}"));
    }
    let play_response = play_response.on_hover_text(hint);
    let remove_response = remove_response.on_hover_text(format!(
        "Remove {} from the soundboard. The file stays on disk.",
        file_name(path)
    ));
    let name_response = name_response.on_hover_text(format!("{name}\nClick to rename"));
    PadControls {
        play: play_response,
        remove: remove_response,
        star: star_response,
        name: name_response,
        edit: edit_response,
        stop,
        pad_rect: rect,
    }
}

#[cfg(test)]
mod tests;
