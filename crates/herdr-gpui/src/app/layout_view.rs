//! The window drawn from its layout: each node becomes a row, column, stack
//! or slot, and each slot draws one view.

use std::collections::{BTreeMap, HashMap};

use gpui::{Entity, WeakEntity};
use gpui_component::resizable::{v_resizable, ResizableState};

use super::*;
use crate::layouts::model::{Axis, BuiltinView, Flex, Layout, Look, Node, NodeKind, ViewRef};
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
}

impl LayoutState {
    pub fn new(chosen: Option<String>) -> Self {
        let store = LayoutStore::default();
        Self {
            shown: store.builtin().clone(),
            store,
            chosen: chosen.unwrap_or_else(|| DEFAULT_NAME.to_string()),
            shown_name: DEFAULT_NAME.to_string(),
            stack_active: HashMap::new(),
            layer_pick: HashMap::new(),
            told: None,
            scale: 1.,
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
        let layout = &self.layouts.shown;
        let rail = layout.rail_path();
        let mut main = Some(main);
        self.render_node(
            &layout.root,
            &mut Vec::new(),
            rail.as_deref(),
            Fill::Whole,
            &mut main,
            cx,
        )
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
        el = match fill {
            Fill::Whole => el.size_full(),
            Fill::In(axis, flex) => sized(el, axis, flex, node, self.layouts.scale),
        };
        el = paint(el, &node.look, self.layouts.scale);
        let el = match &node.kind {
            NodeKind::Slot(view) => el.child(self.render_view(view, main, cx)),
            NodeKind::Stack { children, tabs, .. } => {
                let choice = self.stack_choice(node);
                let shown = node.stack_child(choice.as_deref());
                let strip = tabs.then(|| self.render_stack_tabs(node, children, shown, cx));
                let body = shown.map(|child| {
                    let index = children
                        .iter()
                        .position(|other| std::ptr::eq(other, child))
                        .unwrap_or(0);
                    path.push(index);
                    let drawn = self.render_node(
                        child,
                        path,
                        rail,
                        Fill::In(Axis::Column, Flex::Grow(1.)),
                        main,
                        cx,
                    );
                    path.pop();
                    drawn
                });
                el.children(strip).children(body)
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
                            Fill::In(*axis, child.flex()),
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
            match (remembered, child.size) {
                (Some(size), _) | (None, Some(crate::layouts::model::Size::Px(size))) => {
                    panel = panel.size(px(snap(size, scale)));
                }
                _ => {}
            }
            if child.min.is_some() || child.max.is_some() {
                panel = panel.size_range(
                    px(snap(child.min.unwrap_or(0.), scale))
                        ..px(child.max.map_or(f32::MAX, |max| snap(max, scale))),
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
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stack_id = node.id.clone().unwrap_or_default();
        div()
            .flex()
            .flex_row()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(color::border()))
            .children(
                children
                    .iter()
                    .filter(|child| !child.hidden)
                    .filter_map(|child| {
                        let child_id = child.id.clone()?;
                        let active = shown.is_some_and(|shown| std::ptr::eq(shown, child));
                        let label = child.title.clone().unwrap_or_else(|| child_id.clone());
                        let stack_id = stack_id.clone();
                        Some(
                            div()
                                .id(SharedString::from(format!("stack:{stack_id}:{child_id}")))
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .text_xs()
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
                                    this.show_stack_child(&stack_id, &child_id);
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
        if let Some(stack) = self.layouts.shown.find(stack_id) {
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
        main: &mut Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match view {
            ViewRef::Builtin(view) => match view {
                BuiltinView::TitleBar => self.render_title_bar().into_any_element(),
                BuiltinView::LayerSwitch => self.render_layer_switch(cx).into_any_element(),
                BuiltinView::Spaces => self.render_spaces(cx),
                BuiltinView::Files => self.render_files(cx),
                BuiltinView::Usage => self
                    .render_agent_usage(cx)
                    .unwrap_or_else(|| div().into_any_element()),
                BuiltinView::Tabs => self.render_tabs(cx).into_any_element(),
                BuiltinView::Main => main.take().unwrap_or_else(|| div().into_any_element()),
                BuiltinView::Status => self.render_status(cx).into_any_element(),
            },
            ViewRef::Plugin { plugin_id, view_id } => {
                self.render_plugin_view(plugin_id, view_id, cx)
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

/// The ids of a stack's children holding the spaces and the files, when
/// they are two different children.
fn layer_children(stack: &Node) -> Option<(String, String)> {
    let NodeKind::Stack { children, .. } = &stack.kind else {
        return None;
    };
    let holding = |view: BuiltinView| {
        children
            .iter()
            .find(|child| child.holds(&ViewRef::Builtin(view)))
            .and_then(|child| child.id.clone())
    };
    let spaces = holding(BuiltinView::Spaces)?;
    let files = holding(BuiltinView::Files)?;
    (spaces != files).then_some((spaces, files))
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
        (Axis::Row, Some(min)) => el.min_w(px(snap(min, scale))),
        (Axis::Column, Some(min)) => el.min_h(px(snap(min, scale))),
    };
    match (axis, node.max) {
        (_, None) => el,
        (Axis::Row, Some(max)) => el.max_w(px(snap(max, scale))),
        (Axis::Column, Some(max)) => el.max_h(px(snap(max, scale))),
    }
}

fn paint(mut el: gpui::Div, look: &Look, scale: f32) -> gpui::Div {
    if let Some(background) = look.background {
        el = el.bg(rgb(color::paint(background)));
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
        let layout = crate::layouts::parse::default_layout();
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
