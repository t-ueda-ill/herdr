//! The rate-limit usage rows: one heading per agent kind, then one row per
//! account, `  me     42% 14:30 18% Fri` (5h, then 1w, each with its reset),
//! drawn in the [`UsageStyle`] the config or a click on a heading picked.
//!
//! The server sends epoch seconds only; the time and the "–" for a passed
//! reset are worked out here, so a reset never needs a new snapshot.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::render::{display_width, put_text};
use super::state::{ClientShellConfig, ShellHitMap};
use crate::protocol::{
    ClientShellAgentUsage, ClientShellUsageWindow, UsageStyle, USAGE_DANGER_PERCENT,
    USAGE_WARN_PERCENT,
};

const ACCOUNT_INDENT: usize = 2;
const MAX_LABEL_CELLS: usize = 6;
/// Why so few: with both windows at 100% a countdown or pace row needs all
/// but one of a default sidebar's 25 cells, and the numbers must not clip.
/// A wide first character takes two.
const MIN_LABEL_CELLS: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Heading,
    Label,
    Value,
    Warn,
    Danger,
    Dim,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) text: String,
    pub(super) tone: Tone,
}

fn span(text: impl Into<String>, tone: Tone) -> Span {
    Span {
        text: text.into(),
        tone,
    }
}

/// Rows to draw at `width` cells, at `now` (epoch seconds). `local_at` turns
/// epoch seconds into local time; tests pass a fixed zone.
pub(super) fn usage_lines(
    usage: &[ClientShellAgentUsage],
    style: UsageStyle,
    width: usize,
    now: i64,
    local_at: impl Fn(i64) -> Option<time::PrimitiveDateTime>,
) -> Vec<Vec<Span>> {
    let mut lines = Vec::new();
    let mut previous_agent: Option<&str> = None;
    for account in usage {
        if previous_agent != Some(account.agent.as_str()) {
            lines.push(vec![span(format!(" {}", account.agent), Tone::Heading)]);
            previous_agent = Some(account.agent.as_str());
        }
        let mut windows = account.windows.clone();
        windows.sort_by_key(|window| window.minutes);
        let spans = |with_reset: bool| {
            let mut values: Vec<Span> = windows
                .iter()
                .flat_map(|window| window_spans(window, style, with_reset, now, &local_at))
                .collect();
            // Why trim: the last reset is padded only to line up rows, and
            // the label needs the cell more.
            if let Some(last) = values.last_mut() {
                last.text.truncate(last.text.trim_end().len());
            }
            let cells: usize = values
                .iter()
                .map(|value| display_width(&value.text) as usize)
                .sum();
            (values, cells)
        };
        let min_label_cells = account
            .account_label
            .chars()
            .next()
            .and_then(unicode_width::UnicodeWidthChar::width)
            .unwrap_or(0)
            .max(MIN_LABEL_CELLS);
        let (mut values, mut values_cells) = spans(true);
        // Why the resets go first: a cut percent reads as a smaller one, and
        // a row without even the first character cannot tell accounts apart.
        if ACCOUNT_INDENT + min_label_cells + values_cells > width {
            (values, values_cells) = spans(false);
        }
        // Why the label gives way: the numbers are the point of the row.
        let label_cells = width
            .saturating_sub(ACCOUNT_INDENT + values_cells)
            .clamp(min_label_cells, MAX_LABEL_CELLS);
        let label = take_cells(&account.account_label, label_cells);
        let pad = label_cells.saturating_sub(display_width(&label) as usize);
        let mut line = vec![span(
            format!("{}{label}{}", " ".repeat(ACCOUNT_INDENT), " ".repeat(pad)),
            Tone::Label,
        )];
        line.extend(values);
        lines.push(line);
    }
    lines
}

/// The longest start of `text` that fits in `cells` terminal cells.
fn take_cells(text: &str, cells: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += unicode_width::UnicodeWidthChar::width(*c).unwrap_or(0);
            used <= cells
        })
        .collect()
}

fn window_spans(
    window: &ClientShellUsageWindow,
    style: UsageStyle,
    with_reset: bool,
    now: i64,
    local_at: &impl Fn(i64) -> Option<time::PrimitiveDateTime>,
) -> Vec<Span> {
    let value_cells = ClientShellUsageWindow::value_cells(style);
    let reset_cells = if with_reset {
        window.reset_cells_in(style)
    } else {
        0
    };
    if window.passed(now) {
        return vec![span(
            format!(
                "{:>width$}{}",
                "–",
                " ".repeat(reset_cells + 1),
                width = value_cells
            ),
            Tone::Dim,
        )];
    }
    let tone = match window.used_percent {
        percent if percent >= USAGE_DANGER_PERCENT => Tone::Danger,
        percent if percent >= USAGE_WARN_PERCENT => Tone::Warn,
        _ => Tone::Value,
    };
    let reset = window
        .reset_text_at(style, now, local_at)
        .unwrap_or_default();
    let reset = format!(
        "{reset}{}",
        " ".repeat(reset_cells.saturating_sub(display_width(&reset) as usize))
    );
    let value = window.value_text(style, now);
    // Why a space only for a full value: shorter ones already start with one.
    let lead = if display_width(&value) as usize >= value_cells {
        " "
    } else {
        ""
    };
    let pad = value_cells.saturating_sub(display_width(&value) as usize);
    let value = span(format!("{lead}{}{value}", " ".repeat(pad)), tone);
    if !with_reset {
        return vec![value];
    }
    vec![value, span(format!(" {reset}"), Tone::Dim)]
}

/// Draws the rows from the top of `area` and records each row for a click
/// that steps the style. Returns how many rows it used.
pub(super) fn render(
    buffer: &mut Buffer,
    area: Rect,
    usage: &[ClientShellAgentUsage],
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> u16 {
    let palette = &config.palette;
    let lines = usage_lines(
        usage,
        config.agent_usage_style,
        area.width as usize,
        crate::protocol::usage_now(),
        crate::platform::local_datetime_at,
    );
    let mut used = 0;
    for line in lines.iter().take(area.height as usize) {
        let y = area.y + used;
        if config.mouse_capture {
            hits.usage_rows.push(Rect::new(area.x, y, area.width, 1));
        }
        let mut x = area.x;
        for part in line {
            let style = match part.tone {
                Tone::Heading => Style::default()
                    .fg(palette.overlay0)
                    .add_modifier(Modifier::BOLD),
                Tone::Label => Style::default().fg(palette.overlay1),
                Tone::Value => Style::default().fg(palette.text),
                Tone::Warn => Style::default().fg(palette.yellow),
                Tone::Danger => Style::default()
                    .fg(palette.red)
                    .add_modifier(Modifier::BOLD),
                Tone::Dim => Style::default().fg(palette.overlay0),
            };
            let remaining = area.right().saturating_sub(x);
            put_text(buffer, x, y, remaining, &part.text, style);
            x = x.saturating_add(display_width(&part.text));
        }
        used += 1;
    }
    used
}

/// Draws the rows under the agents heading of `area`, a panel whose first
/// two rows are the heading. Returns the area left for the agent list.
pub(super) fn render_under_heading(
    buffer: &mut Buffer,
    area: Rect,
    usage: &[ClientShellAgentUsage],
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> Rect {
    let rows = line_count(usage).min(area.height.saturating_sub(3) / 2);
    render(
        buffer,
        Rect::new(area.x, area.y.saturating_add(2), area.width, rows),
        usage,
        config,
        hits,
    );
    Rect::new(
        area.x,
        area.y.saturating_add(rows),
        area.width,
        area.height.saturating_sub(rows),
    )
}

/// Draws the rows at the bottom of a nested sidebar `body`, which has no
/// agents heading. Returns the body left for the spaces.
pub(super) fn render_above_footer(
    buffer: &mut Buffer,
    body: Rect,
    usage: &[ClientShellAgentUsage],
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) -> Rect {
    let rows = line_count(usage).min(body.height / 2);
    let left = Rect::new(body.x, body.y, body.width, body.height.saturating_sub(rows));
    render(
        buffer,
        Rect::new(body.x, left.bottom(), body.width, rows),
        usage,
        config,
        hits,
    );
    left
}

/// Rows `render` will use for `usage` in an area this tall.
pub(super) fn line_count(usage: &[ClientShellAgentUsage]) -> u16 {
    let mut kinds = 0;
    let mut previous: Option<&str> = None;
    for account in usage {
        if previous != Some(account.agent.as_str()) {
            kinds += 1;
            previous = Some(account.agent.as_str());
        }
    }
    (kinds + usage.len()).min(u16::MAX as usize) as u16
}

#[cfg(test)]
mod tests;
