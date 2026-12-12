use super::super::recording::ClientRecordingOverlay;
use super::*;

pub(super) fn render_recording_overlay(
    b: &mut Buffer,
    dialog: &ClientRecordingOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let popup = popup(b.area, 68, 11)?;
    let inner = panel(b, popup, p.accent, p.panel_bg)?;
    put_text(
        b,
        inner.x,
        inner.y,
        inner.width,
        &dialog.title,
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    put_text(
        b,
        inner.x,
        inner.y + 2,
        inner.width,
        " folder",
        Style::default().fg(p.overlay0).bg(p.panel_bg),
    );
    let input = Rect::new(inner.x, inner.y + 3, inner.width, 1);
    b.set_style(input, Style::default().fg(p.text).bg(p.surface0));
    let cursor = text_editor::render(
        b,
        Rect::new(input.x + 1, input.y, input.width.saturating_sub(1), 1),
        &dialog.folder,
        Style::default().fg(p.text).bg(p.surface0),
    );
    let toggle_label = if dialog.input {
        " [x] record typed input  tab"
    } else {
        " [ ] record typed input  tab"
    };
    let toggle = Rect::new(
        inner.x,
        inner.y + 5,
        (toggle_label.chars().count() as u16).min(inner.width),
        1,
    );
    put_text(
        b,
        toggle.x,
        toggle.y,
        toggle.width,
        toggle_label,
        Style::default().fg(p.text).bg(p.panel_bg),
    );
    if dialog.starting {
        put_text(
            b,
            inner.x,
            inner.y + 6,
            inner.width,
            " starting…",
            Style::default().fg(p.accent).bg(p.panel_bg),
        );
    } else if let Some(error) = dialog.error.as_deref() {
        put_text(
            b,
            inner.x,
            inner.y + 6,
            inner.width,
            &format!(" {error}"),
            Style::default().fg(p.red).bg(p.panel_bg),
        );
    }
    let buttons = row(inner, &[11, 12], 2, 7);
    let [primary, cancel] = buttons.as_slice() else {
        return None;
    };
    button(
        b,
        *primary,
        " ↵ record ",
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD),
    );
    button(
        b,
        *cancel,
        " esc cancel ",
        Style::default()
            .fg(p.text)
            .bg(p.surface0)
            .add_modifier(Modifier::BOLD),
    );
    Some(OverlayRender {
        area: popup,
        primary: *primary,
        secondary: toggle,
        cancel: *cancel,
        cursor: cursor.filter(|_| !dialog.starting),
        ..OverlayRender::default()
    })
}
