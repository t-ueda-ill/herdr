use ratatui::{buffer::Buffer, layout::Rect, style::Style};

use super::Palette;

/// One row of a sidebar list: its own lines and the agent rows under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ScrollBlock {
    pub header: u16,
    pub agents: Vec<u16>,
}

/// One step of a sidebar list's scroll: a whole row, or, for a row taller
/// than the body, its header or one of its agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ScrollUnit {
    pub row: usize,
    /// `None` for the row's header (with its agents when the row is whole),
    /// else the agent the unit starts at.
    pub agent: Option<usize>,
    pub height: u16,
    pub gap: u16,
}

/// The scroll steps of a list. Why a tall row splits: a whole row is
/// clipped to the body, so its trailing agents could not be reached.
pub(super) fn scroll_units(
    blocks: &[ScrollBlock],
    gaps_after: &[u16],
    body_height: u16,
) -> Vec<ScrollUnit> {
    let mut units = Vec::new();
    for (row, block) in blocks.iter().enumerate() {
        let gap = gaps_after.get(row).copied().unwrap_or(0);
        let total = block
            .agents
            .iter()
            .fold(block.header, |sum, height| sum.saturating_add(*height));
        if total <= body_height || block.agents.is_empty() {
            units.push(ScrollUnit {
                row,
                agent: None,
                height: total,
                gap,
            });
            continue;
        }
        units.push(ScrollUnit {
            row,
            agent: None,
            height: block.header,
            gap: 0,
        });
        let last = block.agents.len() - 1;
        units.extend(
            block
                .agents
                .iter()
                .enumerate()
                .map(|(agent, height)| ScrollUnit {
                    row,
                    agent: Some(agent),
                    height: *height,
                    gap: if agent == last { gap } else { 0 },
                }),
        );
    }
    units
}

/// The step that shows `agent` of `row` (or the row itself).
pub(super) fn unit_to_reveal(
    units: &[ScrollUnit],
    row: usize,
    agent: Option<usize>,
) -> Option<usize> {
    agent
        .and_then(|agent| {
            units
                .iter()
                .position(|unit| unit.row == row && unit.agent == Some(agent))
        })
        .or_else(|| units.iter().position(|unit| unit.row == row))
}

pub(super) fn list_scroll_metrics(
    row_heights: &[u16],
    gaps_after: &[u16],
    body_height: u16,
    requested_start: usize,
) -> crate::pane::ScrollMetrics {
    if row_heights.is_empty() || body_height == 0 {
        return crate::pane::ScrollMetrics {
            offset_from_bottom: 0,
            max_offset_from_bottom: 0,
            viewport_rows: 0,
        };
    }

    let mut used = 0u16;
    let mut max_start = row_heights.len();
    for index in (0..row_heights.len()).rev() {
        let height = row_heights[index].max(1).min(body_height);
        let gap = gaps_after.get(index).copied().unwrap_or(0);
        if used.saturating_add(height).saturating_add(gap) > body_height {
            break;
        }
        used = used.saturating_add(height).saturating_add(gap);
        max_start = index;
    }
    max_start = max_start.min(row_heights.len().saturating_sub(1));
    let start = requested_start.min(max_start);

    let mut viewport_rows = 0usize;
    let mut used = 0u16;
    for (index, row_height) in row_heights.iter().enumerate().skip(start) {
        let height = (*row_height).max(1).min(body_height);
        if used.saturating_add(height) > body_height {
            break;
        }
        used = used.saturating_add(height);
        viewport_rows += 1;
        let gap = gaps_after.get(index).copied().unwrap_or(0);
        if used.saturating_add(gap) > body_height {
            break;
        }
        used = used.saturating_add(gap);
    }

    crate::pane::ScrollMetrics {
        offset_from_bottom: max_start.saturating_sub(start),
        max_offset_from_bottom: max_start,
        viewport_rows,
    }
}

pub(super) fn list_scroll_start_to_reveal(
    row_heights: &[u16],
    gaps_after: &[u16],
    body_height: u16,
    requested_start: usize,
    target: usize,
) -> usize {
    let mut metrics = list_scroll_metrics(row_heights, gaps_after, body_height, requested_start);
    let mut start = metrics
        .max_offset_from_bottom
        .saturating_sub(metrics.offset_from_bottom);
    if target < start {
        return target;
    }
    while target >= start.saturating_add(metrics.viewport_rows)
        && start < metrics.max_offset_from_bottom
    {
        start = start.saturating_add(1);
        metrics = list_scroll_metrics(row_heights, gaps_after, body_height, start);
    }
    start
}

pub(super) fn render_list_scrollbar(
    buffer: &mut Buffer,
    track: Rect,
    metrics: crate::pane::ScrollMetrics,
    palette: &Palette,
) {
    let Some(thumb) = crate::ui::scrollbar_thumb(metrics, track) else {
        return;
    };
    for row in track.y..track.bottom() {
        if let Some(cell) = buffer.cell_mut((track.x, row)) {
            cell.set_symbol("▕")
                .set_style(Style::default().fg(palette.surface_dim));
        }
    }
    for row in thumb.top..thumb.top.saturating_add(thumb.len) {
        if let Some(cell) = buffer.cell_mut((track.x, row)) {
            cell.set_symbol("▕")
                .set_style(Style::default().fg(palette.overlay0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_taller_than_the_body_scrolls_by_its_agents_and_others_stay_whole() {
        // Rows: a short space (2 header + one 1-line agent), a tall one
        // (1 header + four 2-line agents), then a machine row.
        let blocks = [
            ScrollBlock {
                header: 2,
                agents: vec![1],
            },
            ScrollBlock {
                header: 1,
                agents: vec![2, 2, 2, 2],
            },
            ScrollBlock {
                header: 1,
                agents: Vec::new(),
            },
        ];
        let units = scroll_units(&blocks, &[1, 0, 0], 5);
        assert_eq!(
            units
                .iter()
                .map(|unit| (unit.row, unit.agent))
                .collect::<Vec<_>>(),
            [
                (0, None),
                (1, None),
                (1, Some(0)),
                (1, Some(1)),
                (1, Some(2)),
                (1, Some(3)),
                (2, None)
            ]
        );
        assert_eq!(
            units
                .iter()
                .map(|unit| (unit.height, unit.gap))
                .collect::<Vec<_>>(),
            [(3, 1), (1, 0), (2, 0), (2, 0), (2, 0), (2, 0), (1, 0)]
        );
        assert_eq!(unit_to_reveal(&units, 1, Some(3)), Some(5));
        assert_eq!(
            unit_to_reveal(&units, 0, Some(0)),
            Some(0),
            "a whole block reveals itself"
        );
        assert_eq!(unit_to_reveal(&units, 2, None), Some(6));
        let start = list_scroll_start_to_reveal(
            &units.iter().map(|unit| unit.height).collect::<Vec<_>>(),
            &units.iter().map(|unit| unit.gap).collect::<Vec<_>>(),
            5,
            0,
            5,
        );
        assert!(
            start >= 4,
            "the last agent of the tall space can be reached"
        );
    }

    #[test]
    fn list_metrics_preserve_variable_rows_and_caller_owned_gap_policy() {
        let top = list_scroll_metrics(&[1, 3, 2], &[1, 1, 0], 5, 0);
        assert_eq!(top.max_offset_from_bottom, 2);
        assert_eq!(top.offset_from_bottom, 2);
        assert_eq!(top.viewport_rows, 2);

        let bottom = list_scroll_metrics(&[1, 3, 2], &[1, 1, 0], 5, usize::MAX);
        assert_eq!(bottom.offset_from_bottom, 0);
        assert_eq!(bottom.viewport_rows, 1);

        let parent_child = list_scroll_metrics(&[2, 2, 2], &[0, 1, 0], 5, 0);
        assert_eq!(parent_child.max_offset_from_bottom, 1);
        assert_eq!(parent_child.viewport_rows, 2);
    }
}
