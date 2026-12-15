//! The window drawn from its layout: each node becomes a row, column, stack
//! or slot, and each slot draws one view.

use std::collections::{BTreeMap, HashMap, HashSet};

use gpui::{Entity, WeakEntity};
use gpui_component::resizable::{v_resizable, ResizableState};

use super::*;
use crate::layouts::model::{
    Axis, Backdrop, BuiltinView, Command, Flex, Layout, Look, Node, NodeKind, Side, SlotOptions,
    TabStyle, ViewRef,
};
use crate::layouts::store::{LayoutStore, DEFAULT_NAME};

/// Which layout is chosen and which is drawn.
pub(super) struct LayoutState {
    pub store: LayoutStore,
    /// The layout the user chose, `default` for the built-in one.
    pub chosen: String,
    /// What is drawn: the chosen layout, or the last one that read.
    pub shown: Layout,
    pub shown_name: String,
    /// The child each stack shows, by stack id, once one was picked.
    pub stack_active: HashMap<String, String>,
    /// A child other than the spaces and files picked in a stack holding
    /// both, and the layer it was picked in; it shows until the layer moves.
    pub layer_pick: HashMap<String, (String, Layer)>,
    /// The problem last told, so a broken file is told once per change.
    told: Option<String>,
    /// Device pixels per layout pixel, taken from the window each frame.
    pub scale: f32,
    /// The overlays open, in the order they opened; the last is on top.
    pub overlays_open: Vec<String>,
    /// Collapsible stacks folded to their tab strip, by id.
    pub folded: HashSet<String>,
    /// The window background last asked of the system.
    pub backdrop_applied: Option<Backdrop>,
    /// The layout whose stacks were last set to their first children.
    pub opened: Option<String>,
    /// The shown layout's edit, while its edit mode is on.
    pub editing: Option<super::layout_edit::LayoutEditing>,
}

impl LayoutState {
    /// Marks the shown layout as opened; true when it was not. Why folds
    /// and overlays go: another layout may use the same ids for its own
    /// stacks and overlays, which the user never folded or opened there.
    pub fn enter_shown(&mut self) -> bool {
        if self.opened.as_deref() == Some(self.shown_name.as_str()) {
            return false;
        }
        self.opened = Some(self.shown_name.clone());
        self.folded.clear();
        self.overlays_open.clear();
        true
    }

    pub fn new(chosen: Option<String>) -> Self {
        let store = crate::layouts::store::new_store();
        Self {
            shown: store.builtin().clone(),
            store,
            chosen: chosen.unwrap_or_else(|| DEFAULT_NAME.to_string()),
            shown_name: DEFAULT_NAME.to_string(),
            stack_active: HashMap::new(),
            layer_pick: HashMap::new(),
            told: None,
            scale: 1.,
            overlays_open: Vec::new(),
            folded: HashSet::new(),
            backdrop_applied: None,
            opened: None,
            editing: None,
        }
    }

    /// Settles what to draw after the chosen layout or the files changed;
    /// returns a problem not told yet. Why keep the old one on an error: a
    /// file saved half-edited would otherwise empty the window.
    pub fn resolve(&mut self) -> Option<String> {
        let problem = match self.store.get(&self.chosen) {
            Some(Ok(layout)) => {
                self.shown = layout.clone();
                self.shown_name = self.chosen.clone();
                None
            }
            Some(Err(error)) => Some(format!("{}: {error}", self.chosen)),
            // Why the built-in one: the file went, or a plugin's layout has
            // not arrived yet and takes over once it does.
            None => {
                self.shown = self.store.builtin().clone();
                self.shown_name = DEFAULT_NAME.to_string();
                None
            }
        };
        // Why forget them: another layout may reuse the ids for other
        // things, and an overlay left open would cover its window.
        let shown = &self.shown;
        self.overlays_open
            .retain(|id| shown.overlays.iter().any(|overlay| &overlay.id == id));
        self.folded.retain(|id| shown.find_anywhere(id).is_some());
        if problem == self.told {
            return None;
        }
        self.told = problem.clone();
        problem
    }
}

/// How a node fills the box its parent gives it.
#[derive(Clone, Copy)]
enum Fill {
    /// The whole box, as the root and a dragged panel do.
    Whole,
    /// A child of a row or column that cannot be dragged.
    In(Axis, Flex),
}

impl HerdrApp {
    /// Draws the shown layout; `main` is the one `builtin:main` slot.
    pub(super) fn render_layout(&self, main: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let drawn = self.render_layout_tree(main, cx);
        let Some(bar) = self.render_layout_edit_bar(cx) else {
            return drawn;
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .child(div().flex_1().min_h_0().child(drawn))
            .into_any_element()
    }

    fn render_layout_tree(&self, main: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let layout = &self.layouts.shown;
        let rail = layout.rail_path();
        let mut main = Some(main);
        let tree = self.render_node(
            &layout.root,
            &mut Vec::new(),
            rail.as_deref(),
            Fill::Whole,
            &mut main,
            cx,
        );
        let plain = layout.window.backdrop.is_none()
            && self.layouts.overlays_open.is_empty()
            && layout.fonts == Default::default();
        // Why the bare tree when nothing is added: the default layout must
        // draw as it did before layouts had these parts.
        if plain {
            return tree;
        }
        let mut root = div().relative().size_full();
        if let Some(family) = &layout.fonts.ui {
            root = root.font_family(SharedString::from(family.clone()));
        }
        if let Some(ViewRef::Plugin { plugin_id, view_id }) = &layout.window.backdrop {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .child(self.render_plugin_backdrop(plugin_id, view_id, cx)),
            );
        }
        root = root.child(div().absolute().inset_0().child(tree));
        // Why none while editing: an overlay's parts are not paths of the
        // layout's root, which the edit's headers name.
        let overlays: &[String] = if self.layouts.editing.is_some() {
            &[]
        } else {
            &self.layouts.overlays_open
        };
        for id in overlays {
            if let Some(overlay) = layout.overlays.iter().find(|overlay| &overlay.id == id) {
                root = root.child(self.render_layout_overlay(overlay, cx));
            }
        }
        root.into_any_element()
    }

    fn render_layout_overlay(
        &self,
        overlay: &crate::layouts::model::Overlay,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = overlay.id.clone();
        let mut none = None;
        let body = self.render_node(
            &overlay.root,
            &mut Vec::new(),
            None,
            Fill::Whole,
            &mut none,
            cx,
        );
        let close = id.clone();
        div()
            .id(SharedString::from(format!("overlay-{id}")))
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x0000_0066))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.close_layout_overlay(&close, window, cx);
                }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("overlay-card-{id}")))
                    .w(gpui::relative(overlay.width / 100.))
                    .h(gpui::relative(overlay.height / 100.))
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(color::border()))
                    .bg(rgb(color::panel()))
                    .overflow_hidden()
                    .track_focus(&self.overlay_focus)
                    .occlude()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(overlay.title.clone().map(|title| {
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(rgb(color::border()))
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(title)
                    }))
                    .child(div().flex_1().min_h_0().child(body)),
            )
            .into_any_element()
    }

    /// Runs a layout command from a layout key or a plugin button.
    pub(super) fn run_layout_command(
        &mut self,
        command: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let checked = match command {
            Command::Layout(_) | Command::NextLayout => Ok(()),
            other => self.layouts.shown.check_command(other),
        };
        if let Err(error) = checked {
            self.model.status = format!("{}: {error}", self.layouts.shown_name);
            cx.notify();
            return;
        }
        match command {
            Command::Layout(name) => self.choose_layout(name, cx),
            Command::NextLayout => {
                let next = self.layouts.store.next_after(&self.layouts.chosen);
                self.choose_layout(&next, cx);
            }
            Command::Overlay(id) => {
                if self.layouts.overlays_open.contains(id) {
                    self.close_layout_overlay(id, window, cx);
                } else {
                    self.open_layout_overlay(id, window, cx);
                }
            }
            Command::Stack { stack, child } => {
                self.layouts.folded.remove(stack);
                self.show_stack_child(stack, child);
            }
            Command::Collapse(id) => {
                if !self.layouts.folded.remove(id) {
                    self.layouts.folded.insert(id.clone());
                }
            }
        }
        cx.notify();
    }

    /// Closes the top overlay on Escape, else runs the layout key pressed,
    /// if the layout binds it. Why after the server's own keys: a key the
    /// user bound to a command there wins.
    pub(super) fn layout_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape"
            && event.keystroke.modifiers == gpui::Modifiers::default()
        {
            if let Some(top) = self.layouts.overlays_open.last().cloned() {
                cx.stop_propagation();
                self.close_layout_overlay(&top, window, cx);
                return;
            }
        }
        if event.is_held || self.layouts.shown.keys.is_empty() {
            return;
        }
        let pressed = &event.keystroke;
        let mut command = None;
        for binding in &self.layouts.shown.keys {
            if keys_match(&binding.keys, pressed) {
                command = Some(binding.command.clone());
                break;
            }
        }
        let Some(command) = command else {
            return;
        };
        if self
            .model
            .snapshot
            .as_ref()
            .and_then(|snapshot| crate::model::custom_command_for(snapshot, &event.keystroke))
            .is_some()
        {
            return;
        }
        cx.stop_propagation();
        self.run_layout_command(&command, window, cx);
    }

    /// Opens an overlay and gives it the keys, keeping what had them.
    fn open_layout_overlay(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.layouts.overlays_open.is_empty() {
            self.focus_before_overlay = window.focused(cx);
        }
        self.layouts.overlays_open.push(id.to_string());
        window.focus(&self.overlay_focus, cx);
        cx.notify();
    }

    /// Closes an overlay; the last one closed gives the keys back.
    pub(super) fn close_layout_overlay(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.layouts.overlays_open.retain(|open| open != id);
        if self.layouts.overlays_open.is_empty() {
            if let Some(before) = self.focus_before_overlay.take() {
                window.focus(&before, cx);
            }
        }
        cx.notify();
    }

    /// How much the layout's surfaces cover: less than all when something
    /// shows behind them, a backdrop or, on Windows, the desktop.
    pub(super) fn see_through(&self) -> Option<f32> {
        let look = &self.layouts.shown.window;
        (look.backdrop.is_some() || self.window_see_through().is_some()).then_some(look.opacity)
    }

    /// How much the window's own background covers, when the window is
    /// see-through. Why only Windows: elsewhere a see-through window needs
    /// a compositor setting herdr cannot see, and an opaque window shows
    /// black through a translucent background.
    pub(super) fn window_see_through(&self) -> Option<f32> {
        let look = &self.layouts.shown.window;
        (cfg!(windows) && look.background != Backdrop::Opaque).then_some(look.opacity)
    }

    /// Asks the system for the layout's window background. Why only on
    /// Windows: elsewhere a see-through window needs a compositor setting
    /// herdr cannot see, so the window stays opaque there.
    pub(super) fn apply_window_backdrop(&mut self, window: &mut Window) {
        let wanted = self.layouts.shown.window.background;
        if self.layouts.backdrop_applied == Some(wanted) {
            return;
        }
        self.layouts.backdrop_applied = Some(wanted);
        #[cfg(windows)]
        window.set_background_appearance(match wanted {
            Backdrop::Opaque => gpui::WindowBackgroundAppearance::Opaque,
            Backdrop::Transparent => gpui::WindowBackgroundAppearance::Transparent,
            Backdrop::Blurred => gpui::WindowBackgroundAppearance::Blurred,
        });
        #[cfg(not(windows))]
        let _ = window;
    }

    fn render_node(
        &self,
        node: &Node,
        path: &mut Vec<usize>,
        rail: Option<&[usize]>,
        fill: Fill,
        main: &mut Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut el = div()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();
        let folded = node
            .id
            .as_ref()
            .is_some_and(|id| self.layouts.folded.contains(id));
        el = match fill {
            Fill::Whole => el.size_full(),
            // Why its own size: a folded stack is its strip and nothing
            // more, whatever size the layout gave it open.
            Fill::In(axis, _) if folded => sized(el, axis, Flex::Auto, node, self.layouts.scale),
            Fill::In(axis, flex) => sized(el, axis, flex, node, self.layouts.scale),
        };
        el = paint(el, &node.look, self.layouts.scale, self.see_through());
        let el = match &node.kind {
            NodeKind::Slot(view, options) => {
                let drawn = self.render_view(view, options, main, cx);
                if self.layouts.editing.is_some() {
                    el.child(self.render_edited_slot(drawn, view, path, cx))
                } else {
                    el.child(drawn)
                }
            }
            NodeKind::Stack {
                children,
                tabs,
                tab_side,
                ..
            } => {
                let choice = self.stack_choice(node);
                let shown = node.stack_child(choice.as_deref());
                let strip = tabs.then(|| self.render_stack_tabs(node, children, shown, folded, cx));
                // Why the axis follows the strip: beside a side strip the body
                // shares a row, and takes the width the strip leaves.
                let body_axis = match tab_side {
                    Side::Left | Side::Right => Axis::Row,
                    Side::Top | Side::Bottom => Axis::Column,
                };
                let body = shown.filter(|_| !folded).map(|child| {
                    let index = children
                        .iter()
                        .position(|other| std::ptr::eq(other, child))
                        .unwrap_or(0);
                    path.push(index);
                    let drawn = self.render_node(
                        child,
                        path,
                        rail,
                        Fill::In(body_axis, Flex::Grow(1.)),
                        main,
                        cx,
                    );
                    path.pop();
                    drawn
                });
                match tab_side {
                    Side::Top => el.children(strip).children(body),
                    Side::Bottom => el.children(body).children(strip),
                    Side::Left => el.flex_row().children(strip).children(body),
                    Side::Right => el.flex_row().children(body).children(strip),
                }
            }
            NodeKind::Split {
                axis,
                children,
                gap,
                resizable,
            } => {
                let el = match axis {
                    Axis::Row => el.flex_row(),
                    Axis::Column => el.flex_col(),
                };
                if *resizable {
                    el.child(self.render_resizable(node, *axis, children, path, rail, main, cx))
                } else {
                    let mut drawn = Vec::with_capacity(children.len());
                    for (index, child) in children.iter().enumerate() {
                        if child.hidden {
                            continue;
                        }
                        path.push(index);
                        drawn.push(self.render_node(
                            child,
                            path,
                            rail,
                            Fill::In(*axis, child.flex(*axis)),
                            main,
                            cx,
                        ));
                        path.pop();
                    }
                    el.gap(px(snap(*gap, self.layouts.scale))).children(drawn)
                }
            }
        };
        if rail == Some(path.as_slice()) {
            el.id("rail")
                .track_focus(&self.rail_focus)
                .key_context("Rail")
                .on_key_down(cx.listener(Self::rail_key))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.rail_focus, cx);
                    }),
                )
                .into_any_element()
        } else {
            el.into_any_element()
        }
    }

    /// A row or column whose boundaries drag. Sizes the user dragged are
    /// kept by layout and node id.
    #[allow(clippy::too_many_arguments)] // Why: the walk's state, threaded as in render_node.
    fn render_resizable(
        &self,
        node: &Node,
        axis: Axis,
        children: &[Node],
        path: &mut Vec<usize>,
        rail: Option<&[usize]>,
        main: &mut Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = self.layouts.shown_name.clone();
        // Why the shown children are part of the key: GPUI keeps a group's
        // sizes by position, so after an edit hides or moves a child a
        // panel would take its old neighbour's size.
        let shown: Vec<String> = children
            .iter()
            .enumerate()
            .filter(|(_, child)| !child.hidden)
            .map(|(index, child)| child.id.clone().unwrap_or_else(|| index.to_string()))
            .collect();
        let group_id = format!(
            "layout:{name}:{}:{}",
            node.id
                .clone()
                .unwrap_or_else(|| crate::layouts::model::describe(path)),
            shown.join(",")
        );
        let saved = self.settings.layout_sizes.get(&name);
        let scale = self.layouts.scale;
        let (before, after) = match &node.kind {
            NodeKind::Split { gap, .. } => gap_halves(*gap, scale),
            _ => (0., 0.),
        };
        let last = children.iter().rposition(|child| !child.hidden);
        let mut group = match axis {
            Axis::Row => h_resizable(SharedString::from(group_id)),
            Axis::Column => v_resizable(SharedString::from(group_id)),
        };
        let mut ids = Vec::new();
        for (index, child) in children.iter().enumerate() {
            if child.hidden {
                continue;
            }
            path.push(index);
            let drawn = self.render_node(child, path, rail, Fill::Whole, main, cx);
            path.pop();
            let mut panel = resizable_panel().child(drawn);
            // Why padding and not a flex gap: the group lays its panels edge
            // to edge with the drag handle on the shared edge, so each side
            // of a boundary keeps half the gap and the handle sits mid-gap.
            if Some(index) != children.iter().position(|child| !child.hidden) && before > 0. {
                panel = match axis {
                    Axis::Row => panel.pl(px(before)),
                    Axis::Column => panel.pt(px(before)),
                };
            }
            if Some(index) != last && after > 0. {
                panel = match axis {
                    Axis::Row => panel.pr(px(after)),
                    Axis::Column => panel.pb(px(after)),
                };
            }
            let remembered = child
                .id
                .as_ref()
                .and_then(|id| saved.and_then(|sizes| sizes.get(id)))
                .copied();
            let given = match child.size {
                Some(crate::layouts::model::Size::Px(size)) => Some(size),
                Some(crate::layouts::model::Size::Cells(cells)) => {
                    Some(crate::layouts::model::Length::Cells(cells).px(axis))
                }
                _ => None,
            };
            if let Some(size) = remembered.or(given) {
                panel = panel.size(px(snap(size, scale)));
            }
            if child.min.is_some() || child.max.is_some() {
                panel = panel.size_range(
                    px(snap(child.min.map_or(0., |min| min.px(axis)), scale))
                        ..px(child.max.map_or(f32::MAX, |max| snap(max.px(axis), scale))),
                );
            }
            ids.push(child.id.clone());
            group = group.child(panel);
        }
        let weak = cx.entity().downgrade();
        group
            .on_resize(move |state, _window, cx| {
                remember_sizes(&weak, &name, &ids, state, cx);
            })
            .into_any_element()
    }

    fn render_stack_tabs(
        &self,
        node: &Node,
        children: &[Node],
        shown: Option<&Node>,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stack_id = node.id.clone().unwrap_or_default();
        let (style, side, collapsible) = match &node.kind {
            NodeKind::Stack {
                tab_style,
                tab_side,
                collapsible,
                ..
            } => (*tab_style, *tab_side, *collapsible),
            _ => (TabStyle::Titles, Side::Top, false),
        };
        let column = matches!(side, Side::Left | Side::Right);
        div()
            .flex()
            .flex_none()
            .gap_1()
            .map(|this| {
                if column {
                    this.flex_col().px_1().py_2()
                } else {
                    this.flex_row().px_2().py_1()
                }
            })
            .map(|this| match side {
                Side::Top => this.border_b_1(),
                Side::Bottom => this.border_t_1(),
                Side::Left => this.border_r_1(),
                Side::Right => this.border_l_1(),
            })
            .border_color(rgb(color::border()))
            .children(
                children
                    .iter()
                    .filter(|child| !child.hidden)
                    .filter_map(|child| {
                        let child_id = child.id.clone()?;
                        let active =
                            !folded && shown.is_some_and(|shown| std::ptr::eq(shown, child));
                        let title = child.title.clone().unwrap_or_else(|| child_id.clone());
                        let label = match (style, &child.icon) {
                            (TabStyle::Icons, Some(icon)) => icon.clone(),
                            _ => title.clone(),
                        };
                        let stack_id = stack_id.clone();
                        Some(
                            div()
                                .id(SharedString::from(format!("stack:{stack_id}:{child_id}")))
                                .map(|this| {
                                    if style == TabStyle::Icons {
                                        this.flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(28.))
                                            .text_base()
                                            .tooltip(move |window, cx| {
                                                gpui_component::tooltip::Tooltip::new(title.clone())
                                                    .build(window, cx)
                                            })
                                    } else {
                                        this.px_2().py_0p5().text_xs()
                                    }
                                })
                                .rounded_md()
                                .cursor_pointer()
                                .text_color(rgb(if active {
                                    color::text()
                                } else {
                                    color::muted()
                                }))
                                .when(active, |this| this.bg(rgb(color::selected())))
                                .hover(|this| this.bg(rgb(color::hover())))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    // Why the shown tab folds: an icon strip
                                    // is how a side bar is put away.
                                    if collapsible && active {
                                        this.layouts.folded.insert(stack_id.clone());
                                    } else {
                                        this.layouts.folded.remove(&stack_id);
                                        this.show_stack_child(&stack_id, &child_id);
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The child a stack shows. Why the layer decides for one splitting
    /// the spaces and the files: the layer switch, Ctrl+Shift+F and the
    /// keys already move between them.
    pub(super) fn stack_choice(&self, node: &Node) -> Option<String> {
        if let Some((spaces, files)) = layer_children(node) {
            let picked = node
                .id
                .as_ref()
                .and_then(|id| self.layouts.layer_pick.get(id));
            return Some(layer_stack_child(picked, self.model.layer, spaces, files));
        }
        node.id
            .as_ref()
            .and_then(|id| self.layouts.stack_active.get(id))
            .cloned()
    }

    fn show_stack_child(&mut self, stack_id: &str, child_id: &str) {
        if let Some(stack) = self.layouts.shown.find_anywhere(stack_id) {
            if let Some((spaces, files)) = layer_children(stack) {
                self.layouts.layer_pick.remove(stack_id);
                if child_id == spaces {
                    self.model.layer = Layer::Spaces;
                } else if child_id == files {
                    self.model.layer = Layer::Files;
                } else {
                    self.layouts.layer_pick.insert(
                        stack_id.to_string(),
                        (child_id.to_string(), self.model.layer),
                    );
                }
            }
        }
        self.layouts
            .stack_active
            .insert(stack_id.to_string(), child_id.to_string());
    }

    fn render_view(
        &self,
        view: &ViewRef,
        options: &SlotOptions,
        main: &mut Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match view {
            ViewRef::Builtin(view) => match view {
                BuiltinView::TitleBar => self.render_title_bar().into_any_element(),
                BuiltinView::LayerSwitch => self.render_layer_switch(cx).into_any_element(),
                BuiltinView::Spaces => self.render_spaces(options, cx),
                BuiltinView::Files => self.render_files(cx),
                BuiltinView::Usage => self
                    .render_agent_usage(cx)
                    .unwrap_or_else(|| div().into_any_element()),
                BuiltinView::Tabs => self.render_tabs(options, cx).into_any_element(),
                BuiltinView::Main => main.take().unwrap_or_else(|| div().into_any_element()),
                BuiltinView::Status => self.render_status(cx).into_any_element(),
                // Why empty: these are the terminal's parts; the layout hid
                // them for the window already.
                BuiltinView::Agents | BuiltinView::Sidebar => div().into_any_element(),
            },
            ViewRef::Plugin { plugin_id, view_id } => {
                self.render_plugin_view(plugin_id, view_id, options.compact, cx)
            }
        }
    }

    /// Rereads the layout files that changed and draws the chosen layout.
    pub(super) fn scan_layouts(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = crate::layouts::store::dir() else {
            return;
        };
        if !self.layouts.store.scan(&dir).is_empty() {
            self.apply_layout(cx);
        }
    }

    pub(super) fn choose_layout(&mut self, name: &str, cx: &mut Context<Self>) {
        self.layouts.chosen = name.to_string();
        self.settings.layout = (name != DEFAULT_NAME).then(|| name.to_string());
        self.save_settings();
        self.apply_layout(cx);
        if self.layouts.shown_name != name {
            if let Some(Err(error)) = self.layouts.store.get(name) {
                self.model.status = format!("layout {name} does not read: {error}");
            }
        }
    }

    /// Writes the shown layout to a new file in the layouts folder, draws
    /// it, and says where it is.
    pub(super) fn copy_layout(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = crate::layouts::store::dir() else {
            self.model.status = "no folder for layouts on this desktop".into();
            return;
        };
        let shown = self.layouts.shown_name.clone();
        let Some(text) = self.layouts.store.source(&shown).map(str::to_string) else {
            self.model.status = format!("layout {shown} is a file already: edit it");
            return;
        };
        let name = self.layouts.store.free_copy_name(&shown);
        let file = dir.join(format!("{name}.toml"));
        let written = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, text));
        if let Err(error) = written {
            self.model.status = format!("could not write {}: {error}", file.display());
            return;
        }
        self.layouts.store.scan(&dir);
        self.choose_layout(&name, cx);
        self.model.status = format!("layout copied to {}", file.display());
    }

    pub(super) fn apply_layout(&mut self, cx: &mut Context<Self>) {
        if let Some(problem) = self.layouts.resolve() {
            self.toasts.push(crate::model::Toast {
                title: "layout does not read; the last one stays".into(),
                body: Some(problem),
                machine: self.active,
                pane_id: None,
                open: None,
                at: std::time::Instant::now(),
            });
        }
        color::set_overrides(&self.layouts.shown.colors);
        self.keep_layout_edit_on_shown();
        if self.layouts.enter_shown() {
            let left_out = self
                .layouts
                .shown
                .left_out(herdr::screen_layout::model::Client::Window);
            // Why a toast and no refusal: the same layout serves the
            // terminal, which draws these parts.
            if !left_out.is_empty() {
                self.toasts.push(crate::model::Toast {
                    title: "layout drawn without".into(),
                    body: Some(left_out.join(", ")),
                    machine: self.active,
                    pane_id: None,
                    open: None,
                    at: std::time::Instant::now(),
                });
            }
            let layer = self.model.layer;
            for (stack, first) in first_children_before_layers(&self.layouts.shown) {
                self.layouts.layer_pick.insert(stack, (first, layer));
            }
        }
        cx.notify();
    }
}

/// The child a stack holding the spaces and the files shows: one picked in
/// the current layer, else the layer's own.
fn layer_stack_child(
    picked: Option<&(String, Layer)>,
    layer: Layer,
    spaces: String,
    files: String,
) -> String {
    match picked {
        Some((child, at)) if *at == layer => child.clone(),
        _ => match layer {
            Layer::Spaces => spaces,
            Layer::Files => files,
        },
    }
}

fn layer_children(stack: &Node) -> Option<(String, String)> {
    stack
        .layer_children()
        .map(|(spaces, files)| (spaces.to_string(), files.to_string()))
}

/// Stacks that hold the spaces and the files and something else first,
/// with that first child. Why it shows first: a layout puts first what it
/// is about, and the spaces and files come back when the layer switches.
fn first_children_before_layers(layout: &Layout) -> Vec<(String, String)> {
    layout
        .every_node()
        .into_iter()
        .filter_map(|node| {
            let (spaces, files) = layer_children(node)?;
            let first = node.children().first()?.id.clone()?;
            let stack = node.id.clone()?;
            (first != spaces && first != files).then_some((stack, first))
        })
        .collect()
}

fn remember_sizes(
    weak: &WeakEntity<HerdrApp>,
    layout: &str,
    ids: &[Option<String>],
    state: &Entity<ResizableState>,
    cx: &mut App,
) {
    let sizes: Vec<f32> = state
        .read(cx)
        .sizes()
        .iter()
        .map(|size| f32::from(*size))
        .collect();
    let _ = weak.update(cx, |this, _| {
        let kept: &mut BTreeMap<String, f32> = this
            .settings
            .layout_sizes
            .entry(layout.to_string())
            .or_default();
        let mut changed = false;
        for (id, size) in ids.iter().zip(sizes) {
            if let Some(id) = id {
                if kept.get(id) != Some(&size) {
                    kept.insert(id.clone(), size);
                    changed = true;
                }
            }
        }
        if changed {
            this.save_settings();
        }
    });
}

/// Whether a pressed key is the one a layout wrote, such as `alt-shift-g`.
/// Why not GPUI's parser: it keeps the text for the program's life, and a
/// layout is reread whenever its file changes.
fn keys_match(written: &str, pressed: &gpui::Keystroke) -> bool {
    let mut parts: Vec<&str> = written.split('-').collect();
    let Some(key) = parts.pop() else {
        return false;
    };
    let has = |name: &str| parts.contains(&name);
    let modifiers = &pressed.modifiers;
    modifiers.control == has("ctrl")
        && modifiers.alt == has("alt")
        && modifiers.shift == has("shift")
        && modifiers.platform == (has("cmd") || has("super"))
        && pressed.key.eq_ignore_ascii_case(key)
}

/// A background colour, let through as much as a see-through window asks.
pub(super) fn fill(rgb_value: u32, see_through: Option<f32>) -> gpui::Rgba {
    match see_through {
        Some(opacity) => {
            gpui::rgba((rgb_value << 8) | ((opacity.clamp(0., 1.) * 255.).round() as u32))
        }
        None => rgb(rgb_value),
    }
}

/// Rounds a length to whole device pixels. Why: a terminal that starts
/// between device pixels draws a seam where each box-drawing glyph meets
/// the next, and every fixed length before it in the layout moves it.
fn snap(length: f32, scale: f32) -> f32 {
    if scale <= 0. {
        return length;
    }
    (length * scale).round() / scale
}

/// The parts of a gap on each side of a boundary, both on whole device
/// pixels and adding up to the snapped gap.
fn gap_halves(gap: f32, scale: f32) -> (f32, f32) {
    let whole = snap(gap, scale);
    let before = if scale > 0. {
        ((whole * scale) / 2.).floor() / scale
    } else {
        whole / 2.
    };
    (before, whole - before)
}

fn sized(el: gpui::Div, axis: Axis, flex: Flex, node: &Node, scale: f32) -> gpui::Div {
    let flex = match flex {
        Flex::Fixed(size) => Flex::Fixed(snap(size, scale)),
        other => other,
    };
    let el = match (axis, flex) {
        (Axis::Row, Flex::Fixed(size)) => el.flex_none().w(px(size)).h_full(),
        (Axis::Column, Flex::Fixed(size)) => el.flex_none().h(px(size)).w_full(),
        (Axis::Row, Flex::Grow(weight)) => el
            .flex_grow(weight)
            .flex_shrink_1()
            .flex_basis(px(0.))
            .h_full(),
        (Axis::Column, Flex::Grow(weight)) => el
            .flex_grow(weight)
            .flex_shrink_1()
            .flex_basis(px(0.))
            .w_full(),
        (Axis::Row, Flex::Auto) => el.flex_none().h_full(),
        (Axis::Column, Flex::Auto) => el.flex_none().w_full(),
    };
    let el = match (axis, node.min) {
        (_, None) => el,
        (Axis::Row, Some(min)) => el.min_w(px(snap(min.px(axis), scale))),
        (Axis::Column, Some(min)) => el.min_h(px(snap(min.px(axis), scale))),
    };
    match (axis, node.max) {
        (_, None) => el,
        (Axis::Row, Some(max)) => el.max_w(px(snap(max.px(axis), scale))),
        (Axis::Column, Some(max)) => el.max_h(px(snap(max.px(axis), scale))),
    }
}

fn paint(mut el: gpui::Div, look: &Look, scale: f32, see_through: Option<f32>) -> gpui::Div {
    if let Some(background) = look.background {
        el = el.bg(fill(color::paint(background), see_through));
    }
    if let Some(border) = look.border {
        let width: gpui::AbsoluteLength = px(snap(border.width, scale)).into();
        let style = el.style();
        if border.edges.top {
            style.border_widths.top = Some(width);
        }
        if border.edges.right {
            style.border_widths.right = Some(width);
        }
        if border.edges.bottom {
            style.border_widths.bottom = Some(width);
        }
        if border.edges.left {
            style.border_widths.left = Some(width);
        }
        el = el.border_color(rgb(color::paint(border.color)));
    }
    if look.radius > 0. {
        let radius: gpui::AbsoluteLength = px(look.radius).into();
        let style = el.style();
        style.corner_radii.top_left = Some(radius);
        style.corner_radii.top_right = Some(radius);
        style.corner_radii.bottom_right = Some(radius);
        style.corner_radii.bottom_left = Some(radius);
    }
    let (vertical, horizontal) = look.padding;
    if vertical > 0. {
        el = el.py(px(snap(vertical, scale)));
    }
    if horizontal > 0. {
        el = el.px(px(snap(horizontal, scale)));
    }
    el
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_stack_with_another_first_child_starts_on_it() {
        let layout = crate::layouts::parse::parse_layout(
            "[root]\ntype = \"row\"\nchildren = [\n  { type = \"stack\", id = \"side\", tabs = true, children = [\n    { id = \"board\", view = \"example.p.v\" },\n    { id = \"spaces\", view = \"builtin:spaces\" },\n    { id = \"files\", view = \"builtin:files\" },\n  ] },\n  { type = \"stack\", id = \"layer\", children = [\n    { id = \"s2\", view = \"builtin:usage\" },\n  ] },\n  { view = \"builtin:main\" },\n]\n",
        )
        .expect("layout");
        assert_eq!(
            first_children_before_layers(&layout),
            vec![("side".to_string(), "board".to_string())]
        );
    }

    #[test]
    fn a_layout_key_matches_its_modifiers_exactly() {
        let pressed = |text: &'static str| gpui::Keystroke::parse(text).expect("keystroke");
        assert!(keys_match("alt-shift-g", &pressed("alt-shift-g")));
        assert!(keys_match("ctrl-shift-1", &pressed("ctrl-shift-1")));
        assert!(!keys_match("alt-shift-g", &pressed("alt-g")));
        assert!(!keys_match("alt-shift-g", &pressed("ctrl-alt-shift-g")));
        assert!(keys_match("cmd-k", &pressed("cmd-k")));
    }

    #[test]
    fn lengths_land_on_whole_device_pixels() {
        assert_eq!(snap(317., 1.25), 316.8);
        assert_eq!(snap(280., 1.25), 280.);
        assert_eq!(snap(0.5, 1.), 1.);
        assert_eq!(snap(8., 0.), 8.);
    }

    #[test]
    fn a_gap_splits_on_whole_device_pixels_around_each_boundary() {
        // Why the halves differ: 9 px at 100% cannot split evenly, and the
        // two halves must still add up to the whole gap.
        assert_eq!(gap_halves(9., 1.), (4., 5.));
        assert_eq!(gap_halves(8., 1.25), (4., 4.));
        let (before, after) = gap_halves(5., 1.5);
        assert_eq!(before + after, snap(5., 1.5));
        assert_eq!(snap(before, 1.5), before);
    }

    const WIDE: &str = "title = \"Wide\"\n[root]\nview = \"builtin:main\"\n";

    fn state_with(name: &str, text: &str) -> LayoutState {
        let mut state = LayoutState::new(Some(name.to_string()));
        state.store.apply_listing(
            vec![(name.to_string(), Some(std::time::SystemTime::UNIX_EPOCH))],
            |_| Ok(text.to_string()),
        );
        state
    }

    #[test]
    fn a_built_in_layout_named_in_settings_is_drawn_without_a_file() {
        let mut state = LayoutState::new(Some("herdr.focus".into()));
        assert_eq!(state.resolve(), None);
        assert_eq!(state.shown_name, "herdr.focus");
        assert_eq!(state.shown.title.as_deref(), Some("Focus"));
    }

    #[test]
    fn another_layout_starts_without_the_last_ones_folds_and_overlays() {
        let mut state = state_with("wide", WIDE);
        state.resolve();
        assert!(state.enter_shown());
        state.folded.insert("side".into());
        state.overlays_open.push("prs-page".into());
        assert!(!state.enter_shown(), "the same layout keeps them");
        assert!(state.folded.contains("side"));
        state.shown_name = "other".into();
        assert!(state.enter_shown());
        assert!(state.folded.is_empty() && state.overlays_open.is_empty());
    }

    #[test]
    fn the_chosen_layout_is_drawn_once_it_reads() {
        let mut state = state_with("wide", WIDE);
        assert_eq!(state.resolve(), None);
        assert_eq!(state.shown_name, "wide");
        assert_eq!(state.shown.title.as_deref(), Some("Wide"));
    }

    #[test]
    fn a_broken_layout_keeps_the_last_one_and_is_told_once() {
        let mut state = state_with("wide", WIDE);
        state.resolve();
        state.store.apply_listing(
            vec![(
                "wide".to_string(),
                Some(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1)),
            )],
            |_| Ok("[root]\n".to_string()),
        );
        let told = state.resolve();
        assert!(told.is_some_and(|text| text.starts_with("wide: ")));
        assert_eq!(state.shown_name, "wide", "the last good one stays");
        assert_eq!(state.resolve(), None, "told once");
    }

    #[test]
    fn a_chosen_layout_that_is_not_there_draws_the_built_in_one() {
        let mut state = LayoutState::new(Some("example.prs.review".to_string()));
        assert_eq!(state.resolve(), None);
        assert_eq!(state.shown_name, DEFAULT_NAME);
        assert_eq!(
            state.chosen, "example.prs.review",
            "kept for when it arrives"
        );
    }

    #[test]
    fn the_default_stack_follows_the_layer() {
        let layout = crate::layouts::defaults::default_layout();
        let stack = layout.find("layer").expect("layer stack");
        assert_eq!(
            layer_children(stack),
            Some(("spaces".to_string(), "files".to_string()))
        );
    }

    #[test]
    fn a_third_tab_in_the_layer_stack_shows_until_the_layer_moves() {
        let pick = ("prs".to_string(), Layer::Spaces);
        let child =
            |picked, layer| layer_stack_child(picked, layer, "spaces".into(), "files".into());
        assert_eq!(child(Some(&pick), Layer::Spaces), "prs");
        assert_eq!(child(Some(&pick), Layer::Files), "files");
        assert_eq!(child(None, Layer::Spaces), "spaces");
    }
}
