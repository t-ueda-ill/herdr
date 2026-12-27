//! A board whose columns are stacked, for a tall slot: each column's heading
//! and cards over the next column's, scrolling as one. It scrolls by block:
//! a card, or the line an empty column shows.

use super::*;

/// One thing the stack draws, `y` rows from its top.
struct Placed {
    y: u16,
    part: Part,
}

enum Part {
    /// A column's heading; `above` counts its cards scrolled past.
    Heading {
        column: usize,
        above: usize,
    },
    Empty {
        column: usize,
    },
    Card {
        column: usize,
        place: usize,
        height: u16,
    },
}

/// What fits from one block on.
struct Stack {
    parts: Vec<Placed>,
    /// The first block not drawn.
    next: usize,
    /// Nothing is left below.
    whole: bool,
    /// The last row is free for the mark that says what is left below.
    marked: bool,
}

fn blocks(column: &PluginViewColumn) -> usize {
    column.items.len().max(1)
}

/// The block of the place `place` of the column `column`.
fn block_of(columns: &[PluginViewColumn], column: usize, place: usize) -> usize {
    columns[..column].iter().map(blocks).sum::<usize>() + place
}

/// The column of `block` and its place there.
fn locate_block(columns: &[PluginViewColumn], block: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (index, column) in columns.iter().enumerate() {
        if block < start + blocks(column) {
            return Some((index, block - start));
        }
        start += blocks(column);
    }
    None
}

/// The parts that fit in `rows` rows from the block `from` on, and the first
/// block that does not. The first card always draws, cut if it must.
fn fill(
    columns: &[PluginViewColumn],
    from: usize,
    width: u16,
    rows: u16,
    compact: bool,
) -> (Vec<Placed>, usize) {
    let mut parts = Vec::new();
    let mut next = from;
    let Some((first, skipped)) = locate_block(columns, from) else {
        return (parts, next);
    };
    let mut y = 0;
    for (index, column) in columns.iter().enumerate().skip(first) {
        let above = if index == first { skipped } else { 0 };
        if index > first {
            y += 1;
        }
        if y >= rows {
            return (parts, next);
        }
        parts.push(Placed {
            y,
            part: Part::Heading {
                column: index,
                above,
            },
        });
        y += 1;
        if column.items.is_empty() {
            if y >= rows {
                return (parts, next);
            }
            parts.push(Placed {
                y,
                part: Part::Empty { column: index },
            });
            y += 1;
            next += 1;
            continue;
        }
        for (place, item) in column.items.iter().enumerate().skip(above) {
            let room = rows.saturating_sub(y);
            let mut height = card_height(item, width, compact);
            if next == from {
                height = height.min(room);
            }
            if height == 0 || height > room {
                return (parts, next);
            }
            parts.push(Placed {
                y,
                part: Part::Card {
                    column: index,
                    place,
                    height,
                },
            });
            y += height;
            next += 1;
        }
    }
    (parts, next)
}

/// What an `area` draws from the block `from` on. The last row stays free
/// for "↓ N more" while anything remains below, unless that would leave no
/// row to the first block.
fn lay(columns: &[PluginViewColumn], from: usize, area: Rect, compact: bool) -> Stack {
    let count = block_of(columns, columns.len(), 0);
    let (parts, next) = fill(columns, from, area.width, area.height, compact);
    let whole = next >= count;
    if !whole {
        let rows = area.height.saturating_sub(1);
        let (parts, next) = fill(columns, from, area.width, rows, compact);
        if next > from {
            return Stack {
                parts,
                next,
                whole: false,
                marked: true,
            };
        }
    }
    Stack {
        parts,
        next,
        whole,
        marked: false,
    }
}

/// The place to keep, the block to draw from, and what it draws: what the
/// user scrolled to, moved to the card keys highlighted, and drawn no further
/// down than shows the last block. Why that last step is not kept: the same
/// board can show twice, and the taller one must not move the other.
fn settle(
    columns: &[PluginViewColumn],
    area: Rect,
    compact: bool,
    scroll: usize,
    reveal: Option<usize>,
) -> (usize, usize, Stack) {
    let last = block_of(columns, columns.len(), 0).saturating_sub(1);
    let mut from = scroll.min(last);
    let mut stack = lay(columns, from, area, compact);
    if let Some(target) = reveal {
        if target < from {
            from = target;
            stack = lay(columns, from, area, compact);
        }
        while from < target && stack.next <= target {
            from += 1;
            stack = lay(columns, from, area, compact);
        }
    }
    let kept = from;
    while from > 0 && stack.whole {
        let above = lay(columns, from - 1, area, compact);
        if !above.whole {
            break;
        }
        from -= 1;
        stack = above;
    }
    (kept, from, stack)
}

#[allow(clippy::too_many_arguments)] // Why: as render_board, its one caller.
pub(super) fn render_stack(
    buffer: &mut Buffer,
    area: Rect,
    view: &str,
    columns: &[PluginViewColumn],
    compact: bool,
    ui: &mut ViewUi,
    palette: &Palette,
    hits: &mut Vec<ViewHit>,
) {
    let highlighted = ui.highlighted.and_then(|index| locate(columns, index));
    let reveal = highlighted
        .filter(|_| ui.reveal)
        .map(|(column, place)| block_of(columns, column, place));
    let (kept, from, stack) = settle(columns, area, compact, ui.scroll, reveal);
    ui.scroll = kept;
    let mut hit = |rect: Rect, target: ViewTarget| {
        hits.push(ViewHit {
            rect,
            view: view.to_string(),
            target,
        });
    };
    let row = |y: u16, height: u16| Rect::new(area.x, area.y + y, area.width, height);
    let headings: Vec<(usize, u16)> = stack
        .parts
        .iter()
        .filter_map(|placed| match placed.part {
            Part::Heading { column, .. } => Some((column, placed.y)),
            _ => None,
        })
        .collect();
    // Why down to the next heading: a card dropped anywhere under a
    // column's cards lands last in it.
    for (slot, (column, y)) in headings.iter().enumerate() {
        let end = headings.get(slot + 1).map_or(area.height, |next| next.1);
        hit(
            row(*y, end - y),
            ViewTarget::StackedColumn {
                id: columns[*column].id.clone(),
                from,
            },
        );
    }
    for placed in &stack.parts {
        match placed.part {
            Part::Heading { column, above } => {
                let up = (placed.y == 0 && from > 0).then(|| {
                    // Why this many: as far as the ↓ mark goes down.
                    let page = (stack.next - from).max(1);
                    ("↑", ViewTarget::StackScroll(from.saturating_sub(page)))
                });
                let marks = Marks {
                    left: None,
                    right: up,
                };
                for mark in render_heading(
                    buffer,
                    row(placed.y, 1),
                    &columns[column],
                    above,
                    marks,
                    palette,
                ) {
                    hit(mark.0, mark.1);
                }
            }
            Part::Empty { column } => render_empty(
                buffer,
                row(placed.y, 1),
                &columns[column],
                Style::default().fg(palette.overlay0),
            ),
            Part::Card {
                column,
                place,
                height,
            } => {
                let item = &columns[column].items[place];
                let card = row(placed.y, height);
                let on = highlighted == Some((column, place));
                if compact {
                    render_line_card(buffer, card, item, on, &ui.mark_room, palette);
                } else {
                    render_card(buffer, card, item, on, palette);
                }
                hit(
                    card,
                    ViewTarget::Item {
                        id: item.id.clone(),
                        index: index_of(columns, column, place),
                    },
                );
            }
        }
    }
    if let Some((column, place)) = locate_block(columns, stack.next).filter(|_| stack.marked) {
        let below = columns[column..]
            .iter()
            .map(|held| held.items.len())
            .sum::<usize>()
            .saturating_sub(place);
        let text = if below > 0 {
            format!("↓ {below} more")
        } else {
            "↓".to_string()
        };
        let mark = row(area.height - 1, 1);
        put_text(
            buffer,
            mark.x,
            mark.y,
            mark.width,
            &text,
            Style::default().fg(palette.accent),
        );
        hit(mark, ViewTarget::StackScroll(stack.next));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{board, card, column, draw_in};
    use super::*;

    fn draw(
        columns: &[PluginViewColumn],
        height: u16,
        ui: &mut ViewUi,
    ) -> (Vec<String>, Vec<ViewHit>) {
        draw_in(columns, 20, height, false, None, ui)
    }

    fn rect_of(hits: &[ViewHit], target: &ViewTarget) -> Option<Rect> {
        hits.iter()
            .find(|hit| hit.target == *target)
            .map(|hit| hit.rect)
    }

    fn stacked(id: &str) -> ViewTarget {
        ViewTarget::StackedColumn {
            id: id.into(),
            from: 0,
        }
    }

    fn many(count: usize) -> Vec<PluginViewItem> {
        (1..=count)
            .map(|n| card(&format!("a{n}"), &format!("card {n}")))
            .collect()
    }

    #[test]
    fn a_tall_narrow_board_draws_every_column_over_the_next() {
        let (lines, hits) = draw(&board(), 24, &mut ViewUi::default());
        let shown: Vec<(usize, &str)> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| !line.starts_with(['┌', '└']) && !line.is_empty())
            .map(|(y, line)| (y, line.trim_end_matches(['│', ' '])))
            .collect();
        assert_eq!(
            shown,
            [
                (0, "A 3"),
                (2, "│one"),
                (5, "│two"),
                (8, "│three"),
                (11, "B 0"),
                (12, "—"),
                (14, "C 1"),
                (16, "│four"),
            ]
        );
        assert_eq!(
            rect_of(&hits, &stacked("b")),
            Some(Rect::new(0, 11, 20, 3)),
            "a drop on the empty column lands in it"
        );
        assert_eq!(
            rect_of(&hits, &stacked("c")),
            Some(Rect::new(0, 14, 20, 10)),
            "the last column takes the rows left over"
        );
    }

    #[test]
    fn vertical_set_wins_over_the_shape_of_the_slot() {
        let mut ui = ViewUi::default();
        let (lines, _) = draw_in(&board(), 20, 24, false, Some(false), &mut ui);
        assert!(lines[0].ends_with('›'), "{lines:?}");
        let (lines, _) = draw_in(&board(), 80, 20, false, Some(true), &mut ui);
        assert_eq!(lines[0], "A 3");
        assert_eq!(lines[11], "B 0");
    }

    #[test]
    fn a_scrolled_stack_keeps_its_column_heading_and_marks_both_ways() {
        let columns = vec![column("a", many(5)), column("b", vec![card("b1", "last")])];
        let mut ui = ViewUi {
            scroll: 1,
            ..ViewUi::default()
        };
        let (lines, hits) = draw(&columns, 11, &mut ui);
        assert_eq!(lines[0], "A 5 ↑1             ↑");
        assert!(lines[2].starts_with("│card 2"), "{lines:?}");
        assert_eq!(lines[10], "↓ 2 more", "a5 and b1");
        assert_eq!(
            rect_of(&hits, &ViewTarget::StackScroll(4)),
            Some(Rect::new(0, 10, 20, 1)),
            "down shows from the first card not drawn"
        );
        assert_eq!(
            rect_of(&hits, &ViewTarget::StackScroll(0)),
            Some(Rect::new(19, 0, 1, 1))
        );
    }

    #[test]
    fn a_stack_scrolled_past_its_end_stops_where_its_last_card_shows() {
        let columns = vec![column("a", many(5)), column("b", Vec::new())];
        let mut ui = ViewUi {
            scroll: 50,
            ..ViewUi::default()
        };
        let (lines, _) = draw(&columns, 11, &mut ui);
        assert_eq!(lines[9], "—", "{lines:?}");
        let (lines, _) = draw(&board(), 24, &mut ui);
        assert_eq!(lines[0], "A 3", "a board that fits does not scroll");
    }

    #[test]
    fn a_tall_drawing_of_the_same_board_leaves_a_low_one_where_it_was_scrolled() {
        let columns = vec![column("a", many(5)), column("b", Vec::new())];
        let mut ui = ViewUi {
            scroll: 2,
            ..ViewUi::default()
        };
        draw(&columns, 40, &mut ui);
        let (lines, _) = draw(&columns, 11, &mut ui);
        assert!(lines[2].starts_with("│card 3"), "{lines:?}");
    }

    #[test]
    fn a_stack_two_rows_tall_shows_a_card_in_place_of_the_mark() {
        let (lines, hits) = draw_in(&board(), 20, 2, true, Some(true), &mut ViewUi::default());
        assert_eq!(lines, ["A 3", "▌ one"]);
        assert!(!hits
            .iter()
            .any(|hit| matches!(hit.target, ViewTarget::StackScroll(_))));
    }

    #[test]
    fn a_stack_draws_every_card_keys_move_to_in_full() {
        let columns = vec![
            column("a", many(4)),
            column("b", Vec::new()),
            column("c", many(4)),
        ];
        for height in 14..20 {
            let mut ui = ViewUi {
                reveal: true,
                ..ViewUi::default()
            };
            for index in (0..8).chain((0..8).rev()) {
                ui.highlighted = Some(index);
                let (lines, _) = draw(&columns, height, &mut ui);
                let top = lines.iter().position(|line| line.starts_with('┏'));
                let bottom = lines.iter().position(|line| line.starts_with('┗'));
                assert_eq!(
                    top.zip(bottom).map(|(top, bottom)| bottom - top),
                    Some(2),
                    "{height} rows, card {index}: {lines:?}"
                );
            }
        }
    }

    #[test]
    fn a_compact_stack_draws_one_row_cards() {
        let (lines, _) = draw_in(&board(), 20, 11, true, None, &mut ViewUi::default());
        assert_eq!(
            lines,
            [
                "A 3",
                "▌ one",
                "▌ two",
                "▌ three",
                "",
                "B 0",
                "—",
                "",
                "C 1",
                "▌ four",
                ""
            ]
        );
    }

    #[test]
    fn a_stack_one_or_two_rows_tall_still_draws() {
        for height in 0..3 {
            let (lines, _) = draw_in(
                &board(),
                20,
                height,
                false,
                Some(true),
                &mut ViewUi {
                    highlighted: Some(3),
                    reveal: true,
                    ..ViewUi::default()
                },
            );
            assert_eq!(lines.len(), usize::from(height));
        }
    }
}
