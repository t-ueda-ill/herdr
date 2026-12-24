use super::assumptions_overlay::wrap;
use super::*;
use crate::client::shell::verify::{ClientVerifyOverlay, VerifyButton, VerifyScroll};

/// The title, the place, two blank rows, the note and the button rows.
const FIXED_ROWS: u16 = 7;
const NOTE: &str = "Runs with your rights, outside the agent's sandbox.";

fn body(overlay: &ClientVerifyOverlay, width: usize, p: &Palette) -> Vec<(String, Style)> {
    let base = Style::default().bg(p.panel_bg);
    let mut rows = Vec::new();
    for check in &overlay.run.checks {
        if !rows.is_empty() {
            rows.push((String::new(), base));
        }
        let (name, color) = if check.changed {
            (format!("{} · changed", check.name), p.yellow)
        } else {
            (check.name.clone(), p.overlay0)
        };
        rows.extend(
            wrap(&name, width)
                .into_iter()
                .map(|row| (row, base.fg(color))),
        );
        rows.extend(
            wrap(&check.run.replace('\t', "    "), width)
                .into_iter()
                .map(|row| (row, base.fg(p.text).add_modifier(Modifier::BOLD))),
        );
    }
    let run = &overlay.run;
    let guards = match run.guards.as_slice() {
        [] => "none".to_owned(),
        guards => guards.join(", "),
    };
    let auto = if run.auto {
        "whenever an agent stops"
    } else {
        "only when asked"
    };
    // Why also what is gone: a guard an agent took out is what matters most.
    for (title, text, shown, changed) in [
        (
            "decides what passes",
            guards.as_str(),
            !run.guards.is_empty(),
            run.guards_changed,
        ),
        ("runs", auto, run.auto, run.auto_changed),
    ] {
        if !shown && !changed {
            continue;
        }
        let (title, color) = if changed {
            (format!("{title} · changed"), p.yellow)
        } else {
            (title.to_owned(), p.overlay0)
        };
        rows.push((String::new(), base));
        for (text, style) in [(title.as_str(), base.fg(color)), (text, base.fg(p.text))] {
            rows.extend(wrap(text, width).into_iter().map(|row| (row, style)));
        }
    }
    rows
}

pub(super) fn render_verify_overlay(
    b: &mut Buffer,
    overlay: &ClientVerifyOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let width = 76u16.min(b.area.width.saturating_sub(4));
    let rows = body(overlay, usize::from(width.saturating_sub(4)).max(1), p);
    let wanted = u16::try_from(rows.len())
        .unwrap_or(u16::MAX)
        .saturating_add(FIXED_ROWS + 2);
    let area = popup(b.area, width, wanted)?;
    let inner = panel(b, area, p.accent, p.panel_bg)?;
    let inner = Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    );
    let base = Style::default().bg(p.panel_bg);
    let line = |b: &mut Buffer, y: u16, text: &str, style: Style| {
        put_text(b, inner.x, y, inner.width, text, style);
    };
    line(
        b,
        inner.y,
        "Run these checks?",
        base.fg(p.accent).add_modifier(Modifier::BOLD),
    );
    let run = &overlay.run;
    let place = if run.location.id == "local" {
        run.top.clone()
    } else {
        format!("{} {}", run.location.id, run.top)
    };
    line(b, inner.y + 1, &place, base.fg(p.overlay0));
    let view = inner.height.saturating_sub(FIXED_ROWS);
    let max_scroll = rows.len().saturating_sub(usize::from(view));
    let scroll = if overlay.width == width {
        overlay.scroll.min(max_scroll)
    } else {
        0
    };
    for (offset, (text, style)) in rows.iter().skip(scroll).take(usize::from(view)).enumerate() {
        line(b, inner.y + 3 + offset as u16, text, *style);
    }
    let note_y = inner.bottom().saturating_sub(3);
    match (&overlay.error, overlay.sending) {
        (Some(error), _) => line(b, note_y, error, base.fg(p.red)),
        (None, true) => line(b, note_y, "sending…", base.fg(p.accent)),
        (None, false) => line(b, note_y, NOTE, base.fg(p.overlay0)),
    }
    let go = if scroll < max_scroll {
        (" ↵ show the rest ", VerifyButton::More)
    } else {
        (" ↵ allow and run ", VerifyButton::Allow)
    };
    let mut x = inner.x;
    let mut buttons = Vec::new();
    for (label, action) in [go, (" esc cancel ", VerifyButton::Cancel)] {
        let width = display_width(label);
        if x + width > inner.right() {
            continue;
        }
        let rect = Rect::new(x, inner.bottom().saturating_sub(1), width, 1);
        let style = if action == VerifyButton::Cancel {
            Style::default().fg(p.text).bg(p.surface0)
        } else {
            Style::default().fg(p.accent_foreground()).bg(p.accent)
        };
        button(b, rect, label, style.add_modifier(Modifier::BOLD));
        buttons.push((rect, action));
        x += width + 1;
    }
    Some(OverlayRender {
        area,
        verify_buttons: buttons,
        // Why none without a row for the commands: nobody could read them.
        verify_scroll: (view > 0).then_some(VerifyScroll {
            most: max_scroll,
            page: usize::from(view),
            at: scroll,
            width,
        }),
        ..OverlayRender::default()
    })
}
