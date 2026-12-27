use std::time::{Duration, Instant};

use super::*;
use crate::api::schema::{
    ChangesSince, Location, Method, PaneStanding, ResponseResult, VerifyCheck, VerifyInfo,
    VerifyStanding, VerifyState, VerifyStatus,
};
use crate::client::shell::check_results::RESULTS_LABEL;

const METHODS: [&str; 7] = [
    "agent.assumptions.ask",
    "verify.run",
    "verify.allow",
    "verify.status",
    "verify.get",
    "verify.standings",
    "verify.send_back",
];

fn shell() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&panel_config()));
    let mut projected = snapshot();
    projected.agents = vec![ClientShellAgent {
        pane_id: "pane_1".into(),
        workspace_id: "ws_1".into(),
        tab_id: "tab_1".into(),
        name: None,
        display_agent: None,
        agent: Some("claude".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: AgentStatus::Done,
        state_change_seq: 1,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: true,
    }];
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state.set_endpoint_methods(Some(METHODS.iter().map(|it| (*it).to_owned()).collect()));
    state
}

fn standing(state: VerifyState) -> PaneStanding {
    PaneStanding {
        pane_id: "pane_1".into(),
        verify_id: "v_3".into(),
        state,
        standing: VerifyStanding::Current,
        guards_changed: false,
        guards_unknown: false,
        failed: None,
        sent_back: None,
    }
}

pub(super) fn failed() -> PaneStanding {
    PaneStanding {
        failed: Some("test exited with 1".into()),
        ..standing(VerifyState::Failed)
    }
}

pub(super) fn stand(state: &mut ClientShellState, standing: PaneStanding) {
    let active = state.active_endpoint_id.clone();
    state.receive_standings(
        &active,
        Ok(ResponseResult::VerifyStandings {
            standings: vec![standing],
        }),
    );
}

fn run(state: VerifyState, output: &str) -> VerifyInfo {
    let check = |name: &str, run: &str, exit_code, output: Option<&str>| VerifyCheck {
        name: name.into(),
        run: run.into(),
        changed: false,
        exit_code,
        timed_out: false,
        output: output.map(str::to_owned),
        output_truncated: false,
    };
    let failed = state == VerifyState::Failed;
    VerifyInfo {
        verify_id: "v_3".into(),
        state,
        task_id: None,
        pane_id: Some("pane_1".into()),
        location: Location::new(None, None),
        top: "/work/api".into(),
        definition: "aa11".into(),
        tree: None,
        shared_with: Vec::new(),
        checks: vec![
            check("lint", "just lint", Some(0), Some("clean")),
            check("test", "just test", Some(i32::from(failed)), Some(output)),
        ],
        guards: Vec::new(),
        guards_changed: false,
        auto: false,
        auto_changed: false,
        reason: None,
        created_at_ms: 1,
        finished_at_ms: Some(2),
    }
}

fn status(run: Option<VerifyInfo>, changed_since: &[&str]) -> VerifyStatus {
    VerifyStatus {
        standing: match &run {
            None => VerifyStanding::None,
            Some(_) if changed_since.is_empty() => VerifyStanding::Current,
            Some(_) => VerifyStanding::Outdated,
        },
        verify: run,
        changed_since: changed_since.iter().map(|it| (*it).to_owned()).collect(),
        changed_since_truncated: false,
        guards_changed: Vec::new(),
        guards_truncated: false,
        guards_since: ChangesSince::BranchStart,
    }
}

fn screen(state: &mut ClientShellState) -> String {
    frame_rows(&state.compose(106, 30).expect("frame")).join("\n")
}

fn sent(actions: &[ClientShellAction]) -> Vec<(String, Method)> {
    actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => {
                Some((request.id.clone(), request.method.clone()))
            }
            _ => None,
        })
        .collect()
}

fn answer(
    state: &mut ClientShellState,
    id: &str,
    result: Result<ResponseResult, ClientShellEndpointError>,
) -> Vec<(String, Method)> {
    sent(&state.handle_endpoint_result("boot-1", id, result).1)
}

fn press_mark(state: &mut ClientShellState) -> Vec<(String, Method)> {
    screen(state);
    let (rect, _) = state.check_marks.hits.last().expect("a mark").clone();
    click(state, rect.right() - 2, rect.y)
}

fn click(state: &mut ClientShellState, column: u16, row: u16) -> Vec<(String, Method)> {
    let mut outcome = ClientShellInput::default();
    state.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        },
        &mut outcome,
    );
    sent(&outcome.actions)
}

fn key(
    state: &mut ClientShellState,
    code: KeyCode,
    modifiers: KeyModifiers,
) -> Vec<(String, Method)> {
    let key = crate::input::TerminalKey::new(code, modifiers);
    sent(
        &state
            .handle_raw_events(vec![RawInputEvent::Key(key)])
            .actions,
    )
}

fn press(state: &mut ClientShellState, code: KeyCode) -> Vec<(String, Method)> {
    key(state, code, KeyModifiers::NONE)
}

/// Presses the mark and answers both reads; the user has looked at it.
fn open(state: &mut ClientShellState, run: VerifyInfo, changed_since: &[&str]) {
    let requests = press_mark(state);
    let [(id, Method::VerifyStatus(params))] = &requests[..] else {
        panic!("{requests:?}");
    };
    assert_eq!(params.pane_id.as_deref(), Some("pane_1"));
    let status = status(Some(run.clone()), changed_since);
    let requests = answer(state, id, Ok(ResponseResult::VerifyStatus { status }));
    let [(id, Method::VerifyGet(target))] = &requests[..] else {
        panic!("{requests:?}");
    };
    assert_eq!(target.verify_id, "v_3");
    answer(state, id, Ok(ResponseResult::Verify { verify: run }));
    look(state);
}

fn look(state: &mut ClientShellState) {
    if let Some(ClientShellOverlay::CheckResults(overlay)) = state.overlay.as_mut() {
        overlay.shown_long_ago();
    }
}

fn is_open(state: &ClientShellState) -> bool {
    matches!(state.overlay, Some(ClientShellOverlay::CheckResults(_)))
}

#[test]
fn a_row_shows_how_its_agent_stands_and_nothing_before_the_first_run() {
    let mut state = shell();
    screen(&mut state);
    assert!(state.check_marks.hits.is_empty());

    let outdated = |state| PaneStanding {
        standing: VerifyStanding::Outdated,
        ..standing(state)
    };
    let guarded = PaneStanding {
        guards_changed: true,
        ..standing(VerifyState::Passed)
    };
    let unsure = PaneStanding {
        guards_unknown: true,
        ..standing(VerifyState::Passed)
    };
    for (standing, mark) in [
        (standing(VerifyState::Passed), "[✓] [?]"),
        (unsure, "[~] [?]"),
        (guarded, "[*] [?]"),
        (failed(), "[✗] [?]"),
        (standing(VerifyState::Changed), "[✗] [?]"),
        (outdated(VerifyState::Passed), "[~] [?]"),
        (outdated(VerifyState::Failed), "[~] [?]"),
        (standing(VerifyState::Running), "[…] [?]"),
        (outdated(VerifyState::Running), "[…] [?]"),
        (standing(VerifyState::Waiting), "[!] [?]"),
    ] {
        stand(&mut state, standing);
        let drawn = screen(&mut state);
        assert!(drawn.contains(mark), "{mark}: {drawn}");
    }
}

#[test]
fn the_standings_are_listed_often_only_while_they_are_about_to_change() {
    let mut state = shell();
    let now = Instant::now();
    let lists = |state: &mut ClientShellState, at: Instant| {
        let mut outcome = ClientShellInput::default();
        state.sync_check_marks(at, &mut outcome);
        state.endpoint_queries.clear();
        outcome.actions.iter().any(|action| {
            matches!(action, ClientShellAction::EndpointQuery { request, .. }
                if matches!(request.method, Method::VerifyStandings(_)))
        })
    };
    let after = |seconds| now + Duration::from_secs(seconds);
    assert!(lists(&mut state, now));
    assert!(!lists(&mut state, after(2)), "no result to watch");

    stand(&mut state, standing(VerifyState::Passed));
    assert!(lists(&mut state, after(2)), "the agent just stopped");
    assert!(lists(&mut state, after(30)));
    assert!(!lists(&mut state, after(32)));

    stand(&mut state, standing(VerifyState::Running));
    assert!(lists(&mut state, after(32)));
    stand(&mut state, standing(VerifyState::Passed));
    assert!(!lists(&mut state, after(34)));
    assert!(lists(&mut state, after(42)));
}

#[test]
fn the_screen_shows_each_check_and_the_end_of_the_output_as_plain_text() {
    let mut state = shell();
    stand(&mut state, failed());
    let output: String = (0..100)
        .map(|line| format!("\x1b[31mline {line}\x1b[0m\r\n"))
        .collect();

    open(&mut state, run(VerifyState::Failed, &output), &[]);

    let drawn = screen(&mut state);
    for shown in [
        "claude",
        "✓ lint  just lint",
        "✗ test  just test · exited with 1",
        "line 99",
        "send back",
        "Note",
    ] {
        assert!(drawn.contains(shown), "{shown}: {drawn}");
    }
    assert!(!drawn.contains("line 0 ") && !drawn.contains("[31m"));

    for _ in 0..20 {
        press(&mut state, KeyCode::PageUp);
        screen(&mut state);
    }
    assert!(screen(&mut state).contains("line 0 "));
}

#[test]
fn enter_sends_the_failure_back_with_the_note() {
    let mut state = shell();
    stand(&mut state, failed());
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);
    for letter in "keep rows".chars() {
        press(&mut state, KeyCode::Char(letter));
    }

    let requests = press(&mut state, KeyCode::Enter);

    let [(id, Method::VerifySendBack(params))] = &requests[..] else {
        panic!("{requests:?}");
    };
    assert_eq!(params.verify_id, "v_3");
    assert_eq!(params.pane_id, "pane_1");
    assert_eq!(params.note.as_deref(), Some("keep rows"));
    assert!(!params.allow_off_host);
    assert!(press(&mut state, KeyCode::Enter).is_empty(), "only once");
    answer(&mut state, id, Ok(ResponseResult::Ok {}));
    assert!(!is_open(&state));
}

#[test]
fn an_agent_herdr_cannot_check_gets_it_only_after_the_user_allows_it() {
    let mut state = shell();
    stand(&mut state, failed());
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);
    press(&mut state, KeyCode::Char('x'));
    let (id, _) = press(&mut state, KeyCode::Enter).remove(0);
    answer(
        &mut state,
        &id,
        Err(ClientShellEndpointError {
            code: Some("agent_off_host_undeclared".into()),
            message: "not declared".into(),
        }),
    );
    assert!(screen(&mut state).contains("allow and send"));

    let requests = press(&mut state, KeyCode::Enter);

    let [(_, Method::VerifySendBack(params))] = &requests[..] else {
        panic!("{requests:?}");
    };
    assert!(params.allow_off_host);
    assert_eq!(params.note.as_deref(), Some("x"));
}

#[test]
fn only_a_failure_that_holds_and_was_not_sent_can_go_back() {
    let sent_back = PaneStanding {
        sent_back: Some("t_4".into()),
        ..failed()
    };
    let cases: [(PaneStanding, VerifyState, &[&str], &str); 3] = [
        (
            standing(VerifyState::Passed),
            VerifyState::Passed,
            &[],
            "✓ test",
        ),
        (
            failed(),
            VerifyState::Failed,
            &["src/a.rs"],
            "changed since: src/a.rs",
        ),
        (
            sent_back,
            VerifyState::Failed,
            &[],
            "sent back to the agent",
        ),
    ];
    for (standing, ended, changed, shown) in cases {
        let mut state = shell();
        stand(&mut state, standing);
        open(&mut state, run(ended, "boom"), changed);

        let drawn = screen(&mut state);

        assert!(drawn.contains(shown), "{shown}: {drawn}");
        assert!(!drawn.contains("↵ send back"), "{drawn}");
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(is_open(&state));
        assert!(matches!(
            &key(&mut state, KeyCode::Char('r'), KeyModifiers::CONTROL)[..],
            [(_, Method::VerifyRun(_))]
        ));
        assert!(!is_open(&state));
    }
}

#[test]
fn an_enter_typed_for_the_pane_does_not_send() {
    let mut state = shell();
    stand(&mut state, failed());
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);
    if let Some(ClientShellOverlay::CheckResults(overlay)) = state.overlay.as_mut() {
        overlay.shown_now();
    }

    assert!(press(&mut state, KeyCode::Enter).is_empty());
}

/// Presses a mark that says the checks wait, and answers with the run.
fn press_waiting(state: &mut ClientShellState, now: VerifyState) -> Vec<(String, Method)> {
    stand(state, standing(VerifyState::Waiting));
    let requests = press_mark(state);
    let [(id, Method::VerifyGet(_))] = &requests[..] else {
        panic!("{requests:?}");
    };
    answer(
        state,
        id,
        Ok(ResponseResult::Verify {
            verify: run(now, ""),
        }),
    )
}

#[test]
fn a_mark_that_waits_opens_the_commands_to_allow() {
    let mut state = shell();

    press_waiting(&mut state, VerifyState::Waiting);

    assert!(screen(&mut state).contains("Run these checks?"));
}

#[test]
fn a_mark_that_no_longer_waits_starts_nothing() {
    let mut state = shell();

    let requests = press_waiting(&mut state, VerifyState::Failed);

    assert!(matches!(&requests[..], [(_, Method::VerifyStatus(_))]));
}

#[test]
fn the_standings_are_listed_again_as_soon_as_a_run_was_asked_for() {
    let mut state = shell();
    let now = Instant::now();
    let lists = |state: &mut ClientShellState| {
        let mut outcome = ClientShellInput::default();
        state.sync_check_marks(now, &mut outcome);
        state.endpoint_queries.clear();
        !outcome.actions.is_empty()
    };
    assert!(lists(&mut state) && !lists(&mut state));

    let mut outcome = ClientShellInput::default();
    state.run_checks("pane_1".into(), &mut outcome);
    let (id, _) = sent(&outcome.actions).remove(0);
    let verify = run(VerifyState::Running, "");
    answer(&mut state, &id, Ok(ResponseResult::Verify { verify }));

    assert!(lists(&mut state));
}

#[test]
fn a_run_on_the_screen_is_followed_until_it_ends() {
    let mut state = shell();
    stand(&mut state, standing(VerifyState::Running));
    let requests = press_mark(&mut state);
    let [(id, Method::VerifyGet(_))] = &requests[..] else {
        panic!("{requests:?}");
    };
    let mut running = run(VerifyState::Running, "");
    running.checks[1].exit_code = None;
    answer(
        &mut state,
        id,
        Ok(ResponseResult::Verify { verify: running }),
    );
    assert!(screen(&mut state).contains("… test"));

    stand(&mut state, failed());
    look(&mut state);
    let requests = sync(&mut state);
    let [(id, Method::VerifyGet(_))] = &requests[..] else {
        panic!("{requests:?}");
    };
    let ended = run(VerifyState::Failed, "boom");
    let requests = answer(&mut state, id, Ok(ResponseResult::Verify { verify: ended }));
    assert!(matches!(&requests[..], [(_, Method::VerifyStatus(_))]));
}

fn sync(state: &mut ClientShellState) -> Vec<(String, Method)> {
    let mut outcome = ClientShellInput::default();
    state.sync_check_marks(Instant::now(), &mut outcome);
    sent(&outcome.actions)
}

#[test]
fn a_run_on_the_screen_that_is_stopped_says_why() {
    let mut state = shell();
    stand(&mut state, standing(VerifyState::Running));
    let (id, _) = press_mark(&mut state).remove(0);
    let running = run(VerifyState::Running, "");
    answer(
        &mut state,
        &id,
        Ok(ResponseResult::Verify { verify: running }),
    );
    look(&mut state);
    assert!(sync(&mut state).is_empty(), "it still runs");

    state.check_marks.by_pane.clear();
    let (id, _) = sync(&mut state).remove(0);
    assert!(sync(&mut state).is_empty(), "asked once");
    let stopped = VerifyInfo {
        reason: Some("cancelled".into()),
        ..run(VerifyState::Stopped, "")
    };
    let requests = answer(
        &mut state,
        &id,
        Ok(ResponseResult::Verify { verify: stopped }),
    );

    assert!(requests.is_empty());
    assert!(screen(&mut state).contains("cancelled"));
}

#[test]
fn a_summary_with_no_room_above_the_output_can_be_scrolled_to() {
    let mut state = shell();
    stand(&mut state, failed());
    let mut long = run(VerifyState::Failed, "boom");
    let last = long.checks.pop().unwrap();
    long.checks = vec![long.checks[0].clone(); 19];
    long.checks.push(last);
    long_summary_scrolls(state, long, "boom");
}

#[test]
fn a_long_summary_can_be_scrolled_to_without_any_output() {
    let mut state = shell();
    stand(&mut state, failed());
    let mut long = run(VerifyState::Failed, "");
    let last = long.checks.pop().unwrap();
    long.checks[0].output = None;
    long.checks = vec![long.checks[0].clone(); 19];
    long.checks.push(last);
    long_summary_scrolls(state, long, "✗ test");
}

/// Opens the run on a small screen, which starts at `end`.
fn long_summary_scrolls(mut state: ClientShellState, long: VerifyInfo, end: &str) {
    open(&mut state, long, &["src/a.rs"]);
    let small = |state: &mut ClientShellState| {
        frame_rows(&state.compose(106, 16).expect("frame")).join("\n")
    };
    let mut seen = small(&mut state);
    assert!(seen.contains(end), "{seen}");
    for _ in 0..100 {
        press(&mut state, KeyCode::Up);
        seen += &small(&mut state);
    }

    for shown in ["✗ test", "✓ lint", "changed since: src/a.rs"] {
        assert!(seen.contains(shown), "{shown}: {seen}");
    }
}

#[test]
fn an_answer_does_not_open_the_screen_again_once_it_was_closed() {
    let mut state = shell();
    stand(&mut state, failed());
    let (id, _) = press_mark(&mut state).remove(0);
    press(&mut state, KeyCode::Esc);
    assert!(!is_open(&state));

    let status = status(Some(run(VerifyState::Failed, "")), &[]);
    let requests = answer(&mut state, &id, Ok(ResponseResult::VerifyStatus { status }));

    assert!(requests.is_empty());
    assert!(!is_open(&state));
}

#[test]
fn a_place_without_a_result_or_checks_says_so() {
    let mut state = shell();
    for (result, shown) in [
        (
            Ok(ResponseResult::VerifyStatus {
                status: status(None, &[]),
            }),
            "No checks ran here.",
        ),
        (
            Err(ClientShellEndpointError {
                code: Some("verify_not_defined".into()),
                message: "no .herdr/verify.toml".into(),
            }),
            "no .herdr/verify.toml",
        ),
    ] {
        let mut outcome = ClientShellInput::default();
        state.show_focused_check_results(&mut outcome);
        let (id, _) = sent(&outcome.actions).remove(0);
        answer(&mut state, &id, result);
        let drawn = screen(&mut state);
        assert!(drawn.contains(shown), "{shown}: {drawn}");
        press(&mut state, KeyCode::Esc);
    }
}

#[test]
fn the_pane_menu_offers_the_results_once_there_are_some() {
    let mut state = shell();
    let offers = |state: &mut ClientShellState| {
        state.open_pane_context_menu("pane_1".into(), 5, 3);
        let Some(ClientShellOverlay::ContextMenu(menu)) = state.overlay.take() else {
            panic!("no menu");
        };
        menu.items().iter().any(|item| item.label == RESULTS_LABEL)
    };
    assert!(!offers(&mut state));

    stand(&mut state, failed());
    assert!(offers(&mut state));
}

#[test]
fn a_run_that_ends_before_its_output_arrives_is_compared_first() {
    let mut state = shell();
    stand(&mut state, standing(VerifyState::Running));
    let (id, _) = press_mark(&mut state).remove(0);

    let ended = run(VerifyState::Failed, "boom");
    let requests = answer(
        &mut state,
        &id,
        Ok(ResponseResult::Verify {
            verify: ended.clone(),
        }),
    );
    let [(id, Method::VerifyStatus(_))] = &requests[..] else {
        panic!("{requests:?}");
    };
    let status = status(Some(ended.clone()), &[]);
    let (id, _) = answer(&mut state, id, Ok(ResponseResult::VerifyStatus { status })).remove(0);
    answer(
        &mut state,
        &id,
        Ok(ResponseResult::Verify { verify: ended }),
    );

    assert!(screen(&mut state).contains("send back"));
}

#[test]
fn a_server_that_cannot_ask_for_assumptions_still_shows_how_agents_stand() {
    let mut state = shell();
    state.set_endpoint_methods(Some(
        METHODS[1..].iter().map(|it| (*it).to_owned()).collect(),
    ));
    stand(&mut state, failed());

    let drawn = screen(&mut state);

    assert!(drawn.contains("[✗]") && !drawn.contains("[?]"), "{drawn}");
    assert!(matches!(
        &press_mark(&mut state)[..],
        [(_, Method::VerifyStatus(_))]
    ));
}

#[test]
fn a_failed_send_is_told_when_the_screen_was_opened_again() {
    let mut state = shell();
    stand(&mut state, failed());
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);
    let (id, _) = press(&mut state, KeyCode::Enter).remove(0);
    press(&mut state, KeyCode::Esc);
    press_mark(&mut state);

    let error = ClientShellEndpointError {
        code: Some("agent_not_found".into()),
        message: "the agent is gone".into(),
    };
    answer(&mut state, &id, Err(error));
    press(&mut state, KeyCode::Esc);

    assert!(screen(&mut state).contains("the agent is gone"));
}

#[test]
fn an_answer_to_a_closed_screen_does_not_change_the_next_one() {
    let mut state = shell();
    stand(&mut state, failed());
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);
    let (id, _) = press(&mut state, KeyCode::Enter).remove(0);
    press(&mut state, KeyCode::Esc);
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);

    answer(&mut state, &id, Ok(ResponseResult::Ok {}));

    assert!(is_open(&state));
}

#[test]
fn the_output_of_every_check_is_there_under_its_name() {
    let mut state = shell();
    stand(&mut state, failed());

    open(&mut state, run(VerifyState::Failed, "boom"), &[]);

    let drawn = screen(&mut state);
    let at = |text: &str| {
        drawn
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {drawn}"))
    };
    assert!(at("clean") < at("boom"));
    assert_eq!(drawn.matches("lint").count(), 3, "{drawn}");
}

#[test]
fn a_screen_learns_that_its_failure_was_sent_and_that_the_agent_answered() {
    let mut state = shell();
    let sent_back = |verify_id: &str| PaneStanding {
        verify_id: verify_id.into(),
        sent_back: Some("t_4".into()),
        ..failed()
    };
    stand(&mut state, sent_back("v_2"));
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);
    assert!(
        screen(&mut state).contains("↵ send back"),
        "an older failure"
    );

    stand(&mut state, sent_back("v_3"));
    assert!(screen(&mut state).contains("sent back to the agent"));

    stand(&mut state, failed());
    assert!(screen(&mut state).contains("↵ send back"));
}

#[test]
fn a_failure_that_could_not_be_sent_keeps_the_screen_and_says_why() {
    let mut state = shell();
    stand(&mut state, failed());
    open(&mut state, run(VerifyState::Failed, "boom"), &[]);
    let (id, _) = press(&mut state, KeyCode::Enter).remove(0);

    let error = ClientShellEndpointError {
        code: Some("verify_not_sent".into()),
        message: "the pane is gone".into(),
    };
    answer(&mut state, &id, Err(error));

    assert!(screen(&mut state).contains("the pane is gone"));
    assert!(is_open(&state));
}
