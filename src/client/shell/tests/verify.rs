use super::*;
use crate::api::schema::{Location, Method, ResponseResult, VerifyCheck, VerifyInfo, VerifyState};

fn check(name: &str, run: &str, changed: bool) -> VerifyCheck {
    VerifyCheck {
        name: name.into(),
        run: run.into(),
        changed,
        exit_code: None,
        timed_out: false,
        output: None,
        output_truncated: false,
    }
}

fn run(state: VerifyState, checks: Vec<VerifyCheck>) -> VerifyInfo {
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
        checks,
        guards: Vec::new(),
        guards_changed: false,
        auto: false,
        auto_changed: false,
        reason: None,
        created_at_ms: 1,
        finished_at_ms: None,
    }
}

fn shell() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&panel_config()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.set_endpoint_methods(Some(
        ["verify.run", "verify.allow", "verify.cancel"]
            .iter()
            .map(|method| (*method).to_owned())
            .collect(),
    ));
    state
}

fn screen(state: &mut ClientShellState) -> String {
    frame_rows(&state.compose(106, 24).expect("frame")).join("\n")
}

fn sent(outcome: &ClientShellInput) -> Vec<(String, Method)> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => {
                Some((request.id.clone(), request.method.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Asks for the checks of the pane and answers with `run`.
fn ask(state: &mut ClientShellState, run: VerifyInfo) {
    let mut outcome = ClientShellInput::default();
    state.run_checks("pane_1".into(), &mut outcome);
    let (id, method) = sent(&outcome).remove(0);
    assert!(
        matches!(method, Method::VerifyRun(params) if params.pane_id.as_deref() == Some("pane_1"))
    );
    answer(state, &id, Ok(ResponseResult::Verify { verify: run }));
    pause(state);
}

/// Lets the user look at the screen without typing.
fn pause(state: &mut ClientShellState) {
    if let Some(ClientShellOverlay::Verify(overlay)) = state.overlay.as_mut() {
        overlay.typed_at = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_secs(5))
            .unwrap();
    }
}

fn answer(
    state: &mut ClientShellState,
    id: &str,
    result: Result<ResponseResult, ClientShellEndpointError>,
) {
    let boot_id = state.snapshot.as_deref().unwrap().boot_id.clone();
    state.handle_endpoint_result(&boot_id, id, result);
}

fn press(state: &mut ClientShellState, code: KeyCode) -> Vec<(String, Method)> {
    let mut outcome = ClientShellInput::default();
    let key = crate::input::TerminalKey::new(code, crossterm::event::KeyModifiers::empty());
    assert!(state.route_verify_key(&key, &mut outcome));
    sent(&outcome)
}

#[test]
fn the_pane_menu_offers_the_checks_only_when_the_server_runs_them() {
    let mut state = shell();
    state.open_pane_context_menu("pane_1".into(), 30, 5);
    assert!(screen(&mut state).contains("Run checks"));

    let mut old = shell();
    old.set_endpoint_methods(Some(Default::default()));
    old.open_pane_context_menu("pane_1".into(), 30, 5);
    assert!(!screen(&mut old).contains("Run checks"));
}

#[test]
fn new_commands_are_shown_before_they_can_run() {
    let mut state = shell();
    ask(
        &mut state,
        run(
            VerifyState::Waiting,
            vec![
                check("test", "just check", false),
                check("lint", "just lint --all", true),
            ],
        ),
    );

    let shown = screen(&mut state);

    for text in [
        "Run these checks?",
        "/work/api",
        "just check",
        "lint · changed",
        "just lint --all",
        "outside the agent's sandbox",
    ] {
        assert!(shown.contains(text), "{text}\n{shown}");
    }
    assert!(!shown.contains("test · changed"));
}

#[test]
fn enter_allows_exactly_what_was_shown() {
    let mut state = shell();
    ask(
        &mut state,
        run(
            VerifyState::Waiting,
            vec![check("test", "just check", false)],
        ),
    );
    screen(&mut state);

    let requests = press(&mut state, KeyCode::Enter);

    let (id, Method::VerifyAllow(params)) = &requests[0] else {
        panic!("expected an allow request: {requests:?}");
    };
    assert_eq!(params.verify_id, "v_3");
    assert_eq!(params.definition, "aa11");
    let running = run(
        VerifyState::Running,
        vec![check("test", "just check", false)],
    );
    answer(
        &mut state,
        id,
        Ok(ResponseResult::Verify { verify: running }),
    );
    assert!(state.overlay.is_none());
}

/// Presses Enter until the run is allowed, and returns every screen it showed.
fn read_and_allow(state: &mut ClientShellState, rows: u16) -> String {
    let mut seen = String::new();
    for _ in 0..60 {
        seen += &frame_rows(&state.compose(106, rows).expect("frame")).join("\n");
        if !press(state, KeyCode::Enter).is_empty() {
            return seen;
        }
    }
    panic!("never allowed\n{seen}");
}

fn many_checks() -> Vec<VerifyCheck> {
    (0..12)
        .map(|index| check(&format!("check{index}"), &format!("run-{index}-end"), false))
        .collect()
}

#[test]
fn every_command_was_on_the_screen_before_it_is_allowed() {
    for rows in [13, 24] {
        let mut state = shell();
        ask(&mut state, run(VerifyState::Waiting, many_checks()));

        let seen = read_and_allow(&mut state, rows);

        for index in 0..12 {
            assert!(
                seen.contains(&format!("run-{index}-end")),
                "{rows}: {index}"
            );
        }
    }
}

#[test]
fn keys_pressed_before_the_next_screen_do_not_skip_commands() {
    let mut state = shell();
    ask(&mut state, run(VerifyState::Waiting, many_checks()));
    screen(&mut state);

    for _ in 0..20 {
        assert!(press(&mut state, KeyCode::Enter).is_empty());
    }

    assert!(screen(&mut state).contains("show the rest"));
}

#[test]
fn esc_cancels_the_run() {
    let mut state = shell();
    ask(
        &mut state,
        run(
            VerifyState::Waiting,
            vec![check("test", "just check", false)],
        ),
    );
    screen(&mut state);

    let requests = press(&mut state, KeyCode::Esc);

    assert!(matches!(&requests[0].1, Method::VerifyCancel(target) if target.verify_id == "v_3"));
    assert!(state.overlay.is_none());
}

#[test]
fn a_refused_permission_keeps_the_screen_and_tells_why() {
    let mut state = shell();
    ask(
        &mut state,
        run(
            VerifyState::Waiting,
            vec![check("test", "just check", false)],
        ),
    );
    screen(&mut state);
    let requests = press(&mut state, KeyCode::Enter);

    answer(
        &mut state,
        &requests[0].0,
        Err(ClientShellEndpointError {
            code: Some("verify_changed".into()),
            message: "the commands changed; look at them again".into(),
        }),
    );

    assert!(screen(&mut state).contains("the commands changed"));
}

#[test]
fn allowed_commands_start_without_a_question() {
    let mut state = shell();
    ask(
        &mut state,
        run(
            VerifyState::Running,
            vec![check("test", "just check", false)],
        ),
    );

    assert!(state.overlay.is_none());
    assert!(screen(&mut state).contains("Checks are running"));
}

#[test]
fn enter_typed_for_the_pane_allows_nothing() {
    let mut state = shell();
    let waiting = run(
        VerifyState::Waiting,
        vec![check("test", "just check", false)],
    );
    ask(&mut state, waiting);
    screen(&mut state);

    press(&mut state, KeyCode::Char('s'));

    assert!(press(&mut state, KeyCode::Enter).is_empty());
    assert!(state.overlay.is_some());
}

#[test]
fn another_width_shows_the_commands_from_the_start() {
    let mut state = shell();
    ask(&mut state, run(VerifyState::Waiting, many_checks()));
    state.compose(60, 13).expect("frame");
    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Enter);

    let shown = frame_rows(&state.compose(106, 13).expect("frame")).join("\n");

    assert!(shown.contains("run-0-end"), "{shown}");
}

#[test]
fn esc_cancels_a_run_that_was_just_allowed() {
    let mut state = shell();
    let waiting = run(
        VerifyState::Waiting,
        vec![check("test", "just check", false)],
    );
    ask(&mut state, waiting);
    screen(&mut state);
    press(&mut state, KeyCode::Enter);

    let requests = press(&mut state, KeyCode::Esc);

    assert!(matches!(&requests[0].1, Method::VerifyCancel(_)));
}

#[test]
fn the_screen_tells_which_rules_changed_even_when_they_are_gone() {
    let mut state = shell();
    let mut waiting = run(
        VerifyState::Waiting,
        vec![check("test", "just check", false)],
    );
    waiting.guards_changed = true;
    waiting.auto = true;
    ask(&mut state, waiting);

    let screen = screen(&mut state);

    assert!(screen.contains("decides what passes · changed"), "{screen}");
    assert!(screen.contains("none"));
    assert!(screen.contains("whenever an agent stops"));
    assert!(!screen.contains("runs · changed"));
}
