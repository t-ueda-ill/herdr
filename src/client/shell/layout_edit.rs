//! Editing the shown layout on screen: each part gets a header to drag it
//! by and a × to take it out, a bar adds views and undoes, and every change
//! is written to the user's layout file at once. The tree edit itself lives
//! in `screen_layout::edit`, shared with herdr-gpui.

use std::path::Path;

use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::screen_layout::edit::{self, Edit, EditFile, Side};
use crate::screen_layout::model::{Client, ViewRef};
use crate::screen_layout::resolve::Resolved;

use super::*;

/// The layout being edited, while the edit mode is on.
#[derive(Debug)]
pub(crate) struct LayoutEdit {
    pub(super) name: String,
    pub(super) file: EditFile,
    pub(super) held: Option<Held>,
    pub(super) pointer: Option<(u16, u16)>,
    pub(super) hits: EditHits,
}

/// What the pointer carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    /// A part of the layout, by its path, and the name it shows.
    Part { path: Vec<usize>, label: String },
    /// A view picked from the add list, to place with a click.
    New(String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct EditHits {
    pub(super) headers: Vec<(Rect, Vec<usize>, String)>,
    pub(super) closes: Vec<(Rect, Vec<usize>)>,
    /// The bar's whole row: drawn over the layout, so no drop lands there.
    pub(super) bar: Rect,
    pub(super) add: Rect,
    pub(super) undo: Rect,
    pub(super) done: Rect,
}

/// Which side of `rect` a drop at `point` takes: the nearest edge, or the
/// middle when the point is well inside.
pub(super) fn drop_side(rect: Rect, point: (u16, u16)) -> Side {
    let across = |at: u16, start: u16, length: u16| {
        (f32::from(at.saturating_sub(start)) + 0.5) / f32::from(length.max(1))
    };
    let x = across(point.0, rect.x, rect.width);
    let y = across(point.1, rect.y, rect.height);
    let edges = [
        (x, Side::Left),
        (1. - x, Side::Right),
        (y, Side::Top),
        (1. - y, Side::Bottom),
    ];
    let (distance, side) = edges
        .into_iter()
        .fold((f32::MAX, Side::Center), |best, edge| {
            if edge.0 < best.0 {
                edge
            } else {
                best
            }
        });
    // Why a third: the middle must be easy to hit, as must each edge.
    if distance > 0.3 {
        Side::Center
    } else {
        side
    }
}

/// The cells a drop on `side` of `rect` lights up.
pub(super) fn drop_zone(rect: Rect, side: Side) -> Rect {
    let third_w = (rect.width / 3).max(1);
    let third_h = (rect.height / 3).max(1);
    match side {
        Side::Left => Rect::new(rect.x, rect.y, third_w, rect.height),
        Side::Right => Rect::new(
            rect.right().saturating_sub(third_w),
            rect.y,
            third_w,
            rect.height,
        ),
        Side::Top => Rect::new(rect.x, rect.y, rect.width, third_h),
        Side::Bottom => Rect::new(
            rect.x,
            rect.bottom().saturating_sub(third_h),
            rect.width,
            third_h,
        ),
        Side::Center => Rect::new(rect.x + third_w, rect.y + third_h, third_w, third_h),
    }
}

/// Clears `rect` to blanks in `style`. Why not only the style: the view's
/// letters under a header or the bar would show through.
fn blank(buffer: &mut Buffer, rect: Rect, style: Style) {
    let rect = rect.intersection(buffer.area);
    for y in rect.top()..rect.bottom() {
        for x in rect.left()..rect.right() {
            buffer[(x, y)].reset();
            buffer[(x, y)].set_style(style);
        }
    }
}

/// The name a part's header shows.
fn label(view: &ViewRef) -> String {
    match view {
        ViewRef::Builtin(view) => view.name().replace('_', " "),
        ViewRef::Plugin { .. } => view.name(),
    }
}

impl ClientShellState {
    /// Starts editing the shown layout. A built-in or plugin layout is
    /// copied to the layouts folder first: only the user's files change.
    pub(super) fn begin_layout_edit(&mut self, outcome: &mut ClientShellInput) {
        let dir = crate::config::config_dir().join("layouts");
        self.begin_layout_edit_in(&dir, outcome);
    }

    pub(super) fn begin_layout_edit_in(&mut self, dir: &Path, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if !self.layout_store.is_file(self.chosen_layout_name()) {
            self.copy_layout_into(dir, outcome);
            if !self.layout_store.is_file(self.chosen_layout_name()) {
                return;
            }
        }
        let name = self.chosen_layout_name().to_string();
        let file = match EditFile::open(dir.join(format!("{name}.toml"))) {
            Ok(file) => file,
            Err(error) => {
                self.push_endpoint_notice(
                    ClientEndpointNoticeKind::Rejected,
                    format!("layout-edit:{name}"),
                    "Layout not edited",
                    error,
                );
                return;
            }
        };
        self.layout_overlay = None;
        self.layout_menu = None;
        self.chrome_drag = None;
        let surface_before = self.edit_surface();
        self.layout_edit = Some(LayoutEdit {
            name,
            file,
            held: None,
            pointer: None,
            hits: EditHits::default(),
        });
        self.resize_for_edit(surface_before, outcome);
        // Why read the file again: the edit's paths are its places, so the
        // layout drawn must be the one just read, not the last scan's.
        self.reread_edited(outcome);
    }

    pub(super) fn end_layout_edit(&mut self, outcome: &mut ClientShellInput) {
        let surface_before = self.edit_surface();
        self.layout_edit = None;
        outcome.repaint = true;
        self.resize_for_edit(surface_before, outcome);
    }

    fn edit_surface(&self) -> Option<Rect> {
        self.last_composed_size
            .map(|(cols, rows)| self.layout(cols, rows).pane_surface)
    }

    /// Resizes the panes when the edit's bar row came or went.
    fn resize_for_edit(&mut self, before: Option<Rect>, outcome: &mut ClientShellInput) {
        if self.edit_surface() != before {
            self.invalidate_pane_surface();
            outcome.resize = true;
        }
    }

    /// Makes `change` to the file and draws the result, or says why not.
    fn change_layout(&mut self, change: &Edit, outcome: &mut ClientShellInput) {
        self.edit_file(outcome, "Layout not changed", |file| file.change(change));
    }

    /// Puts back the text before our last change, while the file still
    /// holds what we wrote.
    pub(super) fn undo_layout_change(&mut self, outcome: &mut ClientShellInput) {
        if self
            .layout_edit
            .as_ref()
            .is_some_and(|edit| edit.file.can_undo())
        {
            self.edit_file(outcome, "Nothing to undo", EditFile::undo);
        }
    }

    fn edit_file(
        &mut self,
        outcome: &mut ClientShellInput,
        failed: &str,
        run: impl FnOnce(&mut EditFile) -> Result<(), String>,
    ) {
        outcome.repaint = true;
        let Some(edit) = self.layout_edit.as_mut() else {
            return;
        };
        // Why the hits and what is held go: they name parts by the places
        // drawn before this change, and the next frame may come before the
        // layout is drawn again.
        edit.hits = EditHits::default();
        edit.held = None;
        edit.pointer = None;
        match run(&mut edit.file) {
            Ok(()) => self.reread_edited(outcome),
            Err(error) => {
                let code = format!("layout-edit:{}", edit.name);
                self.push_endpoint_notice(ClientEndpointNoticeKind::Rejected, code, failed, error);
                // Why read again: a refusal can mean the file changed, and
                // the next drop must be made on the layout it holds now.
                self.reread_edited(outcome);
            }
        }
    }

    /// Reads the layouts folder again and draws the edited layout.
    fn reread_edited(&mut self, outcome: &mut ClientShellInput) {
        let Some(edit) = self.layout_edit.as_ref() else {
            return;
        };
        let Some(dir) = edit.file.file.parent().map(Path::to_path_buf) else {
            return;
        };
        let name = edit.name.clone();
        self.layout_store.reread(&name);
        let changed = self.layout_store.scan(&dir);
        if changed.contains(&name) {
            self.apply_layout(outcome);
        }
    }

    /// Opens the list of views to add, under the bar's button.
    fn open_add_list(&mut self) {
        let views = edit::addable_views(&self.layout_store, Client::Terminal);
        let at = self
            .layout_edit
            .as_ref()
            .map_or((0, 0), |edit| (edit.hits.add.x, edit.hits.add.y));
        self.layout_menu = Some(super::layout_mouse::LayoutMenu {
            offers: super::layout_mouse::LayoutMenuFor::AddView {
                labels: views.clone(),
                views,
            },
            x: at.0,
            y: at.1,
            highlighted: Some(0),
            scroll: 0,
            rows: Vec::new(),
        });
    }

    /// Holds `view` from the add list: a click on a part places it.
    pub(super) fn hold_new_view(&mut self, view: String) {
        if let Some(edit) = self.layout_edit.as_mut() {
            edit.held = Some(Held::New(view));
        }
    }

    /// The part under `point`, by its path and rectangle.
    fn part_at(&self, point: (u16, u16)) -> Option<(Vec<usize>, Rect)> {
        let cut = self.layout_hits.as_deref()?;
        let edit = self.layout_edit.as_ref()?;
        if super::contains(edit.hits.bar, point) {
            return None;
        }
        cut.slots
            .iter()
            .find(|slot| super::contains(slot.rect, point))
            .map(|slot| (slot.path.clone(), slot.rect))
    }

    /// Drops what is held at `point`.
    fn drop_held(&mut self, point: (u16, u16), outcome: &mut ClientShellInput) {
        let held = self.layout_edit.as_mut().and_then(|edit| edit.held.take());
        outcome.repaint = true;
        let (Some(held), Some((to, rect))) = (held, self.part_at(point)) else {
            return;
        };
        let side = drop_side(rect, point);
        let change = match held {
            Held::Part { path, .. } if path == to => return,
            Held::Part { path, .. } => Edit::Move {
                from: path,
                to,
                side,
            },
            Held::New(view) => Edit::Add { view, to, side },
        };
        self.change_layout(&change, outcome);
    }

    /// Presses in the edit mode. Every press is the edit's while it is on.
    pub(super) fn handle_layout_edit_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(edit) = self.layout_edit.as_mut() else {
            return false;
        };
        let point = (mouse.column, mouse.row);
        // Why the bar first: it is drawn over whatever lies on the last
        // row, a stack's tabs or a part a held view would be placed on.
        if super::contains(edit.hits.bar, point) {
            // Why let go of a dragged part here: held on, it would drop at
            // the next release elsewhere.
            if mouse.kind == MouseEventKind::Up(MouseButton::Left)
                && matches!(edit.held, Some(Held::Part { .. }))
            {
                edit.held = None;
            }
            edit.pointer = None;
            outcome.repaint = true;
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                let hits = edit.hits.clone();
                if super::contains(hits.done, point) {
                    self.end_layout_edit(outcome);
                } else if super::contains(hits.undo, point) {
                    self.undo_layout_change(outcome);
                } else if super::contains(hits.add, point) {
                    self.open_add_list();
                    outcome.repaint = true;
                }
            }
            return true;
        }
        // Why a stack's tabs still switch: the part behind a tab gets its
        // header only once shown.
        let on_tab = edit.held.is_none()
            && self.layout_hits.as_deref().is_some_and(|cut| {
                cut.strips
                    .iter()
                    .any(|strip| super::contains(strip.rect, point))
            });
        if on_tab {
            return false;
        }
        let Some(edit) = self.layout_edit.as_mut() else {
            return false;
        };
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let hits = edit.hits.clone();
                if matches!(edit.held, Some(Held::New(_))) {
                    self.drop_held(point, outcome);
                } else if let Some((_, at)) = hits
                    .closes
                    .iter()
                    .find(|(rect, _)| super::contains(*rect, point))
                {
                    self.change_layout(&Edit::Remove { at: at.clone() }, outcome);
                } else if let Some((_, path, label)) = hits
                    .headers
                    .iter()
                    .find(|(rect, _, _)| super::contains(*rect, point))
                {
                    edit.held = Some(Held::Part {
                        path: path.clone(),
                        label: label.clone(),
                    });
                    edit.pointer = Some(point);
                    outcome.repaint = true;
                }
            }
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Moved => {
                if edit.held.is_some() {
                    edit.pointer = Some(point);
                    outcome.repaint = true;
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if matches!(edit.held, Some(Held::Part { .. })) {
                    self.drop_held(point, outcome);
                }
            }
            _ => {}
        }
        true
    }

    /// Text and pastes while editing: the edit has no field to take them,
    /// and they must not reach the pane under it. Why `u` here too: some
    /// hosts send each key as text.
    pub(super) fn layout_edit_takes_text(
        &mut self,
        event: &crate::raw_input::RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        use crate::raw_input::RawInputEvent;
        if self.layout_edit.is_none() || self.overlay.is_some() || self.layout_menu.is_some() {
            return false;
        }
        match event {
            RawInputEvent::Text(text) => {
                if text.as_str() == "u" {
                    self.undo_layout_change(outcome);
                }
                true
            }
            RawInputEvent::Paste(_) => true,
            _ => false,
        }
    }

    /// Keys in the edit mode: Esc lets go of what is held, then ends the
    /// edit; u or ctrl+z undoes. Every other key is the edit's too.
    pub(super) fn handle_layout_edit_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(edit) = self.layout_edit.as_mut() else {
            return false;
        };
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        match code {
            KeyCode::Esc if edit.held.is_some() => {
                edit.held = None;
                outcome.repaint = true;
            }
            KeyCode::Esc | KeyCode::Enter => self.end_layout_edit(outcome),
            KeyCode::Char('u') if modifiers.is_empty() => self.undo_layout_change(outcome),
            KeyCode::Char('z') if modifiers == KeyModifiers::CONTROL => {
                self.undo_layout_change(outcome)
            }
            _ => {}
        }
        true
    }

    /// Draws the headers, the drop zone and the bar over the layout.
    pub(super) fn render_layout_edit(&mut self, buffer: &mut Buffer, cut: &Resolved) {
        let palette = self.config.palette.clone();
        let target = self
            .layout_edit
            .as_ref()
            .filter(|edit| edit.held.is_some())
            .and_then(|edit| edit.pointer)
            .and_then(|point| {
                cut.slots
                    .iter()
                    .find(|slot| super::contains(slot.rect, point))
                    .map(|slot| (slot.rect, point))
            });
        let Some(edit) = self.layout_edit.as_mut() else {
            return;
        };
        let area = buffer.area;
        let mut hits = EditHits::default();
        let header = Style::default()
            .fg(palette.accent_foreground())
            .bg(palette.accent)
            .add_modifier(Modifier::BOLD);
        for slot in &cut.slots {
            if slot.rect.width == 0 || slot.rect.height == 0 {
                continue;
            }
            let path = slot.path.clone();
            let rect = Rect::new(slot.rect.x, slot.rect.y, slot.rect.width, 1);
            blank(buffer, rect, header);
            let name = label(&slot.view);
            super::render::put_text(
                buffer,
                rect.x,
                rect.y,
                rect.width,
                &format!(" ⠿ {name}"),
                header,
            );
            let close_width = 3.min(rect.width);
            let close = Rect::new(rect.right() - close_width, rect.y, close_width, 1);
            super::render::put_text(buffer, close.x, close.y, close.width, " × ", header);
            hits.closes.push((close, path.clone()));
            hits.headers.push((rect, path, name));
        }
        if let Some((rect, point)) = target {
            let zone = drop_zone(rect, drop_side(rect, point)).intersection(area);
            buffer.set_style(zone, Style::default().add_modifier(Modifier::REVERSED));
        }
        if let (Some(held), Some(point)) = (&edit.held, edit.pointer) {
            let text = match held {
                Held::Part { label, .. } => format!(" ⠿ {label} "),
                Held::New(view) => format!(" + {view} "),
            };
            // Why moved left at the edge: the name must show whole.
            let width = super::render::display_width(&text).min(area.width);
            let x = point.0.min(area.right().saturating_sub(width));
            let rect = Rect::new(x, point.1, width, 1).intersection(area);
            blank(buffer, rect, header);
            super::render::put_text(buffer, rect.x, rect.y, rect.width, &text, header);
        }
        if area.height > 0 {
            let bar = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            hits.bar = bar;
            let base = Style::default().fg(palette.text).bg(palette.surface0);
            blank(buffer, bar, base);
            super::render::put_text(
                buffer,
                bar.x,
                bar.y,
                bar.width,
                &format!(" ✎ {}", edit.name),
                base,
            );
            let buttons = [" + add ", " ↶ undo ", " ✓ done "];
            let mut x = bar.right();
            let mut rects = [Rect::default(); 3];
            for (index, text) in buttons.iter().enumerate().rev() {
                let width = super::render::display_width(text);
                x = x.saturating_sub(width + 1);
                rects[index] = Rect::new(x, bar.y, width, 1);
                let style = if index == 2 {
                    header
                } else {
                    base.add_modifier(Modifier::BOLD)
                };
                super::render::put_text(buffer, x, bar.y, width, text, style);
            }
            [hits.add, hits.undo, hits.done] = rects;
        }
        edit.hits = hits;
    }

    /// Ends the edit when the edited layout is not what is drawn: another
    /// was chosen, or the file broke and the shell's own arrangement is
    /// drawn. Why end it: its keys and presses would go on being taken
    /// with nothing on screen to show for them.
    pub(super) fn keep_layout_edit_on_shown(&mut self) {
        let Some(edit) = self.layout_edit.as_ref() else {
            return;
        };
        let drawn = self
            .screen_layout
            .as_ref()
            .is_some_and(|shown| shown.name == edit.name);
        if edit.name != self.chosen_layout_name() || !drawn {
            self.layout_edit = None;
        }
    }
}

#[cfg(test)]
mod tests;
