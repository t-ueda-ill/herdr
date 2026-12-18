//! Presses and keys on a layout's own parts: stack tabs, boundaries, plugin
//! views, a plugin item's menu, and the open overlay.

use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};

use crate::api::schema::{
    Method, PluginViewContent, PluginViewItem, PluginViewMenuEntry, PluginViewMoveTarget,
    PluginViewSelectParams,
};
use crate::screen_layout::model::{Axis, Command, ViewRef};
use crate::screen_layout::resolve::Resolved;

use super::layout_views::{ViewHit, ViewTarget};
use super::render::menu_widget::{self, MenuClick, MenuItem};
use super::*;

/// What a layout menu offers.
#[derive(Debug)]
pub(crate) enum LayoutMenuFor {
    /// A plugin item's menu: the view's actions for one item.
    Item {
        view: String,
        item_id: String,
        revision: u64,
        entries: Vec<PluginViewMenuEntry>,
    },
    /// The layouts to draw, the shown one marked, then a copy of it and
    /// its edit.
    Layouts {
        names: Vec<String>,
        labels: Vec<String>,
    },
    /// The views the edit mode can add.
    AddView {
        views: Vec<String>,
        labels: Vec<String>,
    },
}

#[derive(Debug)]
pub(crate) struct LayoutMenu {
    pub(super) offers: LayoutMenuFor,
    pub(super) x: u16,
    pub(super) y: u16,
    pub(super) highlighted: Option<usize>,
    pub(super) scroll: usize,
    pub(super) rows: Vec<(Rect, usize)>,
}

impl LayoutMenu {
    pub(super) fn items(&self) -> Vec<MenuItem<'_>> {
        match &self.offers {
            LayoutMenuFor::Item { entries, .. } => entries
                .iter()
                .map(|entry| MenuItem::new(entry.title.as_str()))
                .collect(),
            LayoutMenuFor::Layouts { labels, .. } | LayoutMenuFor::AddView { labels, .. } => {
                labels.iter().map(|label| MenuItem::new(label)).collect()
            }
        }
    }
}

/// Where an item dropped on `target` lands: into it when it is a group of
/// a tree, else just before it, as in the window. Why `collapsed` makes a
/// group: an empty group has no children to tell it from an item.
fn drop_target(content: Option<&PluginViewContent>, target: String) -> PluginViewMoveTarget {
    fn find<'a>(items: &'a [PluginViewItem], id: &str) -> Option<&'a PluginViewItem> {
        items.iter().find_map(|item| {
            (item.id == id)
                .then_some(item)
                .or_else(|| find(&item.children, id))
        })
    }
    let group = match content {
        Some(PluginViewContent::Tree { items }) => find(items, &target)
            .is_some_and(|item| !item.children.is_empty() || item.collapsed.is_some()),
        // Why the column as the parent: a board card moves between
        // columns, and the plugin needs to know which.
        Some(board @ PluginViewContent::Board { .. }) => {
            return PluginViewMoveTarget {
                parent_id: board.column_of(&target).map(str::to_string),
                before_id: Some(target),
            };
        }
        _ => false,
    };
    if group {
        PluginViewMoveTarget {
            parent_id: Some(target),
            before_id: None,
        }
    } else {
        PluginViewMoveTarget {
            parent_id: None,
            before_id: Some(target),
        }
    }
}

/// The open overlay's panel: its outermost frame.
fn overlay_panel(cut: &Resolved) -> Option<Rect> {
    cut.frames.first().map(|frame| frame.rect)
}

impl ClientShellState {
    /// Handles a mouse event on the layout's parts. Returns whether it was
    /// theirs.
    pub(super) fn handle_layout_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let point = (mouse.column, mouse.row);
        // Why before the layout check: the layouts list opens from the
        // built-in layout too.
        if self.layout_menu.is_some() {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                let rows = self
                    .layout_menu
                    .as_ref()
                    .map(|menu| menu.rows.clone())
                    .unwrap_or_default();
                if let MenuClick::Activate(index) = menu_widget::menu_click(&rows, point, |_| true)
                {
                    self.run_layout_menu_entry(index, outcome);
                }
                self.layout_menu = None;
                outcome.repaint = true;
            } else if let (Some(menu), MouseEventKind::ScrollUp | MouseEventKind::ScrollDown) =
                (self.layout_menu.as_mut(), mouse.kind)
            {
                let (scroll, highlighted) = menu_widget::wheel_window(
                    mouse.kind == MouseEventKind::ScrollUp,
                    menu.scroll,
                    menu.highlighted,
                    menu.rows.len(),
                    menu.items().len(),
                );
                menu.scroll = scroll;
                menu.highlighted = highlighted;
                outcome.repaint = true;
            }
            return true;
        }
        if self.handle_layout_edit_mouse(mouse, outcome) {
            return true;
        }
        if self.screen_layout.is_none() {
            return false;
        }
        if let Some(drag) = self.handle_layout_drag(mouse, outcome) {
            return drag;
        }
        let overlay = self.layout_overlay_hits.clone();
        if let Some(cut) = overlay.as_deref() {
            let inside = overlay_panel(cut).is_some_and(|panel| super::contains(panel, point));
            if !inside {
                if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                    self.layout_overlay = None;
                    outcome.repaint = true;
                }
                // Why swallowed: the overlay is modal, as a panel over the
                // window is.
                return true;
            }
            self.handle_cut_mouse(cut, mouse, outcome);
            return true;
        }
        let Some(cut) = self.layout_hits.clone() else {
            return false;
        };
        self.handle_cut_mouse(&cut, mouse, outcome)
    }

    fn handle_cut_mouse(
        &mut self,
        cut: &Resolved,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let point = (mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                for strip in &cut.strips {
                    let Some(tab) = strip
                        .tabs
                        .iter()
                        .find(|tab| super::contains(tab.rect, point))
                    else {
                        continue;
                    };
                    // Why the shown tab folds: an icon strip is how a side
                    // panel is put away, as in the window.
                    if strip.collapsible && !strip.folded && tab.child == strip.active {
                        self.run_layout_command(&Command::Collapse(strip.stack.clone()), outcome);
                    } else {
                        self.show_layout_stack_child(&strip.stack, &tab.child, outcome);
                    }
                    return true;
                }
                if let Some(divider) = cut
                    .dividers
                    .iter()
                    .find(|divider| super::contains(divider.rect, point))
                {
                    self.chrome_drag = Some(ClientChromeDrag::LayoutDivider(divider.clone()));
                    return true;
                }
                let Some(hit) = self.view_hit_at(point) else {
                    return false;
                };
                match hit.target {
                    ViewTarget::FirstColumn(first) => {
                        let ui = self.layout_view_uis.entry(hit.view).or_default();
                        ui.first_column = first;
                        ui.reveal = false;
                        outcome.repaint = true;
                    }
                    // Why taken: a press between cards must not reach what
                    // lies under the view.
                    ViewTarget::Column(_) | ViewTarget::StackedColumn { .. } => {}
                    ViewTarget::StackScroll(scroll) => {
                        let ui = self.layout_view_uis.entry(hit.view).or_default();
                        ui.scroll = scroll;
                        ui.reveal = false;
                        outcome.repaint = true;
                    }
                    ViewTarget::Fold(id) => {
                        let ui = self.layout_view_uis.entry(hit.view).or_default();
                        if !ui.toggled.remove(&id) {
                            ui.toggled.insert(id);
                        }
                        outcome.repaint = true;
                    }
                    ViewTarget::Item { id, index } => {
                        self.layout_view_uis
                            .entry(hit.view.clone())
                            .or_default()
                            .highlighted = Some(index);
                        let movable = self
                            .layout_plugins
                            .cache
                            .view(&hit.view)
                            .filter(|view| view.movable)
                            .map(|view| view.revision);
                        if let Some(revision) = movable {
                            // Why wait for the release: it may be a drop.
                            self.chrome_drag = Some(ClientChromeDrag::LayoutItem {
                                view: hit.view,
                                item_id: id,
                                revision,
                            });
                        } else {
                            self.choose_plugin_item(&hit.view, &id, None, outcome);
                        }
                        outcome.repaint = true;
                    }
                }
                true
            }
            MouseEventKind::Down(MouseButton::Right) => {
                let Some(ViewHit {
                    view,
                    target: ViewTarget::Item { id, .. },
                    ..
                }) = self.view_hit_at(point)
                else {
                    // Why only plugin slots: the built-in parts keep their
                    // own menus and the terminals' right-click.
                    return cut.slots.iter().any(|slot| {
                        matches!(slot.view, ViewRef::Plugin { .. })
                            && super::contains(slot.rect, point)
                    });
                };
                let Some(held) = self.layout_plugins.cache.view(&view) else {
                    return true;
                };
                if !held.menu.is_empty() {
                    self.layout_menu = Some(LayoutMenu {
                        offers: LayoutMenuFor::Item {
                            view,
                            item_id: id,
                            revision: held.revision,
                            entries: held.menu.clone(),
                        },
                        x: mouse.column,
                        y: mouse.row,
                        highlighted: None,
                        scroll: 0,
                        rows: Vec::new(),
                    });
                    outcome.repaint = true;
                }
                true
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let Some(slot) = cut.slots.iter().find(|slot| {
                    matches!(
                        slot.view,
                        crate::screen_layout::model::ViewRef::Plugin { .. }
                    ) && super::contains(slot.rect, point)
                }) else {
                    return false;
                };
                let name = slot.view.name();
                let up = mouse.kind == MouseEventKind::ScrollUp;
                // Why by column: each board column scrolls on its own, one
                // card a step, unless they are stacked and scroll as one.
                // Why the last: an overlay draws over the slots, and may
                // show the same board arranged the other way.
                let over = self
                    .layout_view_hits
                    .iter()
                    .rev()
                    .filter(|hit| hit.view == name && super::contains(hit.rect, point))
                    .find_map(|hit| match &hit.target {
                        target @ (ViewTarget::Column(_) | ViewTarget::StackedColumn { .. }) => {
                            Some(target.clone())
                        }
                        _ => None,
                    });
                let ui = self.layout_view_uis.entry(name).or_default();
                let scroll = match over {
                    Some(ViewTarget::Column(id)) => Some(ui.column_scroll.entry(id).or_default()),
                    Some(ViewTarget::StackedColumn { from, .. }) => {
                        // Why from where it draws: the wheel may have gone
                        // on past the end, and one step up must move.
                        if up {
                            ui.scroll = ui.scroll.min(from);
                        }
                        Some(&mut ui.scroll)
                    }
                    _ => None,
                };
                if let Some(scroll) = scroll {
                    ui.reveal = false;
                    *scroll = if up {
                        scroll.saturating_sub(1)
                    } else {
                        scroll.saturating_add(1)
                    };
                    outcome.repaint = true;
                    return true;
                }
                ui.scroll = if mouse.kind == MouseEventKind::ScrollUp {
                    ui.scroll.saturating_sub(3)
                } else {
                    ui.scroll.saturating_add(3)
                };
                outcome.repaint = true;
                true
            }
            _ => false,
        }
    }

    /// Moves a held boundary or drops a held item. `None` when nothing is
    /// held.
    fn handle_layout_drag(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) -> Option<bool> {
        match (&self.chrome_drag, mouse.kind) {
            (
                Some(ClientChromeDrag::LayoutDivider(divider)),
                MouseEventKind::Drag(MouseButton::Left),
            ) => {
                let at = match divider.axis {
                    Axis::Row => mouse.column,
                    Axis::Column => mouse.row,
                };
                let cells = divider.dragged_to(at);
                let child = divider.child.clone();
                let held = divider.held.clone();
                let terminals = |state: &Self| {
                    state
                        .last_composed_size
                        .map(|(cols, rows)| state.layout(cols, rows).pane_surface)
                };
                let before = terminals(self);
                if self.screen_layout.as_mut().is_some_and(|shown| {
                    let moved = shown.choices.drag(&child, cells);
                    if moved {
                        for (still, cells) in &held {
                            shown.choices.drag(still, *cells);
                        }
                    }
                    moved
                }) {
                    // Why only a repaint: a boundary away from the terminals,
                    // such as one in an overlay, leaves them their size,
                    // and a resize would only blank them for a frame.
                    if terminals(self) == before {
                        outcome.repaint = true;
                    } else {
                        self.layout_changed_regions(outcome);
                    }
                }
                Some(true)
            }
            (
                Some(ClientChromeDrag::LayoutItem {
                    view,
                    item_id,
                    revision,
                }),
                MouseEventKind::Up(MouseButton::Left),
            ) => {
                let (view, item_id, revision) = (view.clone(), item_id.clone(), *revision);
                self.chrome_drag = None;
                // Why dropped: the view changed under the held item, and
                // its id may name another item now.
                if self
                    .layout_plugins
                    .cache
                    .view(&view)
                    .is_none_or(|held| held.revision != revision)
                {
                    outcome.repaint = true;
                    return Some(true);
                }
                let dropped_on = self
                    .view_hit_at((mouse.column, mouse.row))
                    .filter(|hit| hit.view == view)
                    .and_then(|hit| match hit.target {
                        ViewTarget::Item { id, .. } => Some(id),
                        ViewTarget::Column(column)
                        | ViewTarget::StackedColumn { id: column, .. } => {
                            let move_to = PluginViewMoveTarget {
                                parent_id: Some(column),
                                before_id: None,
                            };
                            self.choose_plugin_item(&view, &item_id, Some(move_to), outcome);
                            None
                        }
                        ViewTarget::Fold(_)
                        | ViewTarget::FirstColumn(_)
                        | ViewTarget::StackScroll(_) => None,
                    });
                match dropped_on {
                    Some(target) if target != item_id => {
                        let content = self
                            .layout_plugins
                            .cache
                            .view(&view)
                            .and_then(|held| held.content.as_ref());
                        let move_to = drop_target(content, target);
                        self.choose_plugin_item(&view, &item_id, Some(move_to), outcome);
                    }
                    Some(_) => self.choose_plugin_item(&view, &item_id, None, outcome),
                    None => {}
                }
                Some(true)
            }
            (Some(ClientChromeDrag::LayoutDivider(_)), MouseEventKind::Up(MouseButton::Left)) => {
                let Some(ClientChromeDrag::LayoutDivider(divider)) = self.chrome_drag.take() else {
                    return Some(true);
                };
                // Why on release and not on every step: a drag moves
                // through many sizes, and only the last is the user's.
                if let Some(shown) = self.screen_layout.as_ref() {
                    let name = shown.name.clone();
                    let known = self.layout_sizes.entry(name.clone()).or_default();
                    let mut held: std::collections::BTreeMap<String, (Option<u16>, u16)> = shown
                        .choices
                        .dragged_sizes()
                        .into_iter()
                        .filter(|(child, cells)| known.get(child) != Some(cells))
                        .map(|(child, cells)| {
                            let before = known.get(&child).copied();
                            (child, (before, cells))
                        })
                        .collect();
                    let dragged = held
                        .remove_entry(&divider.child)
                        .map(|(child, (_, cells))| (child, cells));
                    if dragged.is_some() || !held.is_empty() {
                        known.extend(
                            held.iter()
                                .map(|(child, (_, cells))| (child.clone(), *cells)),
                        );
                        known.extend(dragged.clone());
                        self.persist_layout_sizes(&name, dragged, held, outcome);
                    }
                }
                Some(true)
            }
            (Some(ClientChromeDrag::LayoutItem { view, .. }), MouseEventKind::Drag(_)) => {
                // Why page on the marks: a narrow board shows one column,
                // and a stacked one the first few; a held card must still
                // reach the others.
                let view = view.clone();
                let target = self
                    .view_hit_at((mouse.column, mouse.row))
                    .filter(|hit| hit.view == view)
                    .map(|hit| hit.target);
                let ui = self.layout_view_uis.entry(view).or_default();
                let (place, to) = match target {
                    Some(ViewTarget::FirstColumn(first)) => (&mut ui.first_column, first),
                    Some(ViewTarget::StackScroll(scroll)) => (&mut ui.scroll, scroll),
                    _ => return Some(true),
                };
                if *place != to {
                    *place = to;
                    ui.reveal = false;
                    outcome.repaint = true;
                }
                Some(true)
            }
            _ => None,
        }
    }

    fn view_hit_at(&self, point: (u16, u16)) -> Option<ViewHit> {
        // Why the last: a fold mark lies inside its row's hit.
        self.layout_view_hits
            .iter()
            .rev()
            .find(|hit| super::contains(hit.rect, point))
            .cloned()
    }

    /// Chooses an item: a client command runs here, anything else asks the
    /// server to run the view's action.
    pub(super) fn choose_plugin_item(
        &mut self,
        view: &str,
        item_id: &str,
        move_to: Option<PluginViewMoveTarget>,
        outcome: &mut ClientShellInput,
    ) {
        let Some(held) = self.layout_plugins.cache.view(view) else {
            return;
        };
        let revision = held.revision;
        let selectable = held.selectable || held.movable;
        let item = held
            .content
            .as_ref()
            .and_then(|content| content.choice(item_id));
        if move_to.is_none() {
            if let Some(command) = item.as_ref().and_then(|item| item.client.as_deref()) {
                match Command::parse(command) {
                    Ok(command) => self.run_layout_command(&command, outcome),
                    Err(error) => {
                        outcome.repaint |= self.push_endpoint_notice(
                            ClientEndpointNoticeKind::Rejected,
                            format!("layout-command:{view}"),
                            "Plugin command not run",
                            error,
                        );
                    }
                }
                return;
            }
        }
        if !selectable {
            return;
        }
        let action = item.and_then(|item| item.action);
        self.push_endpoint_method_with_kind(
            Method::PluginViewSelect(PluginViewSelectParams {
                view: view.to_string(),
                item_id: item_id.to_string(),
                revision: Some(revision),
                action,
                move_to,
            }),
            PendingEndpointKind::Generic,
            outcome,
        );
        // Why now: the action likely changed the view.
        self.layout_plugins.ask_again(view);
    }

    pub(super) fn run_layout_menu_entry(&mut self, index: usize, outcome: &mut ClientShellInput) {
        let Some(menu) = self.layout_menu.take() else {
            return;
        };
        match menu.offers {
            LayoutMenuFor::Item {
                view,
                item_id,
                revision,
                entries,
            } => {
                let Some(entry) = entries.get(index) else {
                    return;
                };
                self.push_endpoint_method_with_kind(
                    Method::PluginViewSelect(PluginViewSelectParams {
                        view: view.clone(),
                        item_id,
                        revision: Some(revision),
                        action: Some(entry.action.clone()),
                        move_to: None,
                    }),
                    PendingEndpointKind::Generic,
                    outcome,
                );
                self.layout_plugins.ask_again(&view);
            }
            LayoutMenuFor::Layouts { names, .. } => match names.get(index) {
                Some(name) => self.run_layout_command(&Command::Layout(name.clone()), outcome),
                None if index == names.len() => self.copy_layout(outcome),
                None => self.begin_layout_edit(outcome),
            },
            LayoutMenuFor::AddView { views, .. } => {
                if let Some(view) = views.get(index) {
                    self.hold_new_view(view.clone());
                }
            }
        }
        outcome.repaint = true;
    }

    /// Keys while the item menu or the overlay is open. Returns whether
    /// they were taken.
    pub(super) fn handle_layout_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if let Some(menu) = self.layout_menu.as_mut() {
            let items = menu.items();
            match menu_widget::menu_key(key.code, menu.highlighted, &items, true) {
                menu_widget::MenuKey::Move(index) => menu.highlighted = Some(index),
                menu_widget::MenuKey::Activate(index) => self.run_layout_menu_entry(index, outcome),
                menu_widget::MenuKey::Close => self.layout_menu = None,
                menu_widget::MenuKey::Inert | menu_widget::MenuKey::Unhandled => {}
            }
            outcome.repaint = true;
            return true;
        }
        if self.handle_layout_edit_key(key, outcome) {
            return true;
        }
        let Some(cut) = self.layout_overlay_hits.clone() else {
            return false;
        };
        // Why the first plugin view: an overlay is about one view, and keys
        // move through it without a pointer.
        let Some(view) = cut.slots.iter().find_map(|slot| match &slot.view {
            crate::screen_layout::model::ViewRef::Plugin { .. } => Some(slot.view.name()),
            crate::screen_layout::model::ViewRef::Builtin(_) => None,
        }) else {
            if key.code == KeyCode::Esc {
                self.layout_overlay = None;
                outcome.repaint = true;
            }
            return true;
        };
        let content = self
            .layout_plugins
            .cache
            .view(&view)
            .and_then(|held| held.content.as_ref());
        let board = match content {
            Some(PluginViewContent::Board { columns }) => Some(columns.clone()),
            _ => None,
        };
        let rows = content
            .map(|content| {
                super::layout_views::choosable_rows(
                    content,
                    self.layout_view_uis.entry(view.clone()).or_default(),
                )
            })
            .unwrap_or_default();
        let ui = self.layout_view_uis.entry(view.clone()).or_default();
        let last = rows.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => self.layout_overlay = None,
            KeyCode::Down | KeyCode::Char('j') if !rows.is_empty() => {
                ui.highlighted = Some(ui.highlighted.map_or(0, |at| (at + 1).min(last)));
                ui.reveal = true;
            }
            KeyCode::Up | KeyCode::Char('k') if !rows.is_empty() => {
                ui.highlighted = Some(ui.highlighted.map_or(last, |at| at.saturating_sub(1)));
                ui.reveal = true;
            }
            KeyCode::Right | KeyCode::Left | KeyCode::Char('l') | KeyCode::Char('h')
                if board.is_some() =>
            {
                let right = matches!(key.code, KeyCode::Right | KeyCode::Char('l'));
                let next = match (board.as_deref(), ui.highlighted) {
                    (Some(columns), Some(at)) => {
                        super::layout_board::board_step(columns, at, right)
                    }
                    (Some(_), None) if !rows.is_empty() => Some(0),
                    _ => None,
                };
                if let Some(next) = next {
                    ui.highlighted = Some(next);
                    ui.reveal = true;
                }
            }
            KeyCode::Right | KeyCode::Left | KeyCode::Char('l') | KeyCode::Char('h') => {
                if let Some(row) = ui.highlighted.and_then(|at| rows.get(at)) {
                    let open = matches!(key.code, KeyCode::Right | KeyCode::Char('l'));
                    if row.fold.is_some_and(|is_open| is_open != open)
                        && !ui.toggled.remove(&row.id)
                    {
                        ui.toggled.insert(row.id.clone());
                    }
                }
            }
            KeyCode::Enter => {
                if let Some(id) = ui
                    .highlighted
                    .and_then(|at| rows.get(at))
                    .map(|row| row.id.clone())
                {
                    self.choose_plugin_item(&view, &id, None, outcome);
                }
            }
            _ => {}
        }
        outcome.repaint = true;
        true
    }
}
