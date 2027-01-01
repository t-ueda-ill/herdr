use super::*;
use crate::api::schema::{AgentSessionAvailability, AgentSessionRow, AgentSessionState};
use crate::client::shell::agent_sessions::{
    is_stopped, pr_label, AgentSessionsButton as B, ClientAgentSessionsOverlay, ListedSession,
    SessionFilter, SessionFilterHit,
};

/// The tabs and a rule above the rows; a blank, two rows about the selected
/// session, the news and the buttons below.
const FIXED_ROWS: u16 = 7;
const MARK_WIDTH: u16 = 4;
const AGENT_WIDTH: u16 = 8;
const AGE_WIDTH: u16 = 5;
const PLACE_WIDTH: u16 = 24;
/// Below this the place goes; the line about the selected row names it.
const MIN_TITLE_WIDTH: u16 = 20;

/// How long ago, in one unit.
pub(super) fn age(at_ms: u64, now_ms: u64) -> String {
    let minutes = now_ms.saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => "now".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

/// `ssh:devbox/container:api` as the user names it.
fn place_label(location: &str) -> String {
    location
        .split('/')
        .map(|part| {
            part.strip_prefix("ssh:")
                .or_else(|| part.strip_prefix("container:"))
                .unwrap_or(part)
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn render_agent_sessions_overlay(
    b: &mut Buffer,
    overlay: &ClientAgentSessionsOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let area = popup(b.area, 110, b.area.height.saturating_sub(4).clamp(14, 40))?;
    let inner = panel(b, area, p.accent, p.panel_bg)?;
    let inner = Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    );
    let base = Style::default().bg(p.panel_bg);
    let dim = base.fg(p.overlay0);
    let mut hits = Vec::new();
    let cursor = render_head(b, inner, overlay, p, &mut hits);
    put_text(
        b,
        inner.x,
        inner.y + 1,
        inner.width,
        &"─".repeat(usize::from(inner.width)),
        base.fg(p.surface1),
    );
    let body = Rect::new(
        inner.x,
        inner.y + 2,
        inner.width,
        inner.height.saturating_sub(FIXED_ROWS),
    );
    let listed = overlay.listed();
    let selected = overlay.selected_at(&listed);
    if listed.is_empty() {
        let text = if overlay.reading {
            "reading…"
        } else if overlay.rows.is_empty() {
            "No agent sessions in the last 30 days."
        } else {
            "no matching sessions"
        };
        put_text(b, body.x, body.y, body.width, text, dim);
    }
    let now_ms = crate::tasks::unix_ms();
    let mut y = body.y;
    for (at, session) in listed
        .iter()
        .enumerate()
        .skip(first_shown(&listed, selected, body.height))
    {
        let height = row_height(session);
        if y + height > body.bottom() {
            break;
        }
        let rect = Rect::new(body.x, y, body.width, height);
        render_row(b, rect, session, at == selected, now_ms, p);
        // Before the row: the star lies inside it.
        hits.push((Rect::new(rect.x, rect.y, 2, 1), B::Star(at)));
        hits.push((rect, B::Row(at)));
        y += height;
    }
    let about_y = body.bottom() + 1;
    let row = listed.get(selected).map(|it| it.row);
    if let Some(row) = row {
        put_text(b, inner.x, about_y, inner.width, &about(row), dim);
        if let Some(prompt) = &row.last_prompt {
            put_text(b, inner.x, about_y + 1, inner.width, prompt, dim);
        }
    }
    let (news, color) = if overlay.opening {
        ("opening…".to_owned(), p.accent)
    } else if let Some(error) = &overlay.error {
        (error.clone(), p.red)
    } else {
        let failures: Vec<_> = overlay
            .failures
            .iter()
            .map(|it| format!("{}: {}", place_label(&it.location), it.reason))
            .collect();
        (failures.join("  "), p.yellow)
    };
    put_text(b, inner.x, about_y + 2, inner.width, &news, base.fg(color));
    render_buttons(b, inner, row, p, &mut hits);
    Some(OverlayRender {
        area,
        agent_sessions_buttons: hits,
        cursor: cursor.filter(|_| !overlay.opening),
        ..OverlayRender::default()
    })
}

fn about(row: &AgentSessionRow) -> String {
    let parts = [
        (row.availability == AgentSessionAvailability::Disconnected)
            .then(|| "not connected".to_owned()),
        Some(place_label(&row.location)),
        row.cwd.clone(),
        row.branch.clone(),
        row.pr_url.as_deref().map(pr_label),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The filters and the search.
fn render_head(
    b: &mut Buffer,
    inner: Rect,
    overlay: &ClientAgentSessionsOverlay,
    p: &Palette,
    hits: &mut Vec<(Rect, B)>,
) -> Option<crate::protocol::CursorState> {
    let base = Style::default().bg(p.panel_bg);
    let title = "sessions";
    put_text(
        b,
        inner.x,
        inner.y,
        inner.width,
        title,
        base.fg(p.text).add_modifier(Modifier::BOLD),
    );
    let mut x = inner.x + display_width(title) + 2;
    for (filter, label) in [
        (SessionFilter::All, " all ".to_owned()),
        (
            SessionFilter::Stopped,
            format!(" stopped {} ", overlay.count(SessionFilter::Stopped)),
        ),
        (
            SessionFilter::Favorites,
            format!(" ★ {} ", overlay.count(SessionFilter::Favorites)),
        ),
    ] {
        let width = display_width(&label).min(inner.right().saturating_sub(x));
        let style = if filter == overlay.filter {
            Style::default().fg(p.accent_foreground()).bg(p.accent)
        } else {
            base.fg(p.overlay0)
        };
        let rect = Rect::new(x, inner.y, width, 1);
        put_text(b, x, inner.y, width, &label, style);
        hits.push((rect, B::Filter(SessionFilterHit(filter))));
        x += width + 1;
    }
    let search = Rect::new(x + 1, inner.y, inner.right().saturating_sub(x + 1), 1);
    if search.width < 4 {
        return None;
    }
    hits.push((search, B::Search));
    let searching = overlay.search_focused || !overlay.query.is_empty();
    let color = if searching { p.text } else { p.overlay0 };
    put_text(
        b,
        search.x,
        search.y,
        search.width,
        &if searching {
            format!("/ {}", overlay.query)
        } else {
            "/ search".to_owned()
        },
        base.fg(color),
    );
    if !overlay.search_focused {
        return None;
    }
    text_editor::render(
        b,
        Rect::new(search.x + 2, search.y, search.width - 2, 1),
        &overlay.query,
        base.fg(p.text),
    )
}

fn row_height(session: &ListedSession<'_>) -> u16 {
    1 + u16::from(session.note.is_some())
}

/// The first row that still leaves the selected one on the screen.
fn first_shown(listed: &[ListedSession<'_>], selected: usize, height: u16) -> usize {
    let mut used = 0;
    let mut first = selected;
    for (at, session) in listed.iter().enumerate().take(selected + 1).rev() {
        used += row_height(session);
        if used > height {
            break;
        }
        first = at;
    }
    first
}

fn render_row(
    b: &mut Buffer,
    rect: Rect,
    session: &ListedSession<'_>,
    selected: bool,
    now_ms: u64,
    p: &Palette,
) {
    let row = session.row;
    let base = if selected {
        Style::default().fg(p.accent_foreground()).bg(p.accent)
    } else {
        Style::default().bg(p.panel_bg)
    };
    b.set_style(rect, base);
    // Why the selection wins: these colors are hard to read on it.
    let colored = |color| if selected { base } else { base.fg(color) };
    let usable = row.availability == AgentSessionAvailability::Available;
    let text = colored(if usable { p.text } else { p.overlay0 });
    if row.favorite {
        put_text(b, rect.x, rect.y, 1, "★", colored(p.yellow));
    }
    let (mark, color) = if is_stopped(row) {
        ("!", p.red)
    } else if row.state == AgentSessionState::Working {
        ("●", p.accent)
    } else {
        ("", p.text)
    };
    let mark_style = colored(color).add_modifier(Modifier::BOLD);
    put_text(b, rect.x + 2, rect.y, 1, mark, mark_style);
    let agent_x = rect.x + MARK_WIDTH;
    put_text(
        b,
        agent_x,
        rect.y,
        AGENT_WIDTH - 1,
        &row.agent,
        colored(p.overlay0),
    );
    let title_x = agent_x + AGENT_WIDTH;
    let rest = rect.right().saturating_sub(title_x);
    let place_width = if rest >= MIN_TITLE_WIDTH + AGE_WIDTH + PLACE_WIDTH {
        PLACE_WIDTH
    } else {
        0
    };
    let title_width = rest.saturating_sub(AGE_WIDTH + place_width + 1);
    put_text(b, title_x, rect.y, title_width, &row.title, text);
    let age_x = title_x + title_width + 1;
    put_text(
        b,
        age_x,
        rect.y,
        AGE_WIDTH - 1,
        &age(row.last_active_at, now_ms),
        colored(p.overlay0),
    );
    if place_width > 0 {
        put_text(
            b,
            age_x + AGE_WIDTH,
            rect.y,
            place_width,
            &place_label(&row.location),
            colored(p.overlay0),
        );
    }
    if let Some(note) = &session.note {
        put_text(b, title_x, rect.y + 1, rest, note, colored(p.overlay0));
    }
}

fn render_buttons(
    b: &mut Buffer,
    inner: Rect,
    row: Option<&AgentSessionRow>,
    p: &Palette,
    hits: &mut Vec<(Rect, B)>,
) {
    let mut buttons = Vec::new();
    if let Some(row) = row {
        buttons.push((" ↵ open ", B::Open));
        buttons.push((
            if row.favorite {
                " f unstar "
            } else {
                " f ★ "
            },
            B::Favorite,
        ));
        if row.state.is_stopped() {
            buttons.push((
                if row.dismissed {
                    " x show stop "
                } else {
                    " x hide stop "
                },
                B::Dismiss,
            ));
        }
        if row.web_url.is_some() {
            buttons.push((" o claude.ai ", B::Web));
        }
    }
    buttons.push((" esc close ", B::Close));
    let mut x = inner.x;
    for (label, action) in buttons {
        let width = display_width(label);
        // Why left out and not cut: each has a key, and a cut one misleads.
        if x + width > inner.right() {
            continue;
        }
        let rect = Rect::new(x, inner.bottom().saturating_sub(1), width, 1);
        let style = if action == B::Open {
            Style::default().fg(p.accent_foreground()).bg(p.accent)
        } else {
            Style::default().fg(p.text).bg(p.surface0)
        };
        button(b, rect, label, style.add_modifier(Modifier::BOLD));
        hits.push((rect, action));
        x += width + 1;
    }
}
