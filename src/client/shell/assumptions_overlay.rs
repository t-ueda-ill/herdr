use super::*;
use crate::api::schema::AssumptionVerdict;
use crate::client::shell::assumptions::{
    AssumptionItems, AssumptionsButton, AssumptionsPage, ClientAssumptionsOverlay,
};
use unicode_segmentation::UnicodeSegmentation;

/// The title, a blank row, and the reply, hint and button rows.
const FIXED_ROWS: u16 = 6;

/// `text` in rows of `width` cells, broken at spaces where it has them.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut row = String::new();
        for word in line.split_word_bounds() {
            if display_width(&row) as usize + display_width(word) as usize > width
                && !row.is_empty()
            {
                rows.push(std::mem::take(&mut row).trim_end().to_string());
                if word.trim().is_empty() {
                    continue;
                }
            }
            for grapheme in word.graphemes(true) {
                if display_width(&row) as usize + display_width(grapheme) as usize > width {
                    rows.push(std::mem::take(&mut row));
                }
                row.push_str(grapheme);
            }
        }
        rows.push(row);
    }
    rows
}

fn body(overlay: &ClientAssumptionsOverlay, width: usize, p: &Palette) -> Vec<(String, Style)> {
    let text = Style::default().fg(p.text).bg(p.panel_bg);
    let muted = Style::default().fg(p.overlay0).bg(p.panel_bg);
    let styled = |content: &str, style: Style| {
        wrap(content, width)
            .into_iter()
            .map(move |row| (row, style))
            .collect::<Vec<_>>()
    };
    match &overlay.page {
        AssumptionsPage::Items(items) => {
            let Some(item) = items.items.get(items.at) else {
                return Vec::new();
            };
            let mut rows = styled(&item.decided, text.add_modifier(Modifier::BOLD));
            for (label, content) in [("Basis", &item.basis), ("If wrong", &item.if_wrong)] {
                if !content.is_empty() {
                    rows.push((String::new(), text));
                    rows.push((label.into(), muted));
                    rows.extend(styled(content, text));
                }
            }
            rows
        }
        AssumptionsPage::Text(written) => styled(written, text),
        AssumptionsPage::Failed(reason) => styled(reason, text),
        AssumptionsPage::AllowOffHost { .. } => styled(
            "This agent runs over ssh or in a container, where herdr cannot verify it. \
             Allow herdr to send it this question and your replies while the connection lasts?",
            text,
        ),
    }
}

/// The reply to the item shown, or where it is typed.
fn render_reply(
    b: &mut Buffer,
    area: Rect,
    items: &AssumptionItems,
    p: &Palette,
) -> Option<crate::protocol::CursorState> {
    let base = Style::default().bg(p.panel_bg);
    if let Some(editor) = &items.editor {
        put_text(b, area.x, area.y, 2, "> ", base.fg(p.accent));
        return crate::client::shell::text_editor::render(
            b,
            Rect::new(area.x + 2, area.y, area.width.saturating_sub(2), 1),
            editor,
            base.fg(p.text),
        );
    }
    let reply = items.replies.get(items.at)?.as_ref()?;
    let (text, color) = match (reply.verdict, reply.text.as_deref()) {
        (_, Some(text)) => (format!("> {text}"), p.text),
        (Some(AssumptionVerdict::Right), None) => ("right".into(), p.green),
        (Some(AssumptionVerdict::Wrong), None) => ("wrong".into(), p.red),
        (None, None) => return None,
    };
    put_text(b, area.x, area.y, area.width, &text, base.fg(color));
    None
}

pub(super) fn render_assumptions_overlay(
    b: &mut Buffer,
    overlay: &ClientAssumptionsOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let width = 76u16.min(b.area.width.saturating_sub(4));
    let rows = body(overlay, usize::from(width.saturating_sub(4)).max(1), p);
    let wanted = u16::try_from(rows.len())
        .unwrap_or(u16::MAX)
        .saturating_add(FIXED_ROWS + 2);
    let area = popup(b.area, width, wanted.max(12))?;
    let inner = panel(b, area, p.accent, p.panel_bg)?;
    let inner = Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    );
    let base = Style::default().bg(p.panel_bg);
    put_text(
        b,
        inner.x,
        inner.y,
        inner.width,
        &overlay.agent,
        base.fg(p.accent).add_modifier(Modifier::BOLD),
    );
    if let AssumptionsPage::Items(items) = &overlay.page {
        let place = format!("{}/{}", items.at + 1, items.items.len());
        let width = display_width(&place).min(inner.width);
        put_text(
            b,
            inner.right() - width,
            inner.y,
            width,
            &place,
            base.fg(p.overlay0),
        );
    }
    let view = inner.height.saturating_sub(FIXED_ROWS);
    let max_scroll = rows.len().saturating_sub(usize::from(view));
    let scroll = overlay.scroll.min(max_scroll);
    for (offset, (text, style)) in rows.iter().skip(scroll).take(usize::from(view)).enumerate() {
        put_text(
            b,
            inner.x,
            inner.y + 2 + offset as u16,
            inner.width,
            text,
            *style,
        );
    }
    let bottom = inner.bottom();
    let mut cursor = None;
    let note_y = bottom.saturating_sub(2);
    if let Some(error) = &overlay.error {
        put_text(b, inner.x, note_y, inner.width, error, base.fg(p.red));
    } else if overlay.sending {
        put_text(
            b,
            inner.x,
            note_y,
            inner.width,
            "sending…",
            base.fg(p.accent),
        );
    } else if matches!(overlay.page, AssumptionsPage::Items(_)) {
        put_text(
            b,
            inner.x,
            note_y,
            inner.width,
            "Only what the agent noticed itself.",
            base.fg(p.overlay0),
        );
    }
    if let AssumptionsPage::Items(items) = &overlay.page {
        let reply = Rect::new(inner.x, bottom.saturating_sub(3), inner.width, 1);
        cursor = render_reply(b, reply, items, p);
    }
    Some(OverlayRender {
        area,
        assumptions_buttons: render_buttons(b, inner, overlay, p),
        assumptions_max_scroll: max_scroll,
        cursor,
        ..OverlayRender::default()
    })
}

/// The buttons of the page and whether each is the one Enter presses.
fn buttons(page: &AssumptionsPage) -> Vec<(&'static str, AssumptionsButton, bool)> {
    use AssumptionsButton as B;
    match page {
        AssumptionsPage::Items(items) if items.editor.is_some() => {
            vec![(" ↵ keep ", B::Go, true), (" esc back ", B::Close, false)]
        }
        AssumptionsPage::Items(items) => {
            let mut buttons = Vec::new();
            if items.complete() {
                buttons.push((" ↵ send ", B::Go, true));
            }
            buttons.extend([
                (" y right ", B::Right, false),
                (" n wrong ", B::Wrong, false),
                (" e answer ", B::Words, false),
            ]);
            if items.items.len() > 1 {
                buttons.extend([(" ← ", B::Previous, false), (" → ", B::Next, false)]);
            }
            buttons.extend([
                (" esc ", B::Close, false),
                (" r ask again ", B::AskAgain, false),
            ]);
            buttons
        }
        AssumptionsPage::Text(_) | AssumptionsPage::Failed(_) => {
            vec![(" ↵ ask again ", B::Go, true), (" esc ", B::Close, false)]
        }
        AssumptionsPage::AllowOffHost { .. } => vec![
            (" ↵ allow and send ", B::Go, true),
            (" esc cancel ", B::Close, false),
        ],
    }
}

fn render_buttons(
    b: &mut Buffer,
    inner: Rect,
    overlay: &ClientAssumptionsOverlay,
    p: &Palette,
) -> Vec<(Rect, AssumptionsButton)> {
    let y = inner.bottom().saturating_sub(1);
    let mut x = inner.x;
    let mut hits = Vec::new();
    let buttons = buttons(&overlay.page);
    // Why kept: a click outside does not close the screen, so without this
    // button the mouse could not leave it.
    let mut close_room = buttons
        .iter()
        .find(|(_, action, _)| *action == AssumptionsButton::Close)
        .map_or(0, |(label, ..)| display_width(label));
    for (label, action, primary) in buttons {
        let width = display_width(label);
        let room = if action == AssumptionsButton::Close {
            std::mem::take(&mut close_room);
            0
        } else if close_room > 0 {
            close_room + 1
        } else {
            0
        };
        // Why left out and not cut: each has a key, and a cut one misleads.
        if x + width + room > inner.right() {
            continue;
        }
        let rect = Rect::new(x, y, width, 1);
        let style = if primary {
            Style::default().fg(p.accent_foreground()).bg(p.accent)
        } else {
            Style::default().fg(p.text).bg(p.surface0)
        };
        button(b, rect, label, style.add_modifier(Modifier::BOLD));
        hits.push((rect, action));
        x += width + 1;
    }
    hits
}
