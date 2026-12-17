//! Draws the draggable line under the pointer, or the one being dragged, in
//! the accent color, so every theme shows where a resize can start.
use super::*;
use crossterm::event::{MouseEvent, MouseEventKind};

/// A line the reader can drag to resize something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChromeDivider {
    SidebarWidth,
    SidebarSection,
    Files,
    /// An index into `ShellHitMap::pane_splits` of the frame it was found in.
    PaneSplit(usize),
    /// An index into the dividers of the layout cut presses go to.
    Layout(usize),
}

impl ClientShellState {
    /// The divider whose hit area holds `point`, in the order presses test them.
    fn divider_at(&self, point: (u16, u16)) -> Option<ChromeDivider> {
        if let Some(index) = self
            .layout_dividers()
            .iter()
            .position(|divider| contains(divider.rect, point))
        {
            return Some(ChromeDivider::Layout(index));
        }
        // Why none under it: an open layout overlay takes every press.
        if self.layout_overlay_hits.is_some() {
            return None;
        }
        if contains(self.hits.files_divider, point) {
            return Some(ChromeDivider::Files);
        }
        if contains(self.hits.sidebar_divider, point) {
            return Some(ChromeDivider::SidebarWidth);
        }
        if contains(self.hits.sidebar_section_divider, point) {
            return Some(ChromeDivider::SidebarSection);
        }
        self.hits
            .pane_splits
            .iter()
            .position(|split| contains(split.hit_rect, point))
            .map(ChromeDivider::PaneSplit)
    }

    /// The boundaries a press can drag in the layout, or in its overlay
    /// while one is open.
    fn layout_dividers(&self) -> &[crate::screen_layout::resolve::DividerRegion] {
        self.layout_overlay_hits
            .as_deref()
            .or(self.layout_hits.as_deref())
            .map_or(&[], |cut| &cut.dividers)
    }

    /// Highlights are off while something drawn over the dividers takes the
    /// mouse: an overlay, or a terminal popup, whose own box lines a
    /// highlight would otherwise recolor.
    fn highlight_allowed(&self) -> bool {
        self.overlay.is_none()
            && self.layout_menu.is_none()
            && self.layout_edit.is_none()
            && self.popup_terminal_id.is_none()
            && !self.popup_pending
    }

    /// Hover is also off under a files dialog, whose menu can lie across a
    /// divider and takes the press there.
    fn hover_allowed(&self) -> bool {
        self.highlight_allowed() && self.investigation().is_none_or(|tab| tab.dialog.is_none())
    }

    /// Records the divider under the pointer in the frame just composed.
    /// Why after each frame: a keyboard resize moves a divider away from or
    /// under a still pointer, and the next move compares against this.
    pub(super) fn refresh_divider_hover(&mut self) {
        self.hovered_divider = self.divider_under_pointer();
    }

    /// The divider under the pointer in the current hit map.
    fn divider_under_pointer(&self) -> Option<ChromeDivider> {
        self.divider_pointer
            .filter(|&point| self.hover_allowed() && !self.covered_by_toast(point))
            .and_then(|point| self.divider_at(point))
    }

    /// Why a toast hides the divider under it: a press there goes to the
    /// toast, and its border is drawn with the same line symbols.
    fn covered_by_toast(&self, point: (u16, u16)) -> bool {
        [self.hits.notification_toast, self.hits.upload_progress]
            .into_iter()
            .any(|rect| super::contains(rect, point))
    }

    /// Follows the pointer over the dividers. Why a repaint only on a change:
    /// every pointer move arrives here, and most cross no divider.
    pub(super) fn update_divider_hover(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        let dragging_divider = matches!(
            self.chrome_drag,
            Some(
                ClientChromeDrag::SidebarWidth
                    | ClientChromeDrag::SidebarSection
                    | ClientChromeDrag::FilesDivider
                    | ClientChromeDrag::PaneSplit { .. }
                    | ClientChromeDrag::LayoutDivider(_)
            )
        );
        match mouse.kind {
            MouseEventKind::Moved => self.divider_pointer = Some((mouse.column, mouse.row)),
            MouseEventKind::Drag(_) if dragging_divider => {
                self.divider_pointer = Some((mouse.column, mouse.row));
            }
            // Why no hover during other drags: a selection or a drag sent to
            // a terminal crosses dividers it does not hold.
            MouseEventKind::Drag(_) => self.divider_pointer = None,
            // Why a repaint on release: the drag's highlight ends, and the
            // divider may have stopped short of the pointer.
            MouseEventKind::Up(_) => {
                self.divider_pointer = Some((mouse.column, mouse.row));
                outcome.repaint |= dragging_divider;
            }
            _ => return,
        }
        let hovered = self.divider_under_pointer();
        if hovered != self.hovered_divider {
            outcome.repaint = true;
        }
        self.hovered_divider = hovered;
    }

    /// The divider to draw in the accent color: the dragged one, else the
    /// one under the pointer in this frame's geometry.
    fn highlighted_divider(&self) -> Option<ChromeDivider> {
        if !self.highlight_allowed() {
            return None;
        }
        match self.chrome_drag.as_ref() {
            Some(ClientChromeDrag::SidebarWidth) => Some(ChromeDivider::SidebarWidth),
            Some(ClientChromeDrag::SidebarSection) => Some(ChromeDivider::SidebarSection),
            Some(ClientChromeDrag::FilesDivider) => Some(ChromeDivider::Files),
            Some(ClientChromeDrag::PaneSplit { hit, .. }) => self
                .hits
                .pane_splits
                .iter()
                .position(|split| split.path == hit.path)
                .map(ChromeDivider::PaneSplit),
            Some(ClientChromeDrag::LayoutDivider(held)) => self
                .layout_dividers()
                .iter()
                .position(|divider| {
                    divider.child == held.child && divider.child_after == held.child_after
                })
                .map(ChromeDivider::Layout),
            Some(_) => None,
            None => self.divider_under_pointer(),
        }
    }

    /// The cells the divider's line is drawn in, in this frame's geometry.
    fn divider_line(&self, divider: ChromeDivider) -> Rect {
        match divider {
            ChromeDivider::SidebarWidth => self.hits.sidebar_divider,
            ChromeDivider::SidebarSection => self.hits.sidebar_section_divider,
            ChromeDivider::Files => self.hits.files_divider,
            ChromeDivider::Layout(index) => self
                .layout_dividers()
                .get(index)
                .map_or(Rect::default(), |divider| divider.rect),
            ChromeDivider::PaneSplit(index) => {
                self.hits
                    .pane_splits
                    .get(index)
                    .map_or(Rect::default(), |split| match split.direction {
                        crate::protocol::PaneSurfaceSplitDirection::Horizontal => {
                            Rect::new(split.pos, split.area.y, 1, split.area.height)
                        }
                        crate::protocol::PaneSurfaceSplitDirection::Vertical => {
                            Rect::new(split.area.x, split.pos, split.area.width, 1)
                        }
                    })
            }
        }
    }

    /// Recolors the highlighted divider's line cells in `frame`. Why only
    /// box-drawing cells: labels and buttons drawn on a line keep their color.
    pub(super) fn paint_divider_highlight(&self, frame: &mut FrameData) {
        let Some(line) = self.highlighted_divider().map(|d| self.divider_line(d)) else {
            return;
        };
        let accent = accent_fg(self.config.palette.accent);
        let width = usize::from(frame.width);
        for y in line.y..line.bottom().min(frame.height) {
            for x in line.x..line.right().min(frame.width) {
                if self.covered_by_toast((x, y)) {
                    continue;
                }
                if let Some(cell) = frame.cells.get_mut(usize::from(y) * width + usize::from(x)) {
                    if is_line_symbol(&cell.symbol) {
                        cell.fg = accent;
                        if let Some(heavy) = heavy_line(&cell.symbol) {
                            cell.symbol = heavy.to_owned();
                        }
                    }
                }
            }
        }
    }
}

fn accent_fg(color: ratatui::style::Color) -> u32 {
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_fg(color);
    crate::protocol::CellData::from_ratatui_cell(&cell).fg
}

/// The heavy form of a straight light line. Why a heavier glyph as well as
/// the accent: a split beside the focused pane is already drawn in it.
fn heavy_line(symbol: &str) -> Option<&'static str> {
    match symbol {
        "│" => Some("┃"),
        "─" => Some("━"),
        _ => None,
    }
}

/// A single character from the Unicode box-drawing block.
fn is_line_symbol(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if ('\u{2500}'..='\u{257F}').contains(&c))
}
