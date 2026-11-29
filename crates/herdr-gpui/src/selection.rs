//! Text selected with the mouse in a pane, and dragging the line between
//! panes: the cell arithmetic both need, apart from drawing.

use herdr::api::schema::{PaneSelectionReadParams, PaneTextPoint};
use herdr::protocol::{
    PaneSurfacePane, PaneSurfaceScrollMetrics, PaneSurfaceSplit, PaneSurfaceSplitDirection,
};

/// The scrollback row shown at `viewport_row`, as `pane.selection.read`
/// counts rows: from the oldest row kept.
pub fn absolute_row(scroll: Option<&PaneSurfaceScrollMetrics>, viewport_row: u16) -> u32 {
    let top = scroll.map_or(0, |scroll| {
        scroll
            .max_offset_from_bottom
            .saturating_sub(scroll.offset_from_bottom)
    });
    u32::try_from(top)
        .unwrap_or(u32::MAX)
        .saturating_add(u32::from(viewport_row))
}

/// A run of selected text, from where the press was to where the pointer
/// is, in scrollback rows and pane columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub pane_id: String,
    pub anchor: (u32, u16),
    pub cursor: (u32, u16),
}

impl Selection {
    pub fn new(pane_id: String, at: (u32, u16)) -> Self {
        Self {
            pane_id,
            anchor: at,
            cursor: at,
        }
    }

    /// The two ends, earlier first.
    pub fn ordered(&self) -> ((u32, u16), (u32, u16)) {
        if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.cursor
    }

    /// The selected columns of `row`, end inclusive, as text flows: whole
    /// rows between the ends, partial rows at them. `width` is the pane's.
    pub fn columns(&self, row: u32, width: u16) -> Option<(u16, u16)> {
        let ((start_row, start_col), (end_row, end_col)) = self.ordered();
        if row < start_row || row > end_row || width == 0 {
            return None;
        }
        let first = if row == start_row { start_col } else { 0 };
        let last = if row == end_row { end_col } else { width - 1 };
        (first <= last).then_some((first, last.min(width - 1)))
    }

    /// Why no content revision: the copy reads the live terminal, so output
    /// that arrived after the frame drawn does not refuse it.
    pub fn read_params(&self) -> PaneSelectionReadParams {
        let ((start_row, start_col), (end_row, end_col)) = self.ordered();
        PaneSelectionReadParams {
            pane_id: self.pane_id.clone(),
            anchor: PaneTextPoint {
                row: start_row,
                col: start_col,
            },
            cursor: PaneTextPoint {
                row: end_row,
                col: end_col,
            },
            content_revision: None,
        }
    }
}

/// The selection point under a surface cell in `pane`, clamped into its
/// text area so a drag past the edge keeps selecting.
pub fn point_in(pane: &PaneSurfacePane, column: u16, row: u16) -> (u32, u16) {
    let inner = pane.inner_rect;
    let column = column
        .clamp(inner.x, inner.x + inner.width.saturating_sub(1))
        .saturating_sub(inner.x);
    let row = row
        .clamp(inner.y, inner.y + inner.height.saturating_sub(1))
        .saturating_sub(inner.y);
    (absolute_row(pane.scroll.as_ref(), row), column)
}

/// The split line whose handle is under a surface cell.
pub fn split_at(splits: &[PaneSurfaceSplit], column: u16, row: u16) -> Option<&PaneSurfaceSplit> {
    splits.iter().find(|split| {
        let rect = split.hit_rect;
        column >= rect.x
            && column < rect.x + rect.width
            && row >= rect.y
            && row < rect.y + rect.height
    })
}

/// How far into its area a split moves when dragged to a cell, kept
/// between a tenth and nine tenths as the TUI does. `grab` is how far the
/// press was from the line, so the line does not jump to the pointer.
pub fn split_ratio(split: &PaneSurfaceSplit, grab: i32, column: u16, row: u16) -> f32 {
    let (pointer, origin, length) = match split.direction {
        PaneSurfaceSplitDirection::Horizontal => (column, split.area.x, split.area.width),
        PaneSurfaceSplitDirection::Vertical => (row, split.area.y, split.area.height),
    };
    ((i32::from(pointer) + grab - i32::from(origin)) as f32 / f32::from(length.max(1)))
        .clamp(0.1, 0.9)
}

/// How far a press is from the split's line, along the split's axis.
pub fn split_grab(split: &PaneSurfaceSplit, column: u16, row: u16) -> i32 {
    let pointer = match split.direction {
        PaneSurfaceSplitDirection::Horizontal => column,
        PaneSurfaceSplitDirection::Vertical => row,
    };
    i32::from(split.pos) - i32::from(pointer)
}

/// The cells to underline for a link's regions, as (column, row, width)
/// on the surface; regions outside the pane are dropped.
pub fn link_segments(
    regions: &[herdr::api::schema::PaneLinkRegion],
    inner: herdr::protocol::SurfaceRect,
) -> Vec<(u16, u16, u16)> {
    regions
        .iter()
        .filter(|region| {
            region.row < inner.height
                && region.start_col <= region.end_col
                && region.end_col < inner.width
        })
        .map(|region| {
            (
                inner.x + region.start_col,
                inner.y + region.row,
                region.end_col - region.start_col + 1,
            )
        })
        .collect()
}

/// Whether a viewport cell of the pane is on the link.
pub fn link_contains(regions: &[herdr::api::schema::PaneLinkRegion], col: u16, row: u16) -> bool {
    regions
        .iter()
        .any(|region| region.row == row && (region.start_col..=region.end_col).contains(&col))
}

/// Where a prompt jump or a command output lookup starts: the selection's
/// start when it is in the pane, so a second jump goes on from the first;
/// else the start of row `fallback`.
pub fn motion_origin(selection: Option<&Selection>, pane_id: &str, fallback: u32) -> (u32, u16) {
    selection
        .filter(|selection| selection.pane_id == pane_id)
        .map(|selection| selection.ordered().0)
        .unwrap_or((fallback, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::protocol::SurfaceRect;

    #[test]
    fn a_motion_starts_from_the_selection_in_its_pane_or_else_the_given_row() {
        let selection = Selection {
            pane_id: "p1".into(),
            anchor: (40, 9),
            cursor: (12, 3),
        };
        assert_eq!(motion_origin(Some(&selection), "p1", 99), (12, 3));
        assert_eq!(motion_origin(Some(&selection), "p2", 99), (99, 0));
        assert_eq!(motion_origin(None, "p1", 99), (99, 0));
    }

    #[test]
    fn a_link_underlines_its_cells_inside_its_pane_and_holds_the_pointer_cells() {
        use herdr::api::schema::PaneLinkRegion;
        let regions = [
            PaneLinkRegion {
                row: 1,
                start_col: 5,
                end_col: 9,
            },
            PaneLinkRegion {
                row: 2,
                start_col: 0,
                end_col: 3,
            },
        ];
        let inner = rect(10, 4, 20, 5);
        assert_eq!(link_segments(&regions, inner), [(15, 5, 5), (10, 6, 4)]);
        assert!(link_contains(&regions, 7, 1));
        assert!(!link_contains(&regions, 4, 1));
        assert!(!link_contains(&regions, 0, 3));
        let outside = [PaneLinkRegion {
            row: 9,
            start_col: 0,
            end_col: 1,
        }];
        assert!(link_segments(&outside, inner).is_empty());
    }

    fn rect(x: u16, y: u16, width: u16, height: u16) -> SurfaceRect {
        SurfaceRect {
            x,
            y,
            width,
            height,
        }
    }

    fn scroll(max: u64, offset: u64) -> PaneSurfaceScrollMetrics {
        PaneSurfaceScrollMetrics {
            offset_from_bottom: offset,
            max_offset_from_bottom: max,
            viewport_rows: 10,
        }
    }

    #[test]
    fn a_viewport_row_counts_from_the_oldest_scrollback_row() {
        assert_eq!(absolute_row(None, 3), 3);
        assert_eq!(absolute_row(Some(&scroll(100, 0)), 3), 103);
        assert_eq!(absolute_row(Some(&scroll(100, 40)), 3), 63);
    }

    #[test]
    fn a_selection_covers_partial_end_rows_and_whole_rows_between() {
        let mut selection = Selection::new("p".into(), (5, 6));
        selection.cursor = (3, 2);
        assert_eq!(selection.ordered(), ((3, 2), (5, 6)));
        assert_eq!(selection.columns(3, 10), Some((2, 9)));
        assert_eq!(selection.columns(4, 10), Some((0, 9)));
        assert_eq!(selection.columns(5, 10), Some((0, 6)));
        assert_eq!(selection.columns(6, 10), None);
        let params = selection.read_params();
        assert_eq!((params.anchor.row, params.anchor.col), (3, 2));
        assert_eq!((params.cursor.row, params.cursor.col), (5, 6));
        assert_eq!(params.content_revision, None);
    }

    #[test]
    fn a_press_without_a_drag_selects_nothing() {
        assert!(Selection::new("p".into(), (1, 1)).is_empty());
    }

    fn pane() -> PaneSurfacePane {
        PaneSurfacePane {
            pane_id: "p".into(),
            content_revision: 0,
            rect: rect(10, 2, 20, 8),
            inner_rect: rect(11, 3, 18, 6),
            scrollbar_rect: None,
            scroll: Some(scroll(50, 0)),
            focused: true,
            mouse_reporting: false,
            sgr_pixel_mouse: false,
            alternate_screen_active: false,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    #[test]
    fn a_point_is_relative_to_the_text_area_and_clamped_into_it() {
        let pane = pane();
        assert_eq!(point_in(&pane, 13, 4), (51, 2));
        assert_eq!(point_in(&pane, 0, 0), (50, 0));
        assert_eq!(point_in(&pane, 99, 99), (55, 17));
    }

    fn split(direction: PaneSurfaceSplitDirection) -> PaneSurfaceSplit {
        PaneSurfaceSplit {
            direction,
            pos: 40,
            area: rect(0, 0, 80, 20),
            hit_rect: rect(40, 0, 1, 20),
            path: vec![true],
        }
    }

    #[test]
    fn a_split_follows_the_pointer_along_its_axis_within_limits() {
        let across = split(PaneSurfaceSplitDirection::Horizontal);
        assert!(split_at(std::slice::from_ref(&across), 40, 5).is_some());
        assert!(split_at(std::slice::from_ref(&across), 41, 5).is_none());
        let grab = split_grab(&across, 40, 5);
        assert_eq!(grab, 0);
        assert!((split_ratio(&across, grab, 60, 5) - 0.75).abs() < 1e-6);
        assert!((split_ratio(&across, grab, 0, 5) - 0.1).abs() < 1e-6);
        assert!((split_ratio(&across, grab, 79, 5) - 0.9).abs() < 1e-6);

        let mut down = split(PaneSurfaceSplitDirection::Vertical);
        down.pos = 10;
        assert!((split_ratio(&down, split_grab(&down, 3, 10), 3, 15) - 0.75).abs() < 1e-6);
    }
}
