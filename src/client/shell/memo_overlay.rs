use super::*;
use crate::client::shell::memo::{ClientMemoOverlay, MemoButton};
use crate::client::shell::memo_editor::{grapheme_cells, MemoEditor};
use unicode_segmentation::UnicodeSegmentation;

/// Draws the memo's rows around the cursor, then the button line.
pub(super) fn render_memo_overlay(
    b: &mut Buffer,
    overlay: &ClientMemoOverlay,
    memo: &MemoEditor,
    p: &Palette,
) -> Option<OverlayRender> {
    let popup = popup(b.area, 80, b.area.height.saturating_sub(2).min(24))?;
    let inner = panel(b, popup, p.accent, p.panel_bg)?;
    put_text(
        b,
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(1),
        "memo",
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    // Why one blank column on each side: the cursor at a row's end needs a
    // cell, and the border must not touch the text.
    let body = Rect::new(
        inner.x + 1,
        inner.y + 1,
        inner.width.saturating_sub(2),
        inner.height.saturating_sub(2),
    );
    let text_style = Style::default().fg(p.text).bg(p.panel_bg);
    let view = memo.view(body.width, body.height);
    let scroll = view.scroll;
    for (offset, row) in view
        .rows
        .iter()
        .skip(scroll)
        .take(usize::from(body.height))
        .enumerate()
    {
        let y = body.y + offset as u16;
        let mut x = body.x;
        for grapheme in memo.as_str()[row.start..row.end].graphemes(true) {
            let cells = u16::try_from(grapheme_cells(grapheme)).unwrap_or(u16::MAX);
            let room = body.right().saturating_sub(x);
            // Why a stand-in past two cells: the frame encoder writes a cell's
            // whole symbol, so a cluster of many marks would spill out.
            let symbol = match grapheme {
                "\t" => "    ",
                _ if cells > 2 => "\u{fffd}",
                _ => grapheme,
            };
            put_text(b, x, y, cells.min(room), symbol, text_style);
            x = x.saturating_add(cells);
        }
    }
    let (cursor_row, cursor_column) = view.cursor;
    // Why the cursor may sit one past the body: a full row's end must not
    // share a cell with its last character, and the panel keeps that column.
    let cursor =
        (cursor_row >= scroll && cursor_row < scroll + usize::from(body.height)).then(|| {
            crate::protocol::CursorState {
                x: body.x
                    + u16::try_from(cursor_column)
                        .unwrap_or(u16::MAX)
                        .min(body.width),
                y: body.y + (cursor_row - scroll) as u16,
                visible: true,
                shape: 0,
            }
        });
    let buttons = render_buttons(b, inner, overlay, memo, p);
    Some(OverlayRender {
        area: popup,
        memo_popup: popup,
        memo_body: body,
        memo_buttons: buttons,
        memo_scroll: scroll,
        cursor,
        ..OverlayRender::default()
    })
}

/// `label · label` on the last line, and the status or the line count at its
/// right end. Buttons that do not fit are left out from the right.
fn render_buttons(
    b: &mut Buffer,
    inner: Rect,
    overlay: &ClientMemoOverlay,
    memo: &MemoEditor,
    p: &Palette,
) -> Vec<(Rect, MemoButton)> {
    const SEPARATOR: &str = " · ";
    let y = inner.bottom().saturating_sub(1);
    let (status, color) = match overlay.status {
        Some(status @ crate::client::shell::memo::MemoStatus::Copied) => {
            (status.label().to_owned(), p.green)
        }
        Some(status) => (status.label().to_owned(), p.red),
        None => match memo.line_count() {
            _ if memo.is_empty() => (String::new(), p.overlay0),
            1 => ("1 line".to_owned(), p.overlay0),
            lines => (format!("{lines} lines"), p.overlay0),
        },
    };
    let status_width = display_width(&status);
    let status_x = inner.right().saturating_sub(status_width + 1);
    let status_fits = |buttons_end: u16| status_x > buttons_end;
    if overlay.status.is_some() && status_fits(inner.x) {
        put_text(
            b,
            status_x,
            y,
            status_width,
            &status,
            Style::default().fg(color).bg(p.panel_bg),
        );
    }
    // Why only a message wins over the last buttons: a refused paste must
    // say so, but the line count must not push out `clear`, which has no key.
    let buttons_right = if overlay.status.is_some() {
        status_x.saturating_sub(1)
    } else {
        inner.right()
    };
    let mut x = inner.x + 1;
    let mut hits = Vec::new();
    for (position, (button, label)) in MemoButton::ALL.iter().enumerate() {
        let separator = if position == 0 { "" } else { SEPARATOR };
        let width = display_width(separator) + display_width(label);
        if x.saturating_add(width) > buttons_right {
            break;
        }
        put_text(
            b,
            x,
            y,
            display_width(separator),
            separator,
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
        let rect = Rect::new(x + display_width(separator), y, display_width(label), 1);
        put_text(
            b,
            rect.x,
            rect.y,
            rect.width,
            label,
            Style::default().fg(p.text).bg(p.panel_bg),
        );
        hits.push((rect, *button));
        x = rect.right();
    }
    if overlay.status.is_none() && status_fits(x) {
        put_text(
            b,
            status_x,
            y,
            status_width,
            &status,
            Style::default().fg(color).bg(p.panel_bg),
        );
    }
    hits
}
