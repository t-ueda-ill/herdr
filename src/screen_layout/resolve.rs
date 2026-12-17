//! A layout cut into terminal cells: where each view, tab strip, draggable
//! boundary and painted frame goes inside a rectangle. Pure: the terminal
//! client calls it when the size or the layout changes and keeps the result.

use ratatui::layout::Rect;

use super::model::{
    Axis, BuiltinView, Layout, Length, Look, Node, NodeKind, Overlay, Side, Size, SlotOptions,
    TabStyle, ViewRef,
};

/// One placed view.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotRegion {
    pub view: ViewRef,
    /// The slot's child indices from the root resolved, as the layout file
    /// lists them; a view placed twice has two.
    pub path: Vec<usize>,
    pub rect: Rect,
    pub options: SlotOptions,
}

/// One tab of a stack's strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StripTab {
    pub child: String,
    pub label: String,
    pub rect: Rect,
}

/// The strip of a stack with tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StripRegion {
    pub stack: String,
    pub rect: Rect,
    pub side: Side,
    pub tabs: Vec<StripTab>,
    pub active: String,
    pub folded: bool,
    pub collapsible: bool,
}

/// A boundary of a resizable row or column. Dragging it sizes `child`, the
/// panel on one side of it, and the growing panels take up the difference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DividerRegion {
    pub child: String,
    pub axis: Axis,
    /// The cell column or row a drag grabs.
    pub rect: Rect,
    /// Whether `rect` is a cell of its own to draw a line in. A border
    /// already marks the boundary otherwise.
    pub line: bool,
    /// Cells `child` takes along `axis` now.
    pub size: u16,
    /// Whether `child` comes after the boundary, so a drag towards it
    /// makes it smaller.
    pub child_after: bool,
    /// Growing panels on the side that does not move, with their sizes now.
    /// A drag keeps these, or they would take up part of the difference
    /// and the boundary would fall behind the pointer.
    pub held: Vec<(String, u16)>,
    pub min: u16,
    pub max: u16,
}

impl DividerRegion {
    /// Cells `child` takes once this boundary, grabbed where it is here, is
    /// dragged to the cell `at` along its axis.
    pub fn dragged_to(&self, at: u16) -> u16 {
        let from = match self.axis {
            Axis::Row => self.rect.x,
            Axis::Column => self.rect.y,
        };
        let (grown, shrunk) = if self.child_after {
            (from, at)
        } else {
            (at, from)
        };
        self.size
            .saturating_add(grown)
            .saturating_sub(shrunk)
            .clamp(self.min, self.max.max(self.min))
    }
}

/// A node with a look to paint: its background, border and title.
#[derive(Clone, Debug, PartialEq)]
pub struct FrameRegion {
    pub rect: Rect,
    pub look: Look,
    pub title: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resolved {
    pub slots: Vec<SlotRegion>,
    pub strips: Vec<StripRegion>,
    pub dividers: Vec<DividerRegion>,
    /// In painting order: outer frames first.
    pub frames: Vec<FrameRegion>,
}

impl Resolved {
    pub fn slot(&self, view: &ViewRef) -> Option<&SlotRegion> {
        self.slots.iter().find(|slot| &slot.view == view)
    }

    pub fn builtin(&self, view: BuiltinView) -> Option<Rect> {
        self.slot(&ViewRef::Builtin(view)).map(|slot| slot.rect)
    }
}

/// What the client decides while cutting: the size a view takes for
/// itself, the child a stack shows, a fold, and a size the user dragged.
pub trait Choices {
    /// Cells `view` takes along `axis`, or `None` to share the rest.
    fn natural(&self, view: BuiltinView, axis: Axis) -> Option<u16>;
    /// The child id a stack shows, by the user's choice.
    fn stack_child(&self, stack: &str) -> Option<&str>;
    fn folded(&self, stack: &str) -> bool;
    /// Cells the user dragged a resizable panel to.
    fn dragged(&self, child: &str) -> Option<u16>;
}

/// Cuts `layout` into `area`.
pub fn resolve(layout: &Layout, area: Rect, choices: &dyn Choices) -> Resolved {
    let mut out = Resolved::default();
    node(&layout.root, area, choices, &mut Vec::new(), &mut out);
    out
}

/// Cuts an open overlay: a framed panel of its percent size, centred.
pub fn resolve_overlay(overlay: &Overlay, area: Rect, choices: &dyn Choices) -> Resolved {
    let width = percent_of(area.width, overlay.width).max(4);
    let height = percent_of(area.height, overlay.height).max(3);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width.min(area.width),
        height.min(area.height),
    );
    let mut out = Resolved::default();
    out.frames.push(FrameRegion {
        rect,
        look: Look {
            border: Some(super::model::Border {
                width: 1.,
                color: super::model::Paint::Token(super::model::Token::Border),
                edges: super::model::Edges::ALL,
            }),
            ..Look::default()
        },
        title: overlay.title.clone(),
    });
    node(
        &overlay.root,
        inset(rect, 1, 1, 1, 1),
        choices,
        &mut Vec::new(),
        &mut out,
    );
    out
}

fn percent_of(cells: u16, percent: f32) -> u16 {
    // Why the cast is safe: the product is at most `cells`.
    (f32::from(cells) * percent / 100.).round() as u16
}

fn node(node: &Node, area: Rect, choices: &dyn Choices, path: &mut Vec<usize>, out: &mut Resolved) {
    if node.hidden || area.width == 0 || area.height == 0 {
        return;
    }
    let inner = paint(node, area, out);
    match &node.kind {
        NodeKind::Slot(view, options) => out.slots.push(SlotRegion {
            view: view.clone(),
            path: path.clone(),
            rect: inner,
            options: options.clone(),
        }),
        NodeKind::Split {
            axis,
            children,
            gap,
            resizable,
        } => split(*axis, children, *gap, *resizable, inner, choices, path, out),
        NodeKind::Stack { .. } => stack(node, inner, choices, path, out),
    }
}

/// Records the node's frame when it has a look, and returns what is left
/// inside its border and padding.
fn paint(node: &Node, area: Rect, out: &mut Resolved) -> Rect {
    let look = node.look;
    let edges = look.border.map(|border| border.edges).unwrap_or_default();
    if look.background.is_some() || look.border.is_some() {
        out.frames.push(FrameRegion {
            rect: area,
            look,
            title: node.title.clone().filter(|_| edges.top),
        });
    }
    let (vertical, horizontal) = look.padding;
    let pad_x = Length::Px(horizontal).cells(Axis::Row);
    let pad_y = Length::Px(vertical).cells(Axis::Column);
    inset(
        area,
        u16::from(edges.top).saturating_add(pad_y),
        u16::from(edges.right).saturating_add(pad_x),
        u16::from(edges.bottom).saturating_add(pad_y),
        u16::from(edges.left).saturating_add(pad_x),
    )
}

fn inset(area: Rect, top: u16, right: u16, bottom: u16, left: u16) -> Rect {
    let width = area.width.saturating_sub(left).saturating_sub(right);
    let height = area.height.saturating_sub(top).saturating_sub(bottom);
    Rect::new(
        area.x.saturating_add(left.min(area.width)),
        area.y.saturating_add(top.min(area.height)),
        width,
        height,
    )
}

fn along(rect: Rect, axis: Axis) -> u16 {
    match axis {
        Axis::Row => rect.width,
        Axis::Column => rect.height,
    }
}

fn cut(area: Rect, axis: Axis, offset: u16, length: u16) -> Rect {
    match axis {
        Axis::Row => Rect::new(area.x + offset, area.y, length, area.height),
        Axis::Column => Rect::new(area.x, area.y + offset, area.width, length),
    }
}

/// How a child takes its part along its parent's axis.
enum Want {
    Fixed(u16),
    Grow(f32),
}

fn want(child: &Node, axis: Axis, resizable: bool, choices: &dyn Choices) -> Want {
    // Why before the size: a folded stack is its strip and nothing more,
    // as the window draws it.
    if is_folded(child, choices) {
        return Want::Fixed(strip_extent(child, axis));
    }
    if resizable {
        if let Some(cells) = child.id.as_deref().and_then(|id| choices.dragged(id)) {
            return Want::Fixed(cells);
        }
    }
    match child.size {
        Some(Size::Px(px)) => Want::Fixed(Length::Px(px).cells(axis)),
        Some(Size::Cells(cells)) => Want::Fixed(cells),
        Some(Size::Weight(weight)) => Want::Grow(weight),
        None => match &child.kind {
            NodeKind::Slot(ViewRef::Builtin(view), _) => match choices.natural(*view, axis) {
                Some(cells) => Want::Fixed(cells),
                None => Want::Grow(1.),
            },
            _ => Want::Grow(1.),
        },
    }
}

fn clamp(child: &Node, axis: Axis, cells: u16) -> u16 {
    let min = child.min.map_or(0, |min| min.cells(axis));
    let max = child.max.map_or(u16::MAX, |max| max.cells(axis)).max(min);
    cells.clamp(min, max)
}

// Why allowed: the split's own fields come apart as they are matched, and
// a struct only to carry them here would add a type for one call.
#[allow(clippy::too_many_arguments)]
fn split(
    axis: Axis,
    children: &[Node],
    gap: f32,
    resizable: bool,
    area: Rect,
    choices: &dyn Choices,
    path: &mut Vec<usize>,
    out: &mut Resolved,
) {
    let (places, shown): (Vec<usize>, Vec<&Node>) = children
        .iter()
        .enumerate()
        .filter(|(_, child)| !child.hidden)
        .unzip();
    if shown.is_empty() {
        return;
    }
    let gap = Length::Px(gap).cells(axis);
    let total = along(area, axis);
    let gaps = gap.saturating_mul(u16::try_from(shown.len() - 1).unwrap_or(u16::MAX));
    let mut free = total.saturating_sub(gaps);
    let wants: Vec<Want> = shown
        .iter()
        .map(|child| want(child, axis, resizable, choices))
        .collect();
    let mut sizes = vec![0u16; shown.len()];
    let min_of = |index: usize| shown[index].min.map_or(0, |min| min.cells(axis));
    // Why the growing children's minimums are set aside first: taken in
    // order, earlier children would eat room a later one's minimum needs.
    let mut grow_reserve: u16 = (0..shown.len())
        .filter(|&index| matches!(wants[index], Want::Grow(_)))
        .fold(0u16, |sum, index| sum.saturating_add(min_of(index)));
    for (index, wanted) in wants.iter().enumerate() {
        if let Want::Fixed(cells) = wanted {
            let room = free
                .saturating_sub(grow_reserve)
                .max(min_of(index).min(free));
            let cells = clamp(shown[index], axis, *cells).min(room);
            sizes[index] = cells;
            free -= cells;
        }
    }
    let grow_of = |index: usize| match wants[index] {
        Want::Grow(weight) => weight,
        Want::Fixed(_) => 0.,
    };
    let growing: Vec<usize> = (0..shown.len())
        .filter(|&index| matches!(wants[index], Want::Grow(_)))
        .collect();
    // Why pinned first: a child whose share falls under its minimum takes
    // the minimum, and the others share what is left evenly by weight.
    let mut pinned = vec![false; shown.len()];
    loop {
        let open: Vec<usize> = growing.iter().copied().filter(|&i| !pinned[i]).collect();
        let held = growing
            .iter()
            .filter(|&&i| pinned[i])
            .fold(0u16, |sum, &i| sum.saturating_add(min_of(i)));
        let left = f32::from(free.saturating_sub(held));
        let weight: f32 = open.iter().map(|&i| grow_of(i)).sum();
        let mut more = false;
        for &i in &open {
            let share = if weight > 0. {
                left * grow_of(i) / weight
            } else {
                0.
            };
            if share < f32::from(min_of(i)) {
                pinned[i] = true;
                more = true;
            }
        }
        if !more {
            break;
        }
    }
    for &index in growing.iter().filter(|&&i| pinned[i]) {
        let cells = clamp(shown[index], axis, min_of(index)).min(free);
        sizes[index] = cells;
        free -= cells;
    }
    let open: Vec<usize> = growing.iter().copied().filter(|&i| !pinned[i]).collect();
    let weight: f32 = open.iter().map(|&i| grow_of(i)).sum();
    grow_reserve = open
        .iter()
        .fold(0u16, |sum, &i| sum.saturating_add(min_of(i)));
    let share = free;
    for (position, &index) in open.iter().enumerate() {
        grow_reserve = grow_reserve.saturating_sub(min_of(index));
        let room = free.saturating_sub(grow_reserve);
        // Why the last takes what is left: rounding must not leave a gap.
        let cells = if position + 1 == open.len() {
            free
        } else {
            // Why the cast is safe: the result is at most `share`.
            ((f32::from(share) * grow_of(index) / weight).round() as u16).min(room)
        };
        let cells = clamp(shown[index], axis, cells).min(room.max(min_of(index).min(free)));
        sizes[index] = cells;
        free -= cells;
    }
    let boundaries = Boundaries {
        axis,
        shown: &shown,
        wants: &wants,
        sizes: &sizes,
        spare: free,
        choices,
    };
    let mut offset = 0u16;
    for (index, child) in shown.iter().enumerate() {
        let mut rect = cut(area, axis, offset, sizes[index]);
        let boundary = if resizable {
            boundaries.after(index, gap)
        } else {
            None
        };
        if let Some((at, divider)) = boundary {
            // Why only then: a line with no cell of its own would cover the
            // last cell of what the panel shows.
            if divider.line && at < sizes[index] {
                rect = cut(area, axis, offset, sizes[index] - 1);
            }
            out.dividers.push(DividerRegion {
                rect: cut(area, axis, offset + at, 1),
                ..divider
            });
        }
        path.push(places[index]);
        node(child, rect, choices, path, out);
        path.pop();
        offset = offset.saturating_add(sizes[index]).saturating_add(gap);
    }
}

/// The children of a resizable row or column as they were cut.
struct Boundaries<'a> {
    axis: Axis,
    shown: &'a [&'a Node],
    wants: &'a [Want],
    sizes: &'a [u16],
    /// Cells no child took.
    spare: u16,
    choices: &'a dyn Choices,
}

impl Boundaries<'_> {
    fn grows(&self, index: usize) -> bool {
        matches!(self.wants[index], Want::Grow(_))
    }

    /// Whether the child takes the size its view or its fold asks for, such
    /// as the tab bar's one row, which a drag does not change.
    fn keeps_its_size(&self, index: usize) -> bool {
        let child = self.shown[index];
        let dragged = child.id.as_deref().and_then(|id| self.choices.dragged(id));
        is_folded(child, self.choices)
            || (dragged.is_none() && child.size.is_none() && !self.grows(index))
    }

    /// The child the boundary after `index` sizes, and whether it is the
    /// one after it. Why a growing panel must be on the other side: it
    /// takes up the difference, so the boundary stays under the pointer.
    fn sized_by(&self, index: usize) -> Option<(usize, bool)> {
        let next = index + 1;
        let grows_before = (0..next).any(|at| self.grows(at));
        let grows_after = (next..self.shown.len()).any(|at| self.grows(at));
        let takes = |at: usize| self.shown[at].id.is_some() && !self.keeps_its_size(at);
        // Why only the one before with blank room: the blank is at the end,
        // so the panels after it move along, while a panel after it would
        // grow into the blank and leave the boundary where it was.
        let choices = if self.spare > 0 {
            vec![(index, false, takes(index))]
        } else {
            // Why the panels with a size first: the growing ones keep
            // filling the room when the terminal is resized.
            vec![
                (
                    index,
                    false,
                    takes(index) && !self.grows(index) && grows_after,
                ),
                (next, true, takes(next) && !self.grows(next) && grows_before),
                (index, false, takes(index) && grows_after),
                (next, true, takes(next) && grows_before),
                (index, false, takes(index) && !grows_before && !grows_after),
            ]
        };
        choices
            .into_iter()
            .find(|&(sized, after, ok)| ok && self.can_hold(index, sized, after))
            .map(|(sized, after, _)| (sized, after))
    }

    /// The growing panels on the side of the boundary after `index` that
    /// does not move: the side of `sized`, other than `sized`.
    fn still(&self, index: usize, sized: usize, child_after: bool) -> Vec<usize> {
        (0..self.shown.len())
            .filter(|&at| at != sized && self.grows(at) && (at <= index) != child_after)
            .collect()
    }

    /// Whether a drag can hold every growing panel that must not move. Why
    /// one without an id fails: nothing can name it to keep its size, and
    /// it would take up part of the drag.
    fn can_hold(&self, index: usize, sized: usize, child_after: bool) -> bool {
        self.still(index, sized, child_after)
            .into_iter()
            .all(|at| self.shown[at].id.is_some())
    }

    /// The boundary after `index` and its cell from that child's start.
    fn after(&self, index: usize, gap: u16) -> Option<(u16, DividerRegion)> {
        let next = index + 1;
        if next >= self.shown.len() || self.sizes[index] == 0 || self.sizes[next] == 0 {
            return None;
        }
        let (sized, child_after) = self.sized_by(index)?;
        let child = self.shown[sized];
        let size = self.sizes[sized];
        let edges = |at: usize| {
            self.shown[at]
                .look
                .border
                .map(|border| border.edges)
                .unwrap_or_default()
        };
        let (near, far) = match self.axis {
            Axis::Row => (edges(index).right, edges(next).left),
            Axis::Column => (edges(index).bottom, edges(next).top),
        };
        let last = self.sizes[index] - 1;
        let (at, line) = if near {
            (last, false)
        } else if far {
            (self.sizes[index].saturating_add(gap), false)
        } else if gap > 0 {
            (self.sizes[index], true)
        } else {
            (last, true)
        };
        let least = |at: usize| {
            self.shown[at]
                .min
                .map_or(1, |min| min.cells(self.axis).max(1))
        };
        let room = (0..self.shown.len())
            .filter(|&at| at != sized && self.grows(at) && (at <= index) == child_after)
            .fold(self.spare, |sum, at| {
                sum.saturating_add(self.sizes[at].saturating_sub(least(at)))
            });
        let held = self
            .still(index, sized, child_after)
            .into_iter()
            .filter_map(|at| Some((self.shown[at].id.clone()?, self.sizes[at])))
            .collect();
        let declared = child.max.map_or(u16::MAX, |max| max.cells(self.axis));
        Some((
            at,
            DividerRegion {
                child: child.id.clone()?,
                axis: self.axis,
                rect: Rect::default(),
                line,
                size,
                child_after,
                held,
                min: least(sized),
                max: declared.min(size.saturating_add(room)),
            },
        ))
    }
}

fn is_folded(node: &Node, choices: &dyn Choices) -> bool {
    matches!(
        node.kind,
        NodeKind::Stack {
            collapsible: true,
            ..
        }
    ) && node.id.as_deref().is_some_and(|id| choices.folded(id))
}

fn tab_label(child: &Node, style: TabStyle) -> String {
    let title = child
        .title
        .clone()
        .or_else(|| child.id.clone())
        .unwrap_or_default();
    match (style, &child.icon) {
        (TabStyle::Icons, Some(icon)) => icon.clone(),
        _ => title,
    }
}

/// Cells the strip of a stack takes across its side.
fn strip_extent(node: &Node, axis: Axis) -> u16 {
    let NodeKind::Stack {
        children,
        tab_style,
        tab_side,
        ..
    } = &node.kind
    else {
        return 0;
    };
    match tab_side {
        Side::Top | Side::Bottom => match axis {
            Axis::Column => 1,
            Axis::Row => children
                .iter()
                .filter(|child| !child.hidden)
                .map(|child| label_width(&tab_label(child, *tab_style)).saturating_add(2))
                .fold(0u16, u16::saturating_add),
        },
        Side::Left | Side::Right => match axis {
            Axis::Row => children
                .iter()
                .filter(|child| !child.hidden)
                .map(|child| label_width(&tab_label(child, *tab_style)))
                .max()
                .unwrap_or(0)
                .saturating_add(2),
            Axis::Column => u16::try_from(children.iter().filter(|child| !child.hidden).count())
                .unwrap_or(u16::MAX),
        },
    }
}

fn label_width(label: &str) -> u16 {
    u16::try_from(unicode_width::UnicodeWidthStr::width(label)).unwrap_or(u16::MAX)
}

/// Runs `draw` with `child`'s index in `children` on the path.
fn within(
    children: &[Node],
    child: &Node,
    path: &mut Vec<usize>,
    draw: impl FnOnce(&mut Vec<usize>),
) {
    let index = children
        .iter()
        .position(|other| std::ptr::eq(other, child))
        .unwrap_or_default();
    path.push(index);
    draw(path);
    path.pop();
}

fn stack(
    stack: &Node,
    area: Rect,
    choices: &dyn Choices,
    path: &mut Vec<usize>,
    out: &mut Resolved,
) {
    let NodeKind::Stack {
        children,
        tabs,
        tab_style,
        tab_side,
        collapsible,
        ..
    } = &stack.kind
    else {
        return;
    };
    let id = stack.id.clone().unwrap_or_default();
    let Some(shown) = stack.stack_child(choices.stack_child(&id)) else {
        return;
    };
    let active = shown.id.clone().unwrap_or_default();
    let folded = is_folded(stack, choices);
    if !tabs {
        within(children, shown, path, |path| {
            node(shown, area, choices, path, out)
        });
        return;
    }
    let (strip, body) = match tab_side {
        Side::Top => (
            Rect::new(area.x, area.y, area.width, 1.min(area.height)),
            inset(area, 1, 0, 0, 0),
        ),
        Side::Bottom => (
            Rect::new(
                area.x,
                area.y + area.height.saturating_sub(1),
                area.width,
                1.min(area.height),
            ),
            inset(area, 0, 0, 1, 0),
        ),
        Side::Left | Side::Right => {
            let width = strip_extent(stack, Axis::Row).min(area.width);
            if *tab_side == Side::Left {
                (
                    Rect::new(area.x, area.y, width, area.height),
                    inset(area, 0, 0, 0, width),
                )
            } else {
                (
                    Rect::new(
                        area.right().saturating_sub(width),
                        area.y,
                        width,
                        area.height,
                    ),
                    inset(area, 0, width, 0, 0),
                )
            }
        }
    };
    let mut tabs_out = Vec::new();
    let mut offset = 0u16;
    for child in children.iter().filter(|child| !child.hidden) {
        let label = tab_label(child, *tab_style);
        let rect = match tab_side {
            Side::Top | Side::Bottom => {
                let width = label_width(&label).saturating_add(2);
                let rect = Rect::new(
                    strip.x + offset.min(strip.width),
                    strip.y,
                    width.min(strip.width.saturating_sub(offset)),
                    strip.height,
                );
                offset = offset.saturating_add(width);
                rect
            }
            Side::Left | Side::Right => {
                let rect = Rect::new(
                    strip.x,
                    strip.y + offset.min(strip.height),
                    strip.width,
                    1.min(strip.height.saturating_sub(offset)),
                );
                offset = offset.saturating_add(1);
                rect
            }
        };
        tabs_out.push(StripTab {
            child: child.id.clone().unwrap_or_default(),
            label,
            rect,
        });
    }
    out.strips.push(StripRegion {
        stack: id,
        rect: strip,
        side: *tab_side,
        tabs: tabs_out,
        active,
        folded,
        collapsible: *collapsible,
    });
    if !folded {
        within(children, shown, path, |path| {
            node(shown, body, choices, path, out)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen_layout::parse::parse_layout;

    #[derive(Default)]
    struct Plain {
        natural: Vec<(BuiltinView, Axis, u16)>,
        stack: Vec<(&'static str, &'static str)>,
        folded: Vec<&'static str>,
        dragged: Vec<(&'static str, u16)>,
    }

    impl Choices for Plain {
        fn natural(&self, view: BuiltinView, axis: Axis) -> Option<u16> {
            self.natural
                .iter()
                .find(|(v, a, _)| *v == view && *a == axis)
                .map(|(_, _, cells)| *cells)
        }
        fn stack_child(&self, stack: &str) -> Option<&str> {
            self.stack
                .iter()
                .find(|(s, _)| *s == stack)
                .map(|(_, child)| *child)
        }
        fn folded(&self, stack: &str) -> bool {
            self.folded.contains(&stack)
        }
        fn dragged(&self, child: &str) -> Option<u16> {
            self.dragged
                .iter()
                .find(|(id, _)| *id == child)
                .map(|(_, cells)| *cells)
        }
    }

    fn cut_up(text: &str, width: u16, height: u16, choices: &Plain) -> Resolved {
        let layout = parse_layout(text).expect("parses");
        resolve(&layout, Rect::new(0, 0, width, height), choices)
    }

    fn rect_of(resolved: &Resolved, view: &str) -> Rect {
        resolved
            .slot(&ViewRef::parse(view).expect("view"))
            .map(|slot| slot.rect)
            .unwrap_or_else(|| panic!("{view} is not placed"))
    }

    #[test]
    fn a_row_gives_fixed_children_their_cells_and_the_rest_to_the_growing() {
        let resolved = cut_up(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"builtin:spaces\", size = { cells = 26 } },\n  { view = \"builtin:main\" },\n  { view = \"a.b\", size = { px = 160 } },\n]\n",
            120,
            40,
            &Plain::default(),
        );
        assert_eq!(
            rect_of(&resolved, "builtin:spaces"),
            Rect::new(0, 0, 26, 40)
        );
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(26, 0, 74, 40));
        assert_eq!(rect_of(&resolved, "a.b"), Rect::new(100, 0, 20, 40));
    }

    #[test]
    fn weights_share_what_is_left_and_the_last_takes_the_rounding() {
        let resolved = cut_up(
            "[root]\ntype = \"column\"\nchildren = [\n  { view = \"a.b\", size = { weight = 1 } },\n  { view = \"builtin:main\", size = { weight = 2 } },\n]\n",
            10,
            10,
            &Plain::default(),
        );
        assert_eq!(rect_of(&resolved, "a.b").height, 3);
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(0, 3, 10, 7));
    }

    #[test]
    fn limits_hold_and_hidden_children_take_no_room() {
        let resolved = cut_up(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"a.b\", size = { cells = 50 }, max = { cells = 30 } },\n  { view = \"a.c\", hidden = true },\n  { view = \"builtin:main\", min = { cells = 5 } },\n]\n",
            40,
            5,
            &Plain::default(),
        );
        assert_eq!(rect_of(&resolved, "a.b").width, 30);
        assert!(resolved
            .slot(&ViewRef::parse("a.c").expect("view"))
            .is_none());
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(30, 0, 10, 5));
    }

    #[test]
    fn a_view_that_sizes_itself_takes_what_the_client_says() {
        let choices = Plain {
            natural: vec![(BuiltinView::Tabs, Axis::Column, 1)],
            ..Plain::default()
        };
        let resolved = cut_up(
            "[root]\ntype = \"column\"\nchildren = [\n  { view = \"builtin:tabs\" },\n  { view = \"builtin:main\" },\n]\n",
            30,
            10,
            &choices,
        );
        assert_eq!(rect_of(&resolved, "builtin:tabs"), Rect::new(0, 0, 30, 1));
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(0, 1, 30, 9));
    }

    #[test]
    fn a_gap_parts_the_children() {
        let resolved = cut_up(
            "[root]\ntype = \"row\"\ngap = 8\nchildren = [\n  { view = \"a.b\", size = { cells = 4 } },\n  { view = \"builtin:main\" },\n]\n",
            20,
            3,
            &Plain::default(),
        );
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(5, 0, 15, 3));
    }

    const STACK: &str = "[root]\ntype = \"row\"\nchildren = [\n  { type = \"stack\", id = \"side\", tabs = true, collapsible = true, active = \"queue\", size = { cells = 20 }, children = [\n    { id = \"queue\", title = \"Queue\", view = \"a.q\" },\n    { id = \"prs\", title = \"PRs\", icon = \"⇅\", view = \"a.p\" },\n  ] },\n  { view = \"builtin:main\" },\n]\n";

    #[test]
    fn a_stack_with_tabs_draws_a_strip_and_its_chosen_child_below() {
        let resolved = cut_up(STACK, 60, 20, &Plain::default());
        let strip = &resolved.strips[0];
        assert_eq!(strip.rect, Rect::new(0, 0, 20, 1));
        assert_eq!(strip.active, "queue");
        let labels: Vec<_> = strip.tabs.iter().map(|tab| tab.label.as_str()).collect();
        assert_eq!(labels, vec!["Queue", "PRs"]);
        assert_eq!(strip.tabs[1].rect, Rect::new(7, 0, 5, 1));
        assert_eq!(rect_of(&resolved, "a.q"), Rect::new(0, 1, 20, 19));
        assert!(resolved
            .slot(&ViewRef::parse("a.p").expect("view"))
            .is_none());

        let chosen = Plain {
            stack: vec![("side", "prs")],
            ..Plain::default()
        };
        let resolved = cut_up(STACK, 60, 20, &chosen);
        assert_eq!(resolved.strips[0].active, "prs");
        assert_eq!(rect_of(&resolved, "a.p"), Rect::new(0, 1, 20, 19));
    }

    #[test]
    fn a_folded_stack_keeps_its_strip_and_gives_the_rest_away() {
        let folded = Plain {
            folded: vec!["side"],
            ..Plain::default()
        };
        let text = STACK
            .replace("type = \"row\"", "type = \"column\"")
            .replace("size = { cells = 20 }, ", "");
        let resolved = cut_up(&text, 60, 20, &folded);
        assert!(resolved.strips[0].folded);
        assert_eq!(resolved.strips[0].rect, Rect::new(0, 0, 60, 1));
        assert!(resolved
            .slot(&ViewRef::parse("a.q").expect("view"))
            .is_none());
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(0, 1, 60, 19));
    }

    #[test]
    fn a_folded_stack_in_a_row_keeps_its_tabs_whatever_its_size() {
        let folded = Plain {
            folded: vec!["side"],
            ..Plain::default()
        };
        let resolved = cut_up(STACK, 60, 20, &folded);
        assert_eq!(resolved.strips[0].rect, Rect::new(0, 0, 12, 1));
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(12, 0, 48, 20));
        let no_size = STACK.replace("size = { cells = 20 }, ", "");
        let resolved = cut_up(&no_size, 60, 20, &folded);
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(12, 0, 48, 20));
    }

    #[test]
    fn icon_tabs_on_the_left_take_a_narrow_column() {
        let text = STACK.replace(
            "collapsible = true,",
            "collapsible = true, tab_style = \"icons\", tab_side = \"left\",",
        );
        let text = text.replace(
            "{ id = \"queue\", title = \"Queue\",",
            "{ id = \"queue\", title = \"Queue\", icon = \"●\",",
        );
        let resolved = cut_up(&text, 60, 20, &Plain::default());
        assert_eq!(resolved.strips[0].rect, Rect::new(0, 0, 3, 20));
        assert_eq!(resolved.strips[0].tabs[1].rect, Rect::new(0, 1, 3, 1));
        assert_eq!(rect_of(&resolved, "a.q"), Rect::new(3, 0, 17, 20));
    }

    #[test]
    fn a_border_and_padding_inset_the_content_and_the_title_rides_the_top() {
        let resolved = cut_up(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"a.b\", title = \"Queue\", size = { cells = 20 }, border = { width = 1, color = \"border\" }, padding = [0, 8] },\n  { view = \"builtin:main\" },\n]\n",
            60,
            10,
            &Plain::default(),
        );
        assert_eq!(resolved.frames[0].rect, Rect::new(0, 0, 20, 10));
        assert_eq!(resolved.frames[0].title.as_deref(), Some("Queue"));
        assert_eq!(rect_of(&resolved, "a.b"), Rect::new(2, 1, 16, 8));
    }

    #[test]
    fn a_later_childs_minimum_is_kept_before_the_earlier_ones_take_their_share() {
        let resolved = cut_up(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"a.a\" },\n  { view = \"a.b\" },\n  { view = \"builtin:main\", min = { cells = 50 } },\n]\n",
            100,
            10,
            &Plain::default(),
        );
        assert_eq!(rect_of(&resolved, "builtin:main").width, 50);
        assert_eq!(
            rect_of(&resolved, "a.a").width + rect_of(&resolved, "a.b").width,
            50
        );
    }

    #[test]
    fn a_fixed_panel_leaves_the_growing_childs_minimum() {
        let resolved = cut_up(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"a.a\", size = { cells = 80 } },\n  { view = \"builtin:main\", min = { cells = 40 } },\n]\n",
            100,
            10,
            &Plain::default(),
        );
        assert_eq!(rect_of(&resolved, "a.a").width, 60);
        assert_eq!(rect_of(&resolved, "builtin:main").width, 40);
    }

    #[test]
    fn padding_too_large_for_the_screen_leaves_an_empty_region() {
        let resolved = cut_up(
            "[root]\ntype = \"row\"\nchildren = [\n  { view = \"a.b\", size = { cells = 20 }, border = { width = 1, color = \"border\" }, padding = [4294967295, 4294967295] },\n  { view = \"builtin:main\" },\n]\n",
            60,
            10,
            &Plain::default(),
        );
        let region = rect_of(&resolved, "a.b");
        assert!(region.is_empty(), "{region:?}");
    }

    #[test]
    fn a_resizable_row_offers_its_boundaries_and_takes_dragged_sizes() {
        let text = "[root]\ntype = \"row\"\nresizable = true\nchildren = [\n  { id = \"side\", view = \"builtin:spaces\", size = { cells = 26 }, min = { cells = 18 }, max = { cells = 40 } },\n  { id = \"work\", view = \"builtin:main\" },\n]\n";
        let resolved = cut_up(text, 100, 30, &Plain::default());
        assert_eq!(
            resolved.dividers,
            vec![DividerRegion {
                child: "side".into(),
                axis: Axis::Row,
                rect: Rect::new(25, 0, 1, 30),
                line: true,
                size: 26,
                child_after: false,
                held: Vec::new(),
                min: 18,
                max: 40,
            }]
        );
        let dragged = Plain {
            dragged: vec![("side", 33)],
            ..Plain::default()
        };
        let resolved = cut_up(text, 100, 30, &dragged);
        assert_eq!(rect_of(&resolved, "builtin:main"), Rect::new(33, 0, 67, 30));
    }

    #[test]
    fn a_boundary_sizes_the_side_away_from_the_growing_panel() {
        let text = "[root]\ntype = \"row\"\nresizable = true\nchildren = [\n  { id = \"work\", view = \"builtin:main\", min = { cells = 30 } },\n  { id = \"notes\", view = \"a.b\", size = { cells = 20 } },\n  { id = \"todo\", view = \"a.c\", size = { cells = 20 } },\n]\n";
        let resolved = cut_up(text, 100, 30, &Plain::default());
        let at: Vec<(&str, u16, bool)> = resolved
            .dividers
            .iter()
            .map(|d| (d.child.as_str(), d.rect.x, d.child_after))
            .collect();
        assert_eq!(at, vec![("notes", 59, true), ("todo", 79, true)]);
        let notes = &resolved.dividers[0];
        assert_eq!(notes.dragged_to(49), 30);
        assert_eq!(notes.dragged_to(0), 50, "the terminals keep their minimum");
        let wider = Plain {
            dragged: vec![("notes", 30)],
            ..Plain::default()
        };
        let resolved = cut_up(text, 100, 30, &wider);
        assert_eq!(resolved.dividers[0].rect.x, 49);
    }

    /// Drags the boundary after the child `index` to `to`, and cuts again.
    fn drag_boundary(text: &str, index: usize, to: u16) -> Resolved {
        let before = cut_up(text, 100, 30, &Plain::default());
        let divider = &before.dividers[index];
        let mut dragged: Vec<(&'static str, u16)> = Vec::new();
        for (child, cells) in divider
            .held
            .iter()
            .cloned()
            .chain([(divider.child.clone(), divider.dragged_to(to))])
        {
            dragged.push((Box::leak(child.into_boxed_str()), cells));
        }
        cut_up(
            text,
            100,
            30,
            &Plain {
                dragged,
                ..Plain::default()
            },
        )
    }

    #[test]
    fn a_boundary_among_growing_panels_stays_under_the_pointer_and_moves_no_other() {
        let text = "[root]\ntype = \"row\"\nresizable = true\nchildren = [\n  { id = \"a\", view = \"p.a\" },\n  { id = \"b\", view = \"p.b\" },\n  { id = \"work\", view = \"builtin:main\" },\n]\n";
        let before = cut_up(text, 100, 30, &Plain::default());
        let at = before.dividers[1].rect.x;
        let after = drag_boundary(text, 1, at + 10);
        assert_eq!(after.dividers[1].rect.x, at + 10);
        assert_eq!(after.dividers[0].rect.x, before.dividers[0].rect.x);
    }

    #[test]
    fn a_boundary_before_blank_room_moves_the_panel_before_it() {
        let text = "[root]\ntype = \"row\"\nresizable = true\nchildren = [\n  { id = \"a\", view = \"p.a\", max = { cells = 40 } },\n  { id = \"b\", view = \"builtin:main\", size = { cells = 20 } },\n]\n";
        let before = cut_up(text, 100, 30, &Plain::default());
        assert_eq!(before.dividers[0].child, "a");
        let at = before.dividers[0].rect.x;
        assert_eq!(drag_boundary(text, 0, at - 10).dividers[0].rect.x, at - 10);
    }

    #[test]
    fn a_boundary_that_would_move_a_growing_panel_without_an_id_sizes_the_other_side() {
        let text = "[root]\ntype = \"row\"\nresizable = true\nchildren = [\n  { view = \"builtin:main\" },\n  { id = \"a\", view = \"p.a\" },\n  { id = \"b\", view = \"p.b\" },\n]\n";
        let before = cut_up(text, 100, 30, &Plain::default());
        let divider = before
            .dividers
            .iter()
            .position(|divider| divider.child == "b")
            .expect("the boundary of a and b sizes b");
        let at = before.dividers[divider].rect.x;
        let after = drag_boundary(text, divider, at + 10);
        assert_eq!(after.dividers[divider].rect.x, at + 10);
    }

    #[test]
    fn a_boundary_between_panels_of_set_sizes_drags_both_ways_in_the_blank_space() {
        let text = "[root]\ntype = \"row\"\nresizable = true\nchildren = [\n  { id = \"a\", view = \"p.a\", size = { cells = 20 } },\n  { id = \"work\", view = \"builtin:main\", size = { cells = 60 } },\n]\n";
        for to in [9, 34] {
            assert_eq!(drag_boundary(text, 0, to).dividers[0].rect.x, to);
        }
        let full = text.replace("cells = 60", "cells = 80");
        let smaller = cut_up(
            &full,
            100,
            30,
            &Plain {
                dragged: vec![("a", 10)],
                ..Plain::default()
            },
        );
        assert_eq!(smaller.dividers[0].dragged_to(19), 20, "back to its size");
    }

    #[test]
    fn a_boundary_line_takes_a_cell_of_its_own_unless_a_border_or_gap_marks_it() {
        let cut = |gap: &str, left: &str, right: &str| {
            cut_up(
                &format!("[root]\ntype = \"row\"\nresizable = true\n{gap}\nchildren = [\n  {{ id = \"list\", view = \"a.b\", size = {{ cells = 20 }}{left} }},\n  {{ view = \"builtin:main\"{right} }},\n]\n"),
                100,
                30,
                &Plain::default(),
            )
        };
        let border = |edge: &str| {
            format!(", border = {{ width = 1, color = \"border\", edges = [\"{edge}\"] }}")
        };
        for (resolved, x, line, width) in [
            (cut("", "", ""), 19, true, 19),
            (cut("gap = 8", "", ""), 20, true, 20),
            (cut("", &border("right"), ""), 19, false, 19),
            (cut("", "", &border("left")), 20, false, 20),
        ] {
            let divider = &resolved.dividers[0];
            assert_eq!((divider.rect.x, divider.line), (x, line));
            assert_eq!(rect_of(&resolved, "a.b").width, width);
        }
    }

    #[test]
    fn a_boundary_beside_a_view_of_its_own_height_sizes_the_panel_past_it() {
        let text = "[root]\ntype = \"column\"\nresizable = true\nchildren = [\n  { id = \"tabs\", view = \"builtin:tabs\" },\n  { id = \"work\", view = \"builtin:main\" },\n  { id = \"notes\", view = \"a.b\" },\n  { id = \"status\", view = \"builtin:status\" },\n]\n";
        let thin = Plain {
            natural: vec![
                (BuiltinView::Tabs, Axis::Column, 2),
                (BuiltinView::Status, Axis::Column, 1),
            ],
            ..Plain::default()
        };
        let resolved = cut_up(text, 100, 40, &thin);
        let children: Vec<&str> = resolved.dividers.iter().map(|d| d.child.as_str()).collect();
        assert_eq!(children, vec!["work"]);
        assert_eq!(rect_of(&resolved, "builtin:tabs").height, 2);
    }

    #[test]
    fn an_overlay_is_a_framed_centred_panel_of_its_percent() {
        let layout = parse_layout(
            "[root]\nview = \"builtin:main\"\n[[overlays]]\nid = \"page\"\ntitle = \"Pull requests\"\nwidth = 50\nheight = 50\nroot = { view = \"a.p\" }\n",
        )
        .expect("parses");
        let resolved = resolve_overlay(
            &layout.overlays[0],
            Rect::new(0, 0, 100, 40),
            &Plain::default(),
        );
        assert_eq!(resolved.frames[0].rect, Rect::new(25, 10, 50, 20));
        assert_eq!(resolved.frames[0].title.as_deref(), Some("Pull requests"));
        assert_eq!(rect_of(&resolved, "a.p"), Rect::new(26, 11, 48, 18));
    }
}
