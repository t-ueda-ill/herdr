use super::*;
use crate::api::schema::{Method, RecordingTarget, ResponseResult};
use crate::client::shell::recording::{load_choices, saved_choices, RecordingChoice};

fn shell_state(snapshot: ClientShellSnapshot) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(surface());
    state
}

fn recording_space() -> ClientShellSnapshot {
    let mut snapshot = snapshot();
    snapshot.workspaces[0].recording = Some(crate::protocol::ClientShellRecording {
        dir: "/logs".into(),
        input: false,
    });
    snapshot.panes[0].recording = Some(crate::protocol::ClientShellPaneRecording { failed: false });
    snapshot
}

fn session_recording() -> ClientShellSnapshot {
    let mut snapshot = snapshot();
    snapshot.session_recording = Some(crate::protocol::ClientShellRecording {
        dir: "/logs".into(),
        input: false,
    });
    snapshot.panes[0].recording = Some(crate::protocol::ClientShellPaneRecording { failed: false });
    snapshot
}

fn space_menu_labels(state: &mut ClientShellState) -> Vec<&'static str> {
    state.open_workspace_context_menu("ws_1".into(), 2, 2);
    let Some(ClientShellOverlay::ContextMenu(menu)) = state.overlay.as_ref() else {
        panic!("space menu should open");
    };
    menu.items().iter().map(|item| item.label).collect()
}

fn choose_space_item(state: &mut ClientShellState, label: &str) {
    let index = space_menu_labels(state)
        .iter()
        .position(|candidate| *candidate == label)
        .unwrap_or_else(|| panic!("space menu should offer {label}"));
    let mut outcome = ClientShellInput::default();
    state.activate_context_menu_item(index, &mut outcome);
}

fn record_pane(state: &mut ClientShellState) -> ClientShellInput {
    let mut outcome = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(crate::input::KeybindAction::RecordPane),
        &mut outcome,
    );
    outcome
}

fn only_method(input: &ClientShellInput) -> (&str, &Method) {
    let [ClientShellAction::Endpoint { request, .. }] = &input.actions[..] else {
        panic!(
            "expected one endpoint request, got {:?}",
            input.actions.len()
        );
    };
    (&request.id, &request.method)
}

fn frame_text(state: &mut ClientShellState) -> String {
    let frame = state.compose(106, 30).expect("frame");
    frame_rows(&frame).join("\n")
}

#[test]
fn the_space_menu_starts_a_recording_in_the_default_folder_and_remembers_it() {
    let mut state = shell_state(snapshot());

    choose_space_item(&mut state, "Start recording...");
    let text = frame_text(&mut state);
    let submit = state.handle_input_bytes(b"\r");
    let (request_id, method) = only_method(&submit);
    let request_id = request_id.to_owned();

    assert!(text.contains("record client-shell"), "{text}");
    assert!(text.contains("~/herdr-logs"), "{text}");
    assert!(matches!(
        method,
        Method::RecordingStart(params)
            if params.target == RecordingTarget::Workspace { workspace_id: "ws_1".into() }
                && params.dir == "~/herdr-logs"
                && !params.input
    ));
    state.handle_endpoint_result("boot-1", &request_id, Ok(ResponseResult::Ok {}));
    assert!(state.overlay.is_none());
    assert_eq!(
        state.recording_choices.get(&ClientEndpointId::Local),
        Some(&RecordingChoice {
            dir: "~/herdr-logs".into(),
            input: false,
        })
    );
}

#[test]
fn tab_in_the_dialog_turns_input_recording_on() {
    let mut state = shell_state(snapshot());
    choose_space_item(&mut state, "Start recording...");

    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Tab,
        KeyModifiers::empty(),
    ))]);
    let text = frame_text(&mut state);
    let submit = state.handle_input_bytes(b"\r");

    assert!(text.contains("[x] record typed input"), "{text}");
    assert!(matches!(only_method(&submit).1, Method::RecordingStart(params) if params.input));
}

#[test]
fn a_refused_folder_keeps_the_dialog_open_with_the_reason() {
    let mut state = shell_state(snapshot());
    choose_space_item(&mut state, "Start recording...");
    let submit = state.handle_input_bytes(b"\r");
    let request_id = only_method(&submit).0.to_owned();

    state.handle_endpoint_result(
        "boot-1",
        &request_id,
        Err(ClientShellEndpointError {
            code: Some("recording_unavailable".into()),
            message: "cannot create /logs".into(),
        }),
    );

    assert!(matches!(
        &state.overlay,
        Some(ClientShellOverlay::RecordingStart(dialog))
            if !dialog.starting && dialog.error.as_deref() == Some("cannot create /logs")
    ));
    assert!(state.recording_choices.is_empty());
}

#[test]
fn a_recording_space_offers_stop_and_stops_after_confirmation() {
    let mut state = shell_state(recording_space());

    assert!(!space_menu_labels(&mut state).contains(&"Start recording..."));
    choose_space_item(&mut state, "Stop recording...");
    let text = frame_text(&mut state);
    let confirm = state.handle_input_bytes(b"\r");

    assert!(text.contains("stop recording client-shell?"), "{text}");
    assert!(matches!(
        only_method(&confirm).1,
        Method::RecordingStop(params)
            if params.target == RecordingTarget::Workspace { workspace_id: "ws_1".into() }
    ));
}

#[test]
fn the_space_menu_hides_recording_while_the_session_records_every_pane() {
    let mut state = shell_state(session_recording());

    let labels = space_menu_labels(&mut state);

    assert!(!labels.contains(&"Start recording..."));
    assert!(!labels.contains(&"Stop recording..."));
}

#[test]
fn the_shortcut_asks_for_a_folder_the_first_time() {
    let mut state = shell_state(snapshot());

    let outcome = record_pane(&mut state);

    assert!(outcome.actions.is_empty());
    assert!(matches!(
        &state.overlay,
        Some(ClientShellOverlay::RecordingStart(dialog))
            if dialog.target == RecordingTarget::Pane { pane_id: "pane_1".into() }
    ));
}

#[test]
fn the_shortcut_starts_the_focused_pane_in_the_last_folder_with_one_toast() {
    let mut state = shell_state(snapshot());
    state.recording_choices.insert(
        ClientEndpointId::Local,
        RecordingChoice {
            dir: "/logs".into(),
            input: true,
        },
    );

    let outcome = record_pane(&mut state);
    let (request_id, method) = only_method(&outcome);
    let request_id = request_id.to_owned();

    assert!(matches!(
        method,
        Method::RecordingStart(params)
            if params.target == RecordingTarget::Pane { pane_id: "pane_1".into() }
                && params.dir == "/logs"
                && params.input
    ));
    assert!(state.overlay.is_none());
    state.handle_endpoint_result("boot-1", &request_id, Ok(ResponseResult::Ok {}));
    assert!(state
        .visible_endpoint_notice
        .as_ref()
        .is_some_and(|notice| {
            notice.key.kind == ClientEndpointNoticeKind::Recording && notice.body.contains("/logs")
        }));
}

#[test]
fn the_shortcut_on_a_recording_pane_asks_before_stopping_it() {
    let mut state = shell_state(recording_space());

    assert!(record_pane(&mut state).actions.is_empty());
    let confirm = state.handle_input_bytes(b"\r");

    assert!(matches!(
        only_method(&confirm).1,
        Method::RecordingStop(params)
            if params.target == RecordingTarget::Pane { pane_id: "pane_1".into() }
    ));
}

#[test]
fn escape_on_the_stop_question_keeps_recording() {
    let mut state = shell_state(recording_space());
    record_pane(&mut state);

    let cancel = state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        KeyCode::Esc,
        KeyModifiers::empty(),
    ))]);

    assert!(cancel.actions.is_empty());
    assert!(state.overlay.is_none());
}

#[test]
fn the_shortcut_under_log_says_the_session_records_and_sends_nothing() {
    let mut state = shell_state(session_recording());

    let outcome = record_pane(&mut state);

    assert!(outcome.actions.is_empty());
    assert!(state.overlay.is_none());
    assert!(state
        .visible_endpoint_notice
        .as_ref()
        .is_some_and(|notice| notice.key.code == "recording:session"));
}

#[test]
fn a_recording_space_row_shows_a_red_dot() {
    let mut recording = shell_state(recording_space());
    let mut plain = shell_state(snapshot());
    let mut session = shell_state(session_recording());

    let row = |state: &mut ClientShellState| {
        let frame = state.compose(106, 30).expect("frame");
        frame_rows(&frame)
            .into_iter()
            .find(|row| row.contains("client-shell"))
            .expect("space row")
    };

    assert!(row(&mut recording).contains('●'));
    assert!(!row(&mut plain).contains('●'));
    assert!(!row(&mut session).contains('●'));
}

#[test]
fn the_last_folder_of_each_server_survives_the_preferences_file() {
    let mut choices = HashMap::new();
    choices.insert(
        ClientEndpointId::Local,
        RecordingChoice {
            dir: "~/logs".into(),
            input: true,
        },
    );

    let saved = saved_choices(&choices);
    let json = serde_json::to_string(&saved).unwrap();
    let loaded = load_choices(serde_json::from_str(&json).unwrap());

    assert_eq!(loaded, choices);
}
