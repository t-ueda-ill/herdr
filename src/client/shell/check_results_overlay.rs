use super::assumptions_overlay::wrap;
use super::*;
use crate::api::schema::{VerifyCheck, VerifyState};
use crate::client::shell::check_results::{
    CheckResultsButton, CheckResultsPage, ClientCheckResultsOverlay, ShownResult,
};

/// The title and a blank row above, a blank, the note, the news and the button
/// rows below.
const FIXED_ROWS: u16 = 6;
const OUTPUT_ROWS: usize = 16;

fn check_row(check: &VerifyCheck, runs: bool, p: &Palette) -> (String, Style) {
    let base = Style::default().bg(p.panel_bg);
    let (mark, ended, color) = match check.exit_code {
        _ if check.timed_out => ("✗", " · took too long".to_owned(), p.red),
        Some(0) => ("✓", String::new(), p.green),
        Some(code) => ("✗", format!(" · exited with {code}"), p.red),
        None if runs => ("…", String::new(), p.overlay0),
        None => ("·", " · did not run".to_owned(), p.overlay0),
    };
    (
        format!("{mark} {}  {}{ended}", check.name, check.run),
        base.fg(color),
    )
}

/// What came of each check, and why the result may not hold.
fn summary(result: &ShownResult, width: usize, p: &Palette) -> Vec<(String, Style)> {
    let base = Style::default().bg(p.panel_bg);
    let runs = result.run.state == VerifyState::Running;
    let mut rows: Vec<_> = result
        .run
        .checks
        .iter()
        .flat_map(|check| {
            let (text, style) = check_row(check, runs, p);
            wrap(&text, width)
                .into_iter()
                .map(move |row| (row, style))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut news = Vec::new();
    if let Some(reason) = &result.run.reason {
        news.push(reason.clone());
    }
    if let Some(status) = result.status.as_ref().filter(|_| result.outdated()) {
        let mut files = status.changed_since.join(", ");
        if status.changed_since_truncated {
            files.push_str(", …");
        }
        news.push(if files.is_empty() {
            "files changed since".into()
        } else {
            format!("changed since: {files}")
        });
    }
    if !news.is_empty() {
        rows.push((String::new(), base));
    }
    for text in news {
        rows.extend(
            wrap(&text, width)
                .into_iter()
                .map(|row| (row, base.fg(p.yellow))),
        );
    }
    rows
}

/// Why not named when only one check ran: the summary names it.
fn written(result: &ShownResult, width: usize, p: &Palette) -> Vec<(String, Style)> {
    let base = Style::default().bg(p.panel_bg);
    let mut rows = Vec::new();
    for (name, output) in &result.outputs {
        if result.run.checks.len() > 1 {
            if !rows.is_empty() {
                rows.push((String::new(), base));
            }
            rows.push((name.clone(), base.fg(p.overlay0)));
        }
        rows.extend(
            wrap(output, width)
                .into_iter()
                .map(|row| (row, base.fg(p.text))),
        );
    }
    rows
}

pub(super) fn render_check_results_overlay(
    b: &mut Buffer,
    overlay: &ClientCheckResultsOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let width = 90u16.min(b.area.width.saturating_sub(4));
    let text_width = usize::from(width.saturating_sub(4)).max(1);
    let base = Style::default().bg(p.panel_bg);
    let text = |content: &str| {
        wrap(content, text_width)
            .into_iter()
            .map(|row| (row, base.fg(p.text)))
            .collect::<Vec<_>>()
    };
    let (mut head, mut output) = match &overlay.page {
        _ if overlay.allow_off_host => (
            text(
                "This agent runs over ssh or in a container, where herdr cannot verify it. \
                 Allow herdr to send it the failure while the connection lasts?",
            ),
            Vec::new(),
        ),
        CheckResultsPage::Looking => (vec![("looking…".into(), base.fg(p.accent))], Vec::new()),
        CheckResultsPage::NoResult => (text("No checks ran here."), Vec::new()),
        CheckResultsPage::Failed(reason) => (text(reason), Vec::new()),
        CheckResultsPage::Result(result) => (
            summary(result, text_width, p),
            written(result, text_width, p),
        ),
    };
    let wanted = head.len() + 1 + output.len().min(OUTPUT_ROWS);
    let wanted = u16::try_from(wanted)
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
    let mut line = |y: u16, text: &str, style: Style| {
        put_text(b, inner.x, y, inner.width, text, style);
    };
    line(
        inner.y,
        &overlay.agent,
        base.fg(p.accent).add_modifier(Modifier::BOLD),
    );
    let view = usize::from(inner.height.saturating_sub(FIXED_ROWS));
    // Why together then: the summary stays above the output only while both
    // have room, and what does not fit must be a scroll away.
    let kept = match output.len() {
        0 => 0,
        rows => rows.min(view / 2) + 1,
    };
    if head.len() + kept > view {
        if !output.is_empty() {
            head.push((String::new(), base));
            head.append(&mut output);
        }
        output = std::mem::take(&mut head);
    }
    let top = inner.y + 2;
    for (offset, (text, style)) in head.iter().take(view).enumerate() {
        line(top + offset as u16, text, *style);
    }
    let output_y = if head.is_empty() { 0 } else { head.len() + 1 };
    let output_view = view.saturating_sub(output_y);
    let max_scroll = output.len().saturating_sub(output_view);
    let end = output.len() - overlay.from_end.min(max_scroll);
    let from = end.saturating_sub(output_view);
    for (offset, (text, style)) in output[from..end].iter().enumerate() {
        line(top + (output_y + offset) as u16, text, *style);
    }
    let news_y = inner.bottom().saturating_sub(2);
    if let Some(error) = &overlay.error {
        line(news_y, error, base.fg(p.red));
    } else if overlay.sending {
        line(news_y, "sending…", base.fg(p.accent));
    } else if overlay.sent_back {
        line(news_y, "sent back to the agent", base.fg(p.overlay0));
    }
    let can_send = overlay.can_send_back();
    let mut cursor = None;
    if can_send && !overlay.allow_off_host {
        let y = inner.bottom().saturating_sub(3);
        const LABEL: &str = "Note  ";
        line(y, LABEL, base.fg(p.overlay0));
        let label = display_width(LABEL);
        cursor = crate::client::shell::text_editor::render(
            b,
            Rect::new(inner.x + label, y, inner.width.saturating_sub(label), 1),
            &overlay.note,
            Style::default().fg(p.text).bg(p.surface0),
        );
    }
    Some(OverlayRender {
        area,
        check_results_buttons: render_buttons(b, inner, overlay, can_send, p),
        check_results_max_scroll: max_scroll,
        cursor,
        ..OverlayRender::default()
    })
}

fn render_buttons(
    b: &mut Buffer,
    inner: Rect,
    overlay: &ClientCheckResultsOverlay,
    can_send: bool,
    p: &Palette,
) -> Vec<(Rect, CheckResultsButton)> {
    use CheckResultsButton as B;
    let mut buttons = Vec::new();
    if overlay.allow_off_host {
        buttons.push((" ↵ allow and send ", B::SendBack));
    } else if can_send {
        buttons.push((" ↵ send back ", B::SendBack));
    }
    let runs = matches!(&overlay.page, CheckResultsPage::Looking)
        || matches!(&overlay.page, CheckResultsPage::Result(result) if result.run.state == VerifyState::Running);
    buttons.push((" esc close ", B::Close));
    if !runs && !overlay.allow_off_host {
        buttons.push((" ctrl+r run again ", B::RunAgain));
    }
    let mut x = inner.x;
    let mut hits = Vec::new();
    for (label, action) in buttons {
        let width = display_width(label);
        // Why left out and not cut: each has a key, and a cut one misleads.
        if x + width > inner.right() {
            continue;
        }
        let rect = Rect::new(x, inner.bottom().saturating_sub(1), width, 1);
        let style = if action == B::SendBack {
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
