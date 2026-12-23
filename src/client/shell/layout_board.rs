//! A board view in terminal cells: columns of equal width side by side,
//! each a heading and cards in boxes. Columns that do not fit are reached
//! with the ‹ › marks or the keys; each column scrolls on its own. In a tall
//! slot the columns are stacked instead.

mod stack;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthChar;

use crate::api::schema::{PluginViewColumn, PluginViewItem};
use crate::app::state::Palette;

use super::layout_views::{tone_color, Row, ViewHit, ViewTarget, ViewUi};
use super::render::put_text;

/// The narrowest a column gets. Why 16: a card narrower than this cuts
/// every title to a word.
pub(super) const MIN_COLUMN_CELLS: u16 = 16;
/// The most lines a card's title wraps to.
const TITLE_LINES: usize = 3;

/// The cards in column order, as keys and presses count them.
pub(super) fn board_rows(columns: &[PluginViewColumn]) -> Vec<Row<'_>> {
    columns
        .iter()
        .flat_map(|column| column.items.iter())
        .map(|item| Row {
            id: item.id.clone(),
            depth: 0,
            section: None,
            item: std::borrow::Cow::Borrowed(item),
            fold: None,
        })
        .collect()
}

/// The column and the place in it of the card at `index`.
fn locate(columns: &[PluginViewColumn], index: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (column, held) in columns.iter().enumerate() {
        if index < start + held.items.len() {
            return Some((column, index - start));
        }
        start += held.items.len();
    }
    None
}

fn index_of(columns: &[PluginViewColumn], column: usize, place: usize) -> usize {
    columns[..column]
        .iter()
        .map(|held| held.items.len())
        .sum::<usize>()
        + place
}

/// The card a left or right key moves to from `index`: the same place, or
/// the last card, in the next column that holds any.
pub(super) fn board_step(columns: &[PluginViewColumn], index: usize, right: bool) -> Option<usize> {
    let (column, place) = locate(columns, index)?;
    let mut next = column;
    loop {
        next = if right {
            next.checked_add(1).filter(|next| *next < columns.len())?
        } else {
            next.checked_sub(1)?
        };
        let len = columns[next].items.len();
        if len > 0 {
            return Some(index_of(columns, next, place.min(len - 1)));
        }
    }
}

/// The lines a card draws inside its box, `width` cells wide.
fn card_lines(item: &PluginViewItem, width: u16) -> Vec<CardLine<'_>> {
    let mut lines: Vec<CardLine<'_>> = wrap(&item.label, width, TITLE_LINES)
        .into_iter()
        .map(CardLine::Title)
        .collect();
    let has_badges = item.badge.is_some() || !item.badges.is_empty();
    if has_badges {
        lines.push(CardLine::Badges);
    }
    if let Some(detail) = item.detail.as_deref() {
        lines.push(CardLine::Muted(detail));
    }
    if let Some(progress) = item.progress {
        lines.push(CardLine::Progress(progress));
    }
    if let Some(footer) = item.footer.as_deref() {
        lines.push(CardLine::Muted(footer));
    }
    lines
}

enum CardLine<'a> {
    Title(String),
    Badges,
    Muted(&'a str),
    Progress(f32),
}

/// How many cards from `scroll` a column `width` cells wide draws in
/// `body` rows. Why one count for drawing and keys: a card the keys reach
/// must be one the column draws. The first card always draws, cut if it
/// must; a row stays free for "↓ N more" while cards remain below.
fn cards_drawn(
    items: &[PluginViewItem],
    scroll: usize,
    width: u16,
    body: u16,
    compact: bool,
) -> usize {
    let mut used = 0;
    let mut drawn = 0;
    for (place, item) in items.iter().enumerate().skip(scroll) {
        let height = card_height(item, width, compact);
        let more_below = place + 1 < items.len();
        let limit = if more_below {
            body.saturating_sub(1)
        } else {
            body
        };
        if used + height > limit && place > scroll {
            break;
        }
        drawn += 1;
        used += height;
        if used >= body {
            break;
        }
    }
    drawn
}

/// The rect of the column in `slot` of `shown` across `area`; the last
/// takes the cells left over.
fn column_rect(area: Rect, shown: usize, slot: usize) -> Rect {
    let gaps = shown as u16 - 1;
    let width = (area.width - gaps.min(area.width)) / shown as u16;
    let x = area.x + slot as u16 * (width + 1);
    let width = if slot + 1 == shown {
        area.right() - x
    } else {
        width
    };
    Rect::new(x, area.y, width, area.height)
}

/// How tall a card is, its box included; a compact card is one row.
fn card_height(item: &PluginViewItem, width: u16, compact: bool) -> u16 {
    if compact {
        return 1;
    }
    card_lines(item, width.saturating_sub(2)).len() as u16 + 2
}

/// `text` broken into at most `most` lines of `width` cells; the last ends
/// in `…` when text is left over.
fn wrap(text: &str, width: u16, most: usize) -> Vec<String> {
    let width = usize::from(width.max(1));
    let mut lines = vec![String::new()];
    let mut used = 0;
    for ch in text.chars() {
        let cells = ch.width().unwrap_or(0);
        if used + cells > width {
            if lines.len() == most {
                if let Some(last) = lines.last_mut() {
                    // Why cut back: the mark needs one cell of its own.
                    while unicode_width::UnicodeWidthStr::width(last.as_str()) + 1 > width {
                        last.pop();
                    }
                    last.push('…');
                }
                return lines;
            }
            lines.push(String::new());
            used = 0;
        }
        if let Some(last) = lines.last_mut() {
            last.push(ch);
        }
        used += cells;
    }
    lines
}

#[allow(clippy::too_many_arguments)] // Why: one call site, and a struct would only rename them.
pub(super) fn render_board(
    buffer: &mut Buffer,
    area: Rect,
    view: &str,
    columns: &[PluginViewColumn],
    compact: bool,
    vertical: Option<bool>,
    ui: &mut ViewUi,
    palette: &Palette,
    hits: &mut Vec<ViewHit>,
) {
    if columns.is_empty() || area.width == 0 || area.height == 0 {
        return;
    }
    let fit = ((area.width + 1) / (MIN_COLUMN_CELLS + 1)).max(1);
    let shown = usize::from(fit).min(columns.len());
    let (wide, high) = crate::screen_layout::model::CELL_PX;
    if crate::screen_layout::model::board_stacks(
        vertical,
        shown == columns.len(),
        f32::from(area.width) * wide,
        f32::from(area.height) * high,
    ) {
        stack::render_stack(buffer, area, view, columns, compact, ui, palette, hits);
        return;
    }
    let highlighted = ui.highlighted.and_then(|index| locate(columns, index));
    // Why the highlight pulls the window: keys must not move off screen.
    // Why not taken as a list takes it: the same board can show twice, in
    // the layout and in an overlay of another width, and both must follow
    // it. The wheel and the ‹ › marks clear it.
    let reveal = ui.reveal;
    if let (true, Some((column, place))) = (reveal, highlighted) {
        if column < ui.first_column {
            ui.first_column = column;
        } else if column >= ui.first_column + shown {
            ui.first_column = column + 1 - shown;
        }
        let body = area.height.saturating_sub(1);
        let width = column_rect(area, shown, column - ui.first_column).width;
        let items = &columns[column].items;
        let scroll = ui
            .column_scroll
            .entry(columns[column].id.clone())
            .or_default();
        if place < *scroll {
            *scroll = place;
        }
        while place >= *scroll + cards_drawn(items, *scroll, width, body, compact) {
            *scroll += 1;
        }
    }
    // Why clamped here and not stored: another drawing of the same board,
    // at another width, keeps the place the user gave it.
    let first = ui.first_column.min(columns.len() - shown);
    for slot in 0..shown {
        let index = first + slot;
        let column = &columns[index];
        let rect = column_rect(area, shown, slot);
        // Why stored, unlike the first column: the bound is the column's
        // own card count, the same in every drawing, and the wheel adds to
        // what is stored.
        if let Some(scroll) = ui.column_scroll.get_mut(&column.id) {
            *scroll = (*scroll).min(column.items.len().saturating_sub(1));
        }
        hits.push(ViewHit {
            rect,
            view: view.to_string(),
            target: ViewTarget::Column(column.id.clone()),
        });
        let start = index_of(columns, index, 0);
        let marks = Marks {
            left: (slot == 0 && first > 0).then(|| ("‹", ViewTarget::FirstColumn(first - 1))),
            right: (slot + 1 == shown && first + shown < columns.len())
                .then(|| ("›", ViewTarget::FirstColumn(first + 1))),
        };
        render_column(
            buffer,
            rect,
            view,
            column,
            start,
            marks,
            compact,
            ui,
            highlighted.and_then(|(at, place)| (at == index).then_some(place)),
            palette,
            hits,
        );
    }
}

/// The marks at the ends of a heading, each with what a press on it does.
struct Marks {
    left: Option<(&'static str, ViewTarget)>,
    right: Option<(&'static str, ViewTarget)>,
}

/// Draws a column's heading on the one row `rect`: its title, its count and
/// the cards scrolled past `above`. Returns the marks' places.
fn render_heading(
    buffer: &mut Buffer,
    rect: Rect,
    column: &PluginViewColumn,
    above: usize,
    marks: Marks,
    palette: &Palette,
) -> Vec<(Rect, ViewTarget)> {
    let mut placed = Vec::new();
    let mut x = rect.x;
    let mut right = rect.right();
    let style = Style::default().fg(palette.accent);
    if let Some((glyph, target)) = marks.left {
        put_text(buffer, x, rect.y, 1, glyph, style);
        placed.push((Rect::new(x, rect.y, 1, 1), target));
        x += 2;
    }
    if let Some((glyph, target)) = marks.right {
        right -= 1;
        put_text(buffer, right, rect.y, 1, glyph, style);
        placed.push((Rect::new(right, rect.y, 1, 1), target));
    }
    let count = column
        .count
        .clone()
        .unwrap_or_else(|| column.items.len().to_string());
    let room = right.saturating_sub(x);
    put_text(
        buffer,
        x,
        rect.y,
        room,
        &column.title,
        Style::default()
            .fg(palette.text)
            .add_modifier(Modifier::BOLD),
    );
    let after = x + super::render::display_width(&column.title) + 1;
    if after < right {
        let count = if above > 0 {
            format!("{count} ↑{above}")
        } else {
            count
        };
        put_text(
            buffer,
            after,
            rect.y,
            right - after,
            &count,
            Style::default().fg(tone_color(column.tone, palette)),
        );
    }
    placed
}

/// The line a column without cards shows.
fn render_empty(buffer: &mut Buffer, rect: Rect, column: &PluginViewColumn, style: Style) {
    put_text(
        buffer,
        rect.x,
        rect.y,
        rect.width,
        column.empty.as_deref().unwrap_or("—"),
        style,
    );
}

#[allow(clippy::too_many_arguments)] // Why: one call site, and a struct would only rename them.
fn render_column(
    buffer: &mut Buffer,
    rect: Rect,
    view: &str,
    column: &PluginViewColumn,
    start: usize,
    marks: Marks,
    compact: bool,
    ui: &ViewUi,
    highlighted: Option<usize>,
    palette: &Palette,
    hits: &mut Vec<ViewHit>,
) {
    let scroll = ui
        .column_scroll
        .get(&column.id)
        .copied()
        .unwrap_or(0)
        .min(column.items.len().saturating_sub(1));
    for (rect, target) in render_heading(buffer, rect, column, scroll, marks, palette) {
        hits.push(ViewHit {
            rect,
            view: view.to_string(),
            target,
        });
    }
    let muted = Style::default().fg(palette.overlay0);
    let bottom = rect.bottom();
    let mut y = rect.y + 1;
    // Why: a board one row tall has room for the headings only.
    if y >= bottom {
        return;
    }
    if column.items.is_empty() {
        render_empty(buffer, Rect::new(rect.x, y, rect.width, 1), column, muted);
        return;
    }
    let mut drawn = cards_drawn(&column.items, scroll, rect.width, bottom - y, compact);
    // Why the row kept here too: a first card taller than the column is
    // cut, and the cut must leave the row that says cards remain below.
    let floor = if column.items.len() > scroll + drawn {
        bottom - 1
    } else {
        bottom
    };
    if y >= floor {
        drawn = 0;
    }
    for (place, item) in column.items.iter().enumerate().skip(scroll).take(drawn) {
        let height = card_height(item, rect.width, compact);
        let card = Rect::new(rect.x, y, rect.width, height.min(floor - y));
        if compact {
            render_line_card(
                buffer,
                card,
                item,
                highlighted == Some(place),
                ui.mark_room,
                palette,
            );
        } else {
            render_card(buffer, card, item, highlighted == Some(place), palette);
        }
        hits.push(ViewHit {
            rect: card,
            view: view.to_string(),
            target: ViewTarget::Item {
                id: item.id.clone(),
                index: start + place,
            },
        });
        y = y.saturating_add(height).min(floor);
    }
    let left = column.items.len() - scroll - drawn;
    if left > 0 && y < bottom {
        put_text(
            buffer,
            rect.x,
            y,
            rect.width,
            &format!("↓ {left} more"),
            muted,
        );
    }
}

/// A compact card: its tone's mark, its title cut to one row, and its first
/// badge at the right end when there is room.
fn render_line_card(
    buffer: &mut Buffer,
    card: Rect,
    item: &PluginViewItem,
    on: bool,
    mark_room: u16,
    palette: &Palette,
) {
    if card.width < 2 || card.height == 0 {
        return;
    }
    let base = if on {
        Style::default()
            .fg(palette.text)
            .bg(palette.surface1)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette.text)
    };
    put_text(
        buffer,
        card.x,
        card.y,
        card.width,
        &" ".repeat(usize::from(card.width)),
        base,
    );
    let card = Rect {
        width: card
            .width
            .saturating_sub(super::assumptions::card_mark_room(mark_room, &item.id))
            .max(2),
        ..card
    };
    let mark = if on { "▶" } else { "▌" };
    let tone = if on {
        palette.accent
    } else {
        item.tone
            .map_or(palette.surface1, |tone| tone_color(Some(tone), palette))
    };
    put_text(buffer, card.x, card.y, 1, mark, base.fg(tone));
    // The same first badge the full card and herdr-gpui show: `badge`
    // before `badges`.
    let badge = item
        .badge
        .as_deref()
        .or_else(|| item.badges.first().map(|badge| badge.text.as_str()))
        .filter(|text| super::render::display_width(text) + 8 < card.width);
    let badge_width = badge.map_or(0, |text| super::render::display_width(text) + 1);
    let room = card.width - 2 - badge_width;
    let title = wrap(&item.label, room, 1).remove(0);
    put_text(buffer, card.x + 2, card.y, room, &title, base);
    if let Some(text) = badge {
        put_text(
            buffer,
            card.right() - badge_width + 1,
            card.y,
            badge_width - 1,
            text,
            base.fg(palette.overlay0),
        );
    }
}

fn render_card(
    buffer: &mut Buffer,
    card: Rect,
    item: &PluginViewItem,
    on: bool,
    palette: &Palette,
) {
    if card.width < 3 || card.height == 0 {
        return;
    }
    let (edge, glyphs) = if on {
        (
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
            ['┏', '━', '┓', '┃', '┗', '┛'],
        )
    } else {
        (
            Style::default().fg(palette.surface1),
            ['┌', '─', '┐', '│', '└', '┘'],
        )
    };
    let inner = card.width - 2;
    let line = |left: char, fill: char, right: char| {
        let mut text = String::new();
        text.push(left);
        text.extend(std::iter::repeat_n(fill, usize::from(inner)));
        text.push(right);
        text
    };
    put_text(
        buffer,
        card.x,
        card.y,
        card.width,
        &line(glyphs[0], glyphs[1], glyphs[2]),
        edge,
    );
    let last = card.y + card.height - 1;
    for (offset, content) in card_lines(item, inner).into_iter().enumerate() {
        let y = card.y + 1 + offset as u16;
        if y >= last {
            break;
        }
        put_text(buffer, card.x, y, 1, &glyphs[3].to_string(), edge);
        put_text(
            buffer,
            card.x + card.width - 1,
            y,
            1,
            &glyphs[3].to_string(),
            edge,
        );
        let x = card.x + 1;
        match content {
            CardLine::Title(text) => put_text(
                buffer,
                x,
                y,
                inner,
                &text,
                Style::default()
                    .fg(palette.text)
                    .add_modifier(Modifier::BOLD),
            ),
            CardLine::Muted(text) => {
                put_text(
                    buffer,
                    x,
                    y,
                    inner,
                    text,
                    Style::default().fg(palette.overlay0),
                );
            }
            CardLine::Progress(progress) => {
                let filled = (progress.clamp(0.0, 1.0) * f32::from(inner)).round() as usize;
                let bar: String = std::iter::repeat_n('▓', filled)
                    .chain(std::iter::repeat_n('░', usize::from(inner) - filled))
                    .collect();
                put_text(
                    buffer,
                    x,
                    y,
                    inner,
                    &bar,
                    Style::default().fg(tone_color(item.tone, palette)),
                );
            }
            CardLine::Badges => {
                let mut at = x;
                let badges = item
                    .badge
                    .as_deref()
                    .map(|badge| (badge, item.tone))
                    .into_iter()
                    .chain(
                        item.badges
                            .iter()
                            .map(|badge| (badge.text.as_str(), badge.tone)),
                    );
                for (text, tone) in badges {
                    let room = (x + inner).saturating_sub(at);
                    if room == 0 {
                        break;
                    }
                    put_text(
                        buffer,
                        at,
                        y,
                        room,
                        text,
                        Style::default().fg(tone_color(tone, palette)),
                    );
                    at = at.saturating_add(super::render::display_width(text) + 1);
                }
            }
        }
    }
    put_text(
        buffer,
        card.x,
        last,
        card.width,
        &line(glyphs[4], glyphs[1], glyphs[5]),
        edge,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn card(id: &str, label: &str) -> PluginViewItem {
        PluginViewItem {
            id: id.into(),
            label: label.into(),
            ..PluginViewItem::default()
        }
    }

    pub(super) fn column(id: &str, cards: Vec<PluginViewItem>) -> PluginViewColumn {
        PluginViewColumn {
            id: id.into(),
            title: id.to_uppercase(),
            items: cards,
            ..PluginViewColumn::default()
        }
    }

    pub(super) fn board() -> Vec<PluginViewColumn> {
        vec![
            column(
                "a",
                vec![card("a1", "one"), card("a2", "two"), card("a3", "three")],
            ),
            column("b", Vec::new()),
            column("c", vec![card("c1", "four")]),
        ]
    }

    fn text(buffer: &Buffer) -> Vec<String> {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn draw(
        columns: &[PluginViewColumn],
        width: u16,
        height: u16,
        ui: &mut ViewUi,
    ) -> (Vec<String>, Vec<ViewHit>) {
        draw_as(columns, width, height, false, ui)
    }

    fn draw_as(
        columns: &[PluginViewColumn],
        width: u16,
        height: u16,
        compact: bool,
        ui: &mut ViewUi,
    ) -> (Vec<String>, Vec<ViewHit>) {
        // Why side by side: these tests page and scroll single columns.
        draw_in(columns, width, height, compact, Some(false), ui)
    }

    pub(super) fn draw_in(
        columns: &[PluginViewColumn],
        width: u16,
        height: u16,
        compact: bool,
        vertical: Option<bool>,
        ui: &mut ViewUi,
    ) -> (Vec<String>, Vec<ViewHit>) {
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        let mut hits = Vec::new();
        let palette = crate::app::state::Palette::catppuccin();
        render_board(
            &mut buffer,
            area,
            "ex.board",
            columns,
            compact,
            vertical,
            ui,
            &palette,
            &mut hits,
        );
        (text(&buffer), hits)
    }

    #[test]
    fn keys_count_cards_column_by_column_and_left_right_skip_empty_columns() {
        let columns = board();
        let ids: Vec<String> = board_rows(&columns).into_iter().map(|row| row.id).collect();
        assert_eq!(ids, ["a1", "a2", "a3", "c1"]);
        assert_eq!(
            board_step(&columns, 2, true),
            Some(3),
            "a3 → c1, past the empty b"
        );
        assert_eq!(
            board_step(&columns, 3, false),
            Some(0),
            "c1 → a1, the same place"
        );
        assert_eq!(board_step(&columns, 3, true), None, "nothing right of c");
    }

    #[test]
    fn a_title_wraps_to_three_lines_and_ends_in_an_ellipsis() {
        assert_eq!(wrap("abcdefgh", 3, 3), ["abc", "def", "gh"]);
        assert_eq!(wrap("abcdefghijk", 3, 3), ["abc", "def", "gh…"]);
        assert_eq!(wrap("日本語の題", 4, 3), ["日本", "語の", "題"]);
    }

    #[test]
    fn columns_share_the_width_and_cards_draw_in_boxes_with_counts_and_empty_text() {
        let mut ui = ViewUi::default();
        let (lines, hits) = draw(&board(), 56, 12, &mut ui);
        assert!(lines[0].starts_with("A 3"), "{lines:?}");
        assert!(lines[0].contains("B 0"), "{lines:?}");
        assert!(lines[0].contains("C 1"), "{lines:?}");
        assert!(lines[1].starts_with("┌"), "{lines:?}");
        assert!(lines[2].starts_with("│one"), "{lines:?}");
        assert!(
            lines[1].contains("—"),
            "the empty column says so: {lines:?}"
        );
        let cards: Vec<&ViewTarget> = hits
            .iter()
            .map(|hit| &hit.target)
            .filter(|target| matches!(target, ViewTarget::Item { .. }))
            .collect();
        assert_eq!(cards.len(), 4);
        assert!(hits
            .iter()
            .any(|hit| hit.target == ViewTarget::Column("b".into())));
    }

    #[test]
    fn a_narrow_board_shows_some_columns_and_the_marks_move_the_window() {
        let mut ui = ViewUi::default();
        let (lines, hits) = draw(&board(), 20, 12, &mut ui);
        assert!(lines[0].starts_with("A 3"), "{lines:?}");
        assert!(lines[0].ends_with('›'), "{lines:?}");
        assert!(hits
            .iter()
            .any(|hit| hit.target == ViewTarget::FirstColumn(1)));
        ui.highlighted = Some(3);
        ui.reveal = true;
        let (lines, _) = draw(&board(), 20, 12, &mut ui);
        assert_eq!(ui.first_column, 2, "the highlighted c1 is in view");
        assert!(lines[0].starts_with("‹ C 1"), "{lines:?}");
    }

    #[test]
    fn a_key_moved_card_is_one_the_column_draws_when_the_more_line_takes_a_row() {
        let columns = vec![column(
            "a",
            vec![card("a1", "one"), card("a2", "two"), card("a3", "three")],
        )];
        let mut ui = ViewUi {
            highlighted: Some(1),
            reveal: true,
            ..ViewUi::default()
        };
        // Body of 6 rows: two cards of 3 would fill it, but a third follows
        // and "↓ N more" needs a row.
        let (lines, hits) = draw(&columns, 20, 7, &mut ui);
        assert!(
            lines.iter().any(|line| line.starts_with("┃two")),
            "{lines:?}"
        );
        assert!(hits.iter().any(|hit| matches!(
            &hit.target,
            ViewTarget::Item { id, .. } if id == "a2"
        )));
    }

    #[test]
    fn a_wide_drawing_does_not_undo_where_a_narrow_one_was_paged_to() {
        let mut ui = ViewUi {
            first_column: 1,
            ..ViewUi::default()
        };
        draw(&board(), 56, 12, &mut ui);
        let (lines, _) = draw(&board(), 20, 12, &mut ui);
        assert!(lines[0].starts_with("‹ B 0"), "{lines:?}");
    }

    #[test]
    fn a_compact_board_draws_each_card_on_one_row_with_its_first_badge_at_the_end() {
        let tagged = PluginViewItem {
            badges: vec![crate::api::schema::PluginViewBadge {
                text: "web".into(),
                tone: None,
            }],
            ..card("a1", "one")
        };
        let columns = vec![column(
            "a",
            vec![tagged, card("a2", "two"), card("a3", "three")],
        )];
        let mut ui = ViewUi {
            highlighted: Some(1),
            ..ViewUi::default()
        };
        let (lines, hits) = draw_as(&columns, 20, 4, true, &mut ui);
        assert_eq!(lines[1], "▌ one            web");
        assert_eq!(lines[2], "▶ two");
        assert_eq!(lines[3], "▌ three");
        let rows: Vec<u16> = hits
            .iter()
            .filter(|hit| matches!(hit.target, ViewTarget::Item { .. }))
            .map(|hit| hit.rect.y)
            .collect();
        assert_eq!(rows, [1, 2, 3], "each card is one row to press");
    }

    #[test]
    fn a_compact_card_shows_the_single_badge_before_the_list_as_the_full_card_does() {
        let both = PluginViewItem {
            badge: Some("main".into()),
            badges: vec![crate::api::schema::PluginViewBadge {
                text: "web".into(),
                tone: None,
            }],
            ..card("a1", "one")
        };
        let single = PluginViewItem {
            badge: Some("api".into()),
            ..card("a2", "two")
        };
        let columns = vec![column("a", vec![both, single])];
        let (lines, _) = draw_as(&columns, 20, 3, true, &mut ViewUi::default());
        assert_eq!(
            &lines[1..],
            ["▌ one           main", "▌ two            api"]
        );
    }

    #[test]
    fn a_compact_column_too_short_still_says_how_many_are_below() {
        let columns = vec![column(
            "a",
            vec![card("a1", "one"), card("a2", "two"), card("a3", "three")],
        )];
        let (lines, _) = draw_as(&columns, 20, 3, true, &mut ViewUi::default());
        assert_eq!(&lines[1..], ["▌ one", "↓ 2 more"]);
    }

    #[test]
    fn a_board_one_row_tall_draws_only_the_headings() {
        let area = Rect::new(0, 0, 56, 2);
        let mut buffer = Buffer::empty(area);
        let palette = crate::app::state::Palette::catppuccin();
        render_board(
            &mut buffer,
            Rect::new(0, 0, 56, 1),
            "ex.board",
            &board(),
            false,
            None,
            &mut ViewUi::default(),
            &palette,
            &mut Vec::new(),
        );
        assert_eq!(text(&buffer)[1], "", "nothing below the board's row");
    }

    #[test]
    fn a_column_wheeled_past_its_end_stores_its_last_card_so_one_wheel_up_moves() {
        let mut ui = ViewUi::default();
        ui.column_scroll.insert("c".into(), 20);
        draw(&board(), 56, 12, &mut ui);
        assert_eq!(ui.column_scroll.get("c"), Some(&0), "c holds one card");
    }

    #[test]
    fn a_first_card_taller_than_its_column_leaves_the_row_that_counts_the_cards_below() {
        let tall = PluginViewItem {
            detail: Some("x".into()),
            footer: Some("y".into()),
            progress: Some(0.5),
            ..card("a1", "one")
        };
        let columns = vec![column("a", vec![tall, card("a2", "two")])];
        let (lines, _) = draw(&columns, 20, 6, &mut ViewUi::default());
        assert_eq!(lines[5], "↓ 1 more", "{lines:?}");
    }

    #[test]
    fn a_board_drawn_twice_at_two_widths_keeps_the_key_moved_card_in_view_in_both() {
        let mut ui = ViewUi {
            highlighted: Some(3),
            reveal: true,
            ..ViewUi::default()
        };
        draw(&board(), 56, 12, &mut ui);
        let (lines, _) = draw(&board(), 20, 12, &mut ui);
        assert!(
            lines[0].starts_with("‹ C 1"),
            "the overlay follows too: {lines:?}"
        );
    }

    #[test]
    fn a_column_too_short_for_its_cards_says_how_many_are_below_and_scrolls_to_the_highlight() {
        let mut ui = ViewUi::default();
        let (lines, _) = draw(&board(), 56, 8, &mut ui);
        assert!(
            lines.iter().any(|line| line.starts_with("↓ 1 more")),
            "{lines:?}"
        );
        ui.highlighted = Some(2);
        ui.reveal = true;
        let (lines, _) = draw(&board(), 56, 8, &mut ui);
        assert!(
            lines.iter().any(|line| line.starts_with("┃three")),
            "{lines:?}"
        );
        assert!(
            lines[0].contains("↑"),
            "the heading says cards are above: {lines:?}"
        );
    }

    #[test]
    fn a_card_draws_its_badges_detail_progress_and_footer_and_the_highlight_is_bold() {
        let mut item = card("x", "Ship it");
        item.badge = Some("herdr".into());
        item.detail = Some("~/w".into());
        item.progress = Some(0.5);
        item.footer = Some("claude · 3m".into());
        let columns = vec![column("x", vec![item])];
        let mut ui = ViewUi {
            highlighted: Some(0),
            ..ViewUi::default()
        };
        let (lines, _) = draw(&columns, 20, 10, &mut ui);
        assert_eq!(
            &lines[1..8],
            [
                "┏━━━━━━━━━━━━━━━━━━┓",
                "┃Ship it           ┃",
                "┃herdr             ┃",
                "┃~/w               ┃",
                "┃▓▓▓▓▓▓▓▓▓░░░░░░░░░┃",
                "┃claude · 3m       ┃",
                "┗━━━━━━━━━━━━━━━━━━┛",
            ]
        );
    }
}
