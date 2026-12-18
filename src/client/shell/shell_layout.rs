//! The terminal client's side of screen layouts: the layout chosen, what
//! the user picked in it, and its cut into cells, kept until the size or a
//! choice changes. Without a chosen layout the shell keeps its own fixed
//! arrangement, which [`DEFAULT_TOP`] and [`DEFAULT_BOTTOM`] describe.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use ratatui::layout::Rect;

use crate::screen_layout::model::{Axis, BuiltinView, Layout};
use crate::screen_layout::resolve::{resolve, Choices, Resolved};

use super::ClientShellLayout;

/// The shell's own arrangement with the tab bar on top, as a layout file.
pub(crate) const DEFAULT_TOP: &str = r#"title = "Herdr"

[root]
type = "row"
children = [
  { id = "sidebar", view = "builtin:sidebar" },
  { type = "column", id = "work", children = [
    { view = "builtin:tabs" },
    { view = "builtin:main" },
  ] },
]
"#;

/// The same with the tab bar at the bottom.
/// The terminal's built-in layouts besides the default, by name after
/// `herdr.`.
pub(crate) const PRESETS: &[(&str, &str)] = &[
    ("board", include_str!("layouts/board.toml")),
    ("focus", include_str!("layouts/focus.toml")),
    ("right", include_str!("layouts/right.toml")),
    ("split", include_str!("layouts/split.toml")),
];

pub(crate) const DEFAULT_BOTTOM: &str = r#"title = "Herdr"

[root]
type = "row"
children = [
  { id = "sidebar", view = "builtin:sidebar" },
  { type = "column", id = "work", children = [
    { view = "builtin:main" },
    { view = "builtin:tabs" },
  ] },
]
"#;

/// What the user picked inside a layout. Each change bumps `generation`,
/// so a kept cut knows it is stale.
#[derive(Debug, Default)]
pub(super) struct LayoutChoices {
    stack_active: HashMap<String, String>,
    /// For a stack of the spaces and the files: another child picked, and
    /// whether the files showed then. It shows until the layer moves.
    layer_pick: HashMap<String, (String, bool)>,
    folded: HashSet<String>,
    dragged: HashMap<String, u16>,
    generation: u64,
}

impl LayoutChoices {
    pub(super) fn show(&mut self, stack: &str, child: &str) {
        self.stack_active
            .insert(stack.to_string(), child.to_string());
        self.generation += 1;
    }

    /// Shows `child` of a stack of the spaces and the files while the layer
    /// stays as it is.
    pub(super) fn pick_in_layer(&mut self, stack: &str, child: &str, files_layer: bool) {
        self.layer_pick
            .insert(stack.to_string(), (child.to_string(), files_layer));
        self.generation += 1;
    }

    /// Drops the pick in a layer stack, so the layer's own child shows.
    pub(super) fn clear_layer_pick(&mut self, stack: &str) {
        if self.layer_pick.remove(stack).is_some() {
            self.generation += 1;
        }
    }

    pub(super) fn toggle_fold(&mut self, stack: &str) {
        if !self.folded.remove(stack) {
            self.folded.insert(stack.to_string());
        }
        self.generation += 1;
    }

    pub(super) fn unfold(&mut self, stack: &str) {
        if self.folded.remove(stack) {
            self.generation += 1;
        }
    }

    pub(super) fn drag(&mut self, child: &str, cells: u16) -> bool {
        if self.dragged.get(child) == Some(&cells) {
            return false;
        }
        self.dragged.insert(child.to_string(), cells);
        self.generation += 1;
        true
    }

    /// The sizes dragged so far, by child id.
    pub(super) fn dragged_sizes(&self) -> std::collections::BTreeMap<String, u16> {
        self.dragged
            .iter()
            .map(|(child, cells)| (child.clone(), *cells))
            .collect()
    }

    /// Takes sizes dragged earlier, such as in a past attach.
    pub(super) fn restore_dragged(&mut self, sizes: &std::collections::BTreeMap<String, u16>) {
        self.dragged
            .extend(sizes.iter().map(|(child, cells)| (child.clone(), *cells)));
        self.generation += 1;
    }

    pub(super) fn shown_child(&self, stack: &str) -> Option<&str> {
        self.stack_active.get(stack).map(String::as_str)
    }

    pub(super) fn is_folded(&self, stack: &str) -> bool {
        self.folded.contains(stack)
    }
}

/// The shell's facts a cut depends on, besides the layout and the picks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Parts {
    /// Columns the whole sidebar takes: its width, folded or not.
    pub(super) sidebar: u16,
    /// Rows the tab bar takes.
    pub(super) tab_bar: u16,
    /// Rows the agents' usage takes.
    pub(super) usage: u16,
    /// The files show in place of the spaces.
    pub(super) files_layer: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CutKey {
    area: Rect,
    parts: Parts,
    generation: u64,
}

type Cut = (CutKey, Arc<Resolved>);

/// A chosen layout with its picks and its last cuts.
#[derive(Debug)]
pub(super) struct ShellScreenLayout {
    pub(super) name: String,
    pub(super) layout: Arc<Layout>,
    pub(super) choices: LayoutChoices,
    pub(super) keys: super::layout_keys::LayoutKeys,
    /// The last two cuts. Why two: a frame asks for its own size, and a
    /// surface-size query between frames may ask for another; neither
    /// must evict the other and cut again.
    cuts: Mutex<[Option<Cut>; 2]>,
}

impl ShellScreenLayout {
    pub(super) fn new(name: String, layout: Layout) -> Self {
        let mut choices = LayoutChoices::default();
        // Why another first child shows first: a layout puts first what it
        // is about, and the spaces and files come back when the layer moves.
        for node in layout.every_node() {
            let (Some(stack), Some((spaces, files)), Some(first)) = (
                node.id.as_deref(),
                node.layer_children(),
                node.children()
                    .first()
                    .and_then(|child| child.id.as_deref()),
            ) else {
                continue;
            };
            if first != spaces && first != files {
                choices.pick_in_layer(stack, first, false);
            }
        }
        Self {
            name,
            layout: Arc::new(layout),
            choices,
            keys: super::layout_keys::LayoutKeys::default(),
            cuts: Mutex::new([None, None]),
        }
    }

    /// The layout cut into `area`, kept until the size, a part or a pick
    /// changes.
    /// The colour the layout names for its gaps, if it names one.
    pub(super) fn background(&self) -> Option<ratatui::style::Color> {
        self.layout
            .colors
            .iter()
            .find(|(token, _)| *token == crate::screen_layout::model::Token::Bg)
            .map(|(_, rgb)| {
                ratatui::style::Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, *rgb as u8)
            })
    }

    pub(super) fn cut(&self, area: Rect, parts: Parts) -> Arc<Resolved> {
        let key = CutKey {
            area,
            parts,
            generation: self.choices.generation,
        };
        // Why a poisoned lock is cleared rather than fatal: the cuts are a
        // cache, and cutting again gives the same answer.
        let mut cuts = self
            .cuts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, resolved)) = cuts.iter().flatten().find(|(kept, _)| *kept == key) {
            return Arc::clone(resolved);
        }
        let resolved = Arc::new(resolve(
            &self.layout,
            area,
            &ShellChoices {
                parts,
                layout: &self.layout,
                choices: &self.choices,
            },
        ));
        cuts.swap(0, 1);
        cuts[0] = Some((key, Arc::clone(&resolved)));
        resolved
    }

    /// The overlay `id` cut over `area`. Why not kept: it is cut only while
    /// open, once a frame, and holds a few nodes.
    pub(super) fn cut_overlay(&self, id: &str, area: Rect, parts: Parts) -> Option<Resolved> {
        let overlay = self
            .layout
            .overlays
            .iter()
            .find(|overlay| overlay.id == id)?;
        Some(crate::screen_layout::resolve::resolve_overlay(
            overlay,
            area,
            &ShellChoices {
                parts,
                layout: &self.layout,
                choices: &self.choices,
            },
        ))
    }

    #[cfg(test)]
    pub(super) fn cut_count_for_test(&self) -> usize {
        self.cuts
            .lock()
            .map(|cuts| cuts.iter().flatten().count())
            .unwrap_or(0)
    }
}

struct ShellChoices<'a> {
    parts: Parts,
    layout: &'a Layout,
    choices: &'a LayoutChoices,
}

impl Choices for ShellChoices<'_> {
    fn natural(&self, view: BuiltinView, axis: Axis) -> Option<u16> {
        match (view, axis) {
            (BuiltinView::Sidebar, Axis::Row) => Some(self.parts.sidebar),
            (BuiltinView::Tabs, Axis::Column) => Some(self.parts.tab_bar),
            (BuiltinView::Usage, Axis::Column) => Some(self.parts.usage),
            (BuiltinView::Status | BuiltinView::LayerSwitch, Axis::Column) => Some(1),
            _ => None,
        }
    }

    fn stack_child(&self, stack: &str) -> Option<&str> {
        // Why the layer decides a stack of the spaces and the files: the
        // layer switch and the files key already move between them.
        if let Some((spaces, files)) = self
            .layout
            .find_anywhere(stack)
            .and_then(|node| node.layer_children())
        {
            return Some(match self.choices.layer_pick.get(stack) {
                Some((child, at)) if *at == self.parts.files_layer => child,
                _ if self.parts.files_layer => files,
                _ => spaces,
            });
        }
        self.choices.shown_child(stack)
    }

    fn folded(&self, stack: &str) -> bool {
        self.choices.is_folded(stack)
    }

    fn dragged(&self, child: &str) -> Option<u16> {
        self.choices.dragged.get(child).copied()
    }
}

/// The shell's regions in a cut: the whole sidebar or the space list, the
/// tab bar and the terminals. The files region is the caller's to place.
pub(super) fn shell_regions(resolved: &Resolved) -> ClientShellLayout {
    ClientShellLayout {
        sidebar: resolved
            .builtin(BuiltinView::Sidebar)
            .or_else(|| resolved.builtin(BuiltinView::Spaces))
            .unwrap_or_default(),
        tab_bar: resolved.builtin(BuiltinView::Tabs).unwrap_or_default(),
        mobile_header: Rect::default(),
        pane_surface: resolved.builtin(BuiltinView::Main).unwrap_or_default(),
        files_region: None,
        files_divider: Rect::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, SidebarCollapsedModeConfig, TabBarPositionConfig};
    use crate::screen_layout::model::{Client, ViewRef};
    use crate::screen_layout::store::read_layout;

    fn default_for(position: TabBarPositionConfig) -> ShellScreenLayout {
        let text = match position {
            TabBarPositionConfig::Top => DEFAULT_TOP,
            TabBarPositionConfig::Bottom => DEFAULT_BOTTOM,
        };
        ShellScreenLayout::new(
            "default".into(),
            read_layout(text, Client::Terminal, &[]).expect("default layout"),
        )
    }

    /// The same region, or both empty. Why empty rects count as equal: the
    /// fixed arrangement keeps a place for a part with no room, and a cut
    /// leaves it out; no caller reads where an empty part sits.
    fn same(old: Rect, new: Rect) -> bool {
        old == new || (old.is_empty() && new.is_empty())
    }

    #[test]
    fn every_other_built_in_layout_reads_and_draws_all_its_parts_in_the_terminal() {
        use crate::screen_layout::model::{BuiltinView, Client, ViewRef};
        for (name, text) in PRESETS {
            let layout = crate::screen_layout::store::read_layout(text, Client::Terminal, &[])
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            assert!(
                layout.root.holds(&ViewRef::Builtin(BuiltinView::Main)),
                "{name}"
            );
            assert!(layout.title.is_some(), "{name}: the menu shows it");
            let full = crate::screen_layout::parse::parse_layout(text).expect("parses");
            assert_eq!(
                full.left_out(Client::Terminal),
                Vec::<String>::new(),
                "{name}"
            );
        }
    }

    #[test]
    fn the_default_layouts_place_the_parts_where_the_fixed_arrangement_does() {
        for position in [TabBarPositionConfig::Top, TabBarPositionConfig::Bottom] {
            for mode in [
                SidebarCollapsedModeConfig::Compact,
                SidebarCollapsedModeConfig::Hidden,
            ] {
                for hide_single in [false, true] {
                    let mut config = Config::default();
                    config.ui.tab_bar_position = position;
                    config.ui.sidebar_collapsed_mode = mode;
                    config.ui.hide_tab_bar_when_single_tab = hide_single;
                    config.ui.mobile_width_threshold = 0;
                    let shell = super::super::ClientShellConfig::from_config(&config);
                    let layout = default_for(position);
                    for cols in [1u16, 2, 5, 19, 40, 80, 200] {
                        for rows in [0u16, 1, 2, 3, 24, 60] {
                            for collapsed in [false, true] {
                                for tabs in [0usize, 1, 2] {
                                    for (width, max) in [(26, None), (10, None), (60, Some(48))] {
                                        let old =
                                            shell.layout(cols, rows, collapsed, tabs, width, max);
                                        let parts = Parts {
                                            sidebar: shell
                                                .sidebar_cells(cols, collapsed, width, max),
                                            tab_bar: shell.tab_bar_height(rows, tabs),
                                            usage: 0,
                                            files_layer: false,
                                        };
                                        let new = shell_regions(
                                            &layout.cut(Rect::new(0, 0, cols, rows), parts),
                                        );
                                        let case = format!(
                                            "{position:?} {mode:?} hide={hide_single} \
                                             {cols}x{rows} collapsed={collapsed} \
                                             tabs={tabs} width={width} max={max:?}"
                                        );
                                        assert!(same(old.sidebar, new.sidebar), "sidebar {case}");
                                        assert!(same(old.tab_bar, new.tab_bar), "tabs {case}");
                                        assert!(
                                            same(old.pane_surface, new.pane_surface),
                                            "surface {case}: {:?} {:?}",
                                            old.pane_surface,
                                            new.pane_surface
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_cut_is_kept_until_the_size_a_part_or_a_pick_changes() {
        let mut layout = ShellScreenLayout::new(
            "stack".into(),
            read_layout(
                "[root]\ntype = \"row\"\nchildren = [\n  { type = \"stack\", id = \"side\", tabs = true, collapsible = true, children = [\n    { id = \"a\", view = \"x.a\" },\n    { id = \"b\", view = \"x.b\" },\n  ] },\n  { view = \"builtin:main\" },\n]\n",
                Client::Terminal,
                &[],
            )
            .expect("layout"),
        );
        let area = Rect::new(0, 0, 80, 24);
        let first = layout.cut(area, Parts::default());
        for _ in 0..100 {
            assert!(Arc::ptr_eq(&first, &layout.cut(area, Parts::default())));
        }
        let other = layout.cut(Rect::new(0, 0, 100, 30), Parts::default());
        assert!(Arc::ptr_eq(&first, &layout.cut(area, Parts::default())));
        assert!(Arc::ptr_eq(
            &other,
            &layout.cut(Rect::new(0, 0, 100, 30), Parts::default())
        ));
        assert_eq!(layout.cut_count_for_test(), 2);

        layout.choices.show("side", "b");
        let picked = layout.cut(area, Parts::default());
        assert!(!Arc::ptr_eq(&first, &picked));
        assert_eq!(picked.strips[0].active, "b");
    }

    #[test]
    fn a_stack_of_the_spaces_and_the_files_follows_the_layer() {
        let mut layout = ShellScreenLayout::new(
            "layer".into(),
            read_layout(
                "[root]\ntype = \"row\"\nchildren = [\n  { type = \"stack\", id = \"layer\", children = [\n    { id = \"board\", view = \"x.board\" },\n    { id = \"spaces\", view = \"builtin:spaces\" },\n    { id = \"files\", view = \"builtin:files\" },\n  ] },\n  { view = \"builtin:main\" },\n]\n",
                Client::Terminal,
                &[],
            )
            .expect("layout"),
        );
        let area = Rect::new(0, 0, 80, 24);
        let spaces = Parts::default();
        let files = Parts {
            files_layer: true,
            ..Parts::default()
        };
        let board = ViewRef::parse("x.board").expect("view");
        assert!(layout.cut(area, spaces).slot(&board).is_some());
        assert!(layout
            .cut(area, files)
            .builtin(BuiltinView::Files)
            .is_some());
        layout.choices.clear_layer_pick("layer");
        assert!(layout
            .cut(area, spaces)
            .builtin(BuiltinView::Spaces)
            .is_some());
        layout.choices.pick_in_layer("layer", "board", true);
        assert!(layout.cut(area, files).slot(&board).is_some());
        assert!(layout
            .cut(area, spaces)
            .builtin(BuiltinView::Spaces)
            .is_some());
    }
}
