use std::time::{Duration, Instant};

use super::*;
use crate::api::schema::{
    AgentSessionAvailability, AgentSessionFailure, AgentSessionRow, AgentSessionState, Method,
    ResponseResult,
};
use crate::client::shell::agent_sessions::{
    AgentSessionsButton as B, SessionFilter, SessionFilterHit,
};

fn shell() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&panel_config()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let methods = [
        "agent.sessions.list",
        "agent.sessions.mark",
        "agent.sessions.open",
    ];
    state.set_endpoint_methods(Some(methods.iter().map(|it| (*it).to_owned()).collect()));
    state
}

fn row(id: &str, title: &str, minutes_ago: u64) -> AgentSessionRow {
    AgentSessionRow {
        agent: "claude".into(),
        session_id: id.into(),
        location: "ssh:devbox".into(),
        title: title.into(),
        last_active_at: crate::tasks::unix_ms() - minutes_ago * 60_000 - 1_000,
        state: AgentSessionState::Ended,
        dismissed: false,
        favorite: false,
        availability: AgentSessionAvailability::Available,
        pane_id: None,
        cwd: Some("/srv/importer".into()),
        branch: Some("feature/rows".into()),
        pr_url: Some("https://github.com/o/r/pull/41".into()),
        last_prompt: Some("add a test for blank lines".into()),
        web_url: None,
    }
}

fn three() -> Vec<AgentSessionRow> {
    vec![
        row("a", "CSV import", 2),
        AgentSessionRow {
            state: AgentSessionState::Interrupted,
            ..row("b", "Login expiry", 180)
        },
        AgentSessionRow {
            favorite: true,
            location: "local".into(),
            branch: Some("feature/csv-bom".into()),
            ..row("c", "Export encoding", 8640)
        },
    ]
}

fn screen(state: &mut ClientShellState) -> String {
    frame_rows(&state.compose(120, 32).expect("frame")).join("\n")
}

fn methods(actions: &[ClientShellAction]) -> Vec<(String, Method)> {
    actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. }
            | ClientShellAction::EndpointQuery { request, .. } => {
                Some((request.id.clone(), request.method.clone()))
            }
            _ => None,
        })
        .collect()
}

fn list(state: &mut ClientShellState, rows: Vec<AgentSessionRow>, reading: bool) {
    let request_id = state.endpoint_queries.keys().next().expect("asked").clone();
    let active = state.active_endpoint_id.clone();
    state.handle_endpoint_query_result(
        &active,
        "boot-1",
        &request_id,
        Ok(ResponseResult::AgentSessions {
            sessions: rows,
            failures: vec![AgentSessionFailure {
                location: "ssh:slow".into(),
                reason: "did not respond".into(),
            }],
            reading,
        }),
    );
}

/// The screen with these rows.
fn open(rows: Vec<AgentSessionRow>) -> ClientShellState {
    let mut state = shell();
    let mut outcome = ClientShellInput::default();
    state.open_agent_sessions(&mut outcome);
    list(&mut state, rows, false);
    state
}

fn press(state: &mut ClientShellState, code: KeyCode) -> Vec<(String, Method)> {
    let key = crate::input::TerminalKey::new(code, KeyModifiers::NONE);
    let input = state.handle_raw_events(vec![RawInputEvent::Key(key)]);
    methods(&input.actions)
}

fn keys(state: &mut ClientShellState, text: &str) -> Vec<(String, Method)> {
    text.chars()
        .flat_map(|ch| press(state, KeyCode::Char(ch)))
        .collect()
}

/// Presses `right` cells from the start of a button.
fn click(state: &mut ClientShellState, button: B, right: u16) -> Vec<(String, Method)> {
    screen(state);
    let (rect, _) = *state
        .hits
        .agent_sessions_buttons
        .iter()
        .find(|(_, it)| *it == button)
        .expect("drawn");
    let mut outcome = ClientShellInput::default();
    state.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + right,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        },
        &mut outcome,
    );
    methods(&outcome.actions)
}

fn is_open(state: &ClientShellState) -> bool {
    matches!(state.overlay, Some(ClientShellOverlay::AgentSessions(_)))
}

#[test]
fn the_screen_shows_each_session_with_its_age_and_place() {
    let mut state = open(three());
    let drawn = screen(&mut state);
    let line = |title: &str| {
        drawn
            .lines()
            .find(|line| line.contains(title))
            .unwrap_or_else(|| panic!("{title}: {drawn}"))
            .to_owned()
    };
    let first = line("CSV import");
    assert!(first.contains("2m") && first.contains("devbox"), "{first}");
    assert!(line("Login expiry").contains("! "));
    assert!(line("Export encoding").contains("★"));
    assert!(drawn.contains("/srv/importer · feature/rows · PR #41"));
    assert!(drawn.contains("add a test for blank lines"));
    assert!(drawn.contains("slow: did not respond"));
}

#[test]
fn the_list_fills_while_slow_places_still_answer() {
    let mut state = shell();
    let mut outcome = ClientShellInput::default();
    state.open_agent_sessions(&mut outcome);
    assert!(screen(&mut state).contains("reading…"));
    list(&mut state, three(), true);
    assert!(screen(&mut state).contains("CSV import"));

    let asks = |state: &mut ClientShellState, seconds| {
        let mut outcome = ClientShellInput::default();
        state.sync_agent_sessions(Instant::now() + Duration::from_secs(seconds), &mut outcome);
        !outcome.actions.is_empty()
    };
    assert!(asks(&mut state, 1), "again soon while it reads");
    list(&mut state, three(), false);
    assert!(!asks(&mut state, 5));
    assert!(asks(&mut state, 61));
}

#[test]
fn nothing_is_asked_while_the_screen_is_closed() {
    let mut state = open(three());
    press(&mut state, KeyCode::Esc);
    let mut outcome = ClientShellInput::default();
    state.sync_agent_sessions(Instant::now() + Duration::from_secs(600), &mut outcome);
    assert!(outcome.actions.is_empty());
}

#[test]
fn tab_shows_the_stopped_sessions_with_their_reason_and_then_the_favorites() {
    let mut state = open(three());
    press(&mut state, KeyCode::Tab);
    let drawn = screen(&mut state);
    assert!(drawn.contains("interrupted"), "{drawn}");
    assert!(!drawn.contains("CSV import"));

    press(&mut state, KeyCode::Tab);
    let drawn = screen(&mut state);
    assert!(drawn.contains("Export encoding"));
    assert!(!drawn.contains("Login expiry"));
}

#[test]
fn a_search_finds_other_fields_and_shows_the_one_it_found() {
    let mut state = open(three());
    keys(&mut state, "/csv");
    let drawn = screen(&mut state);
    assert!(drawn.contains("CSV import"));
    assert!(drawn.contains("Export encoding"));
    assert!(!drawn.contains("Login expiry"));
    assert!(drawn.contains("feature/csv-bom"));

    keys(&mut state, " devbox");
    let drawn = screen(&mut state);
    assert!(!drawn.contains("Export encoding"), "every word counts");
}

#[test]
fn letters_go_to_the_search_while_it_has_the_focus() {
    let mut state = open(three());
    let sent = keys(&mut state, "/fxo");
    assert!(sent.is_empty());
    press(&mut state, KeyCode::Esc);
    assert!(is_open(&state), "the first esc leaves the search");
    press(&mut state, KeyCode::Esc);
    assert!(!is_open(&state));
}

#[test]
fn f_stars_the_selected_session_at_once() {
    let mut state = open(three());
    let sent = press(&mut state, KeyCode::Char('f'));
    let [(_, Method::AgentSessionsMark(mark))] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert_eq!((mark.session_id.as_str(), mark.favorite), ("a", Some(true)));
    assert_eq!(mark.dismissed, None);
    assert!(screen(&mut state).contains("★ 2"));
}

#[test]
fn x_hides_a_stop_and_the_next_session_is_selected() {
    let mut rows = three();
    rows[0].state = AgentSessionState::Lost;
    let mut state = open(rows);
    press(&mut state, KeyCode::Tab);
    let sent = press(&mut state, KeyCode::Char('x'));
    assert!(matches!(
        &sent[..],
        [(_, Method::AgentSessionsMark(mark))]
            if mark.session_id == "a" && mark.dismissed == Some(true)
    ));
    let drawn = screen(&mut state);
    assert!(drawn.contains("stopped 1") && !drawn.contains("CSV import"));
    let sent = press(&mut state, KeyCode::Enter);
    assert!(matches!(&sent[..], [(_, Method::AgentSessionsOpen(it))] if it.session_id == "b"));
}

#[test]
fn x_does_nothing_for_a_session_that_did_not_stop() {
    let mut state = open(three());
    assert!(press(&mut state, KeyCode::Char('x')).is_empty());
}

#[test]
fn enter_opens_the_session_and_closes_the_screen() {
    let mut state = open(three());
    press(&mut state, KeyCode::Down);
    let sent = press(&mut state, KeyCode::Enter);
    let [(id, Method::AgentSessionsOpen(params))] = &sent[..] else {
        panic!("{sent:?}");
    };
    assert_eq!(params.session_id, "b");
    assert_eq!(params.location, "ssh:devbox");
    assert!(params.focus);
    assert!(screen(&mut state).contains("opening…"));
    assert!(press(&mut state, KeyCode::Enter).is_empty(), "once");

    let opened = ResponseResult::AgentSessionOpened {
        tab_id: "tab_2".into(),
        pane_id: "pane_2".into(),
        started: true,
    };
    state.handle_endpoint_result("boot-1", id, Ok(opened));
    assert!(!is_open(&state));
}

#[test]
fn a_session_that_cannot_open_tells_why_on_the_screen() {
    let mut state = open(three());
    let sent = press(&mut state, KeyCode::Enter);
    let error = ClientShellEndpointError {
        code: Some("agent_session_in_use".into()),
        message: "another terminal has this session open".into(),
    };
    state.handle_endpoint_result("boot-1", &sent[0].0, Err(error));
    let drawn = screen(&mut state);
    assert!(is_open(&state));
    assert!(drawn.contains("another terminal has this session open"));
}

#[test]
fn o_opens_the_page_of_a_session_that_has_one() {
    let mut rows = three();
    rows[0].web_url = Some("https://claude.ai/code/cse_1".into());
    let mut state = open(rows);
    assert!(screen(&mut state).contains("o claude.ai"));
    let key = crate::input::TerminalKey::new(KeyCode::Char('o'), KeyModifiers::NONE);
    let input = state.handle_raw_events(vec![RawInputEvent::Key(key)]);
    assert!(input.actions.iter().any(|action| matches!(
        action,
        ClientShellAction::OpenSafeWebUrl(url) if url == "https://claude.ai/code/cse_1"
    )));
    press(&mut state, KeyCode::Down);
    assert!(!screen(&mut state).contains("o claude.ai"));
}

#[test]
fn the_selection_stays_on_its_session_when_the_order_changes() {
    let mut state = open(three());
    press(&mut state, KeyCode::Down);
    let mut outcome = ClientShellInput::default();
    state.sync_agent_sessions(Instant::now() + Duration::from_secs(61), &mut outcome);
    let mut rows = three();
    rows.swap(0, 1);
    list(&mut state, rows, false);
    let sent = press(&mut state, KeyCode::Enter);
    assert!(matches!(&sent[..], [(_, Method::AgentSessionsOpen(it))] if it.session_id == "b"));
}

#[test]
fn the_next_session_is_selected_when_the_selected_one_leaves_the_list() {
    let stopped = |id: &str| AgentSessionRow {
        state: AgentSessionState::Interrupted,
        ..row(id, id, 1)
    };
    let mut state = open(vec![stopped("a"), stopped("b"), stopped("c")]);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Down);
    let mut outcome = ClientShellInput::default();
    state.sync_agent_sessions(Instant::now() + Duration::from_secs(61), &mut outcome);
    list(
        &mut state,
        vec![stopped("a"), row("b", "b", 0), stopped("c")],
        false,
    );
    let sent = press(&mut state, KeyCode::Enter);
    assert!(matches!(&sent[0].1, Method::AgentSessionsOpen(params) if params.session_id == "c"));
}

#[test]
fn a_star_that_cannot_be_sent_is_not_shown() {
    let mut state = open(three());
    state.set_endpoint_methods(Some(["agent.sessions.list".to_owned()].into()));
    keys(&mut state, "f");
    assert!(screen(&mut state).contains("★ 1"), "only the one before");
}

#[test]
fn a_mark_that_answers_does_not_open_a_session_twice() {
    let mut state = open(three());
    let marked = keys(&mut state, "f");
    assert_eq!(press(&mut state, KeyCode::Enter).len(), 1);
    state.handle_endpoint_result("boot-1", &marked[0].0, Ok(ResponseResult::Ok {}));
    assert!(press(&mut state, KeyCode::Enter).is_empty());
}

#[test]
fn a_click_stars_a_row_changes_the_filter_or_opens_a_row() {
    let mut state = open(three());
    let sent = click(&mut state, B::Row(1), 0);
    assert!(matches!(&sent[..], [(_, Method::AgentSessionsMark(it))] if it.session_id == "b"));
    click(
        &mut state,
        B::Filter(SessionFilterHit(SessionFilter::Favorites)),
        1,
    );
    let sent = click(&mut state, B::Row(1), 14);
    assert!(matches!(&sent[..], [(_, Method::AgentSessionsOpen(it))] if it.session_id == "c"));
}

#[test]
fn a_long_list_keeps_the_selected_row_on_the_screen() {
    let rows = (0..80)
        .map(|n| row(&format!("s{n}"), &format!("session number {n}."), n))
        .collect();
    let mut state = open(rows);
    press(&mut state, KeyCode::End);
    assert!(screen(&mut state).contains("session number 79."));
    press(&mut state, KeyCode::Home);
    assert!(screen(&mut state).contains("session number 0."));
}

#[test]
fn a_narrow_screen_still_shows_titles() {
    let mut state = open(three());
    let drawn = frame_rows(&state.compose(60, 24).expect("frame")).join("\n");
    assert!(drawn.contains("CSV import"), "{drawn}");
    let Some(ClientShellOverlay::AgentSessions(overlay)) = &state.overlay else {
        panic!("closed")
    };
    assert_eq!(overlay.filter, SessionFilter::All);
}

#[test]
fn a_server_that_cannot_list_says_so() {
    let mut state = shell();
    state.set_endpoint_methods(Some(Default::default()));
    let mut outcome = ClientShellInput::default();
    state.open_agent_sessions(&mut outcome);
    assert!(!is_open(&state));
    assert!(methods(&outcome.actions).is_empty());
}
