use std::time::{Duration, Instant};

use super::screen_layouts::{give_plugin_layout, state_choosing};
use super::*;
use crate::api::schema::{
    Assumption, AssumptionReply, AssumptionVerdict, AssumptionsAnswer, AssumptionsInfo,
    AssumptionsState, Method, PluginViewColumn, PluginViewContent, PluginViewItem, PluginViewKind,
    PluginViewSnapshot, PluginViewState, ResponseResult,
};
use crate::client::shell::assumptions::CHECK_LABEL;

const METHODS: [&str; 7] = [
    "pane.focus",
    "agent.assumptions.ask",
    "agent.assumptions.list",
    "agent.assumptions.get",
    "agent.assumptions.reply",
    "plugin.view.read",
    "plugin.view.select",
];

const COMPACT_BOARD: &str = r#"title = "Desk"

[root]
type = "row"
children = [
  { view = "builtin:spaces", size = { cells = 20 } },
  { view = "herdr.board", options = { compact = true }, size = { cells = 50 } },
  { view = "builtin:main" },
]
"#;

fn agent_snapshot() -> ClientShellSnapshot {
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
    projected
}

fn advertise(state: &mut ClientShellState, methods: &[&str]) {
    state.set_endpoint_methods(Some(methods.iter().map(|it| (*it).to_owned()).collect()));
}

fn shell_with(methods: &[&str]) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&panel_config()));
    state.set_snapshot(Box::new(agent_snapshot()));
    state.set_pane_surface(surface());
    advertise(&mut state, methods);
    state
}

fn shell() -> ClientShellState {
    shell_with(&METHODS)
}

fn info(state: AssumptionsState, count: usize) -> AssumptionsInfo {
    AssumptionsInfo {
        task_id: "t_1".into(),
        pane_id: "pane_1".into(),
        state,
        count,
        reason: (state == AssumptionsState::Failed).then(|| "the agent wrote no answer".into()),
    }
}

fn listed(state: &mut ClientShellState, info: AssumptionsInfo) {
    let active = state.active_endpoint_id.clone();
    state.receive_assumptions(
        &active,
        Ok(ResponseResult::AssumptionsList {
            assumptions: vec![info],
        }),
    );
}

fn item(decided: &str) -> Assumption {
    Assumption {
        decided: decided.into(),
        basis: "not said".into(),
        if_wrong: "done again".into(),
    }
}

fn answer(items: Vec<Assumption>, text: Option<&str>) -> ResponseResult {
    ResponseResult::AssumptionsAnswer {
        answer: AssumptionsAnswer {
            info: info(AssumptionsState::Ready, items.len()),
            items,
            text: text.map(str::to_string),
        },
    }
}

fn screen(state: &mut ClientShellState) -> String {
    frame_rows(&state.compose(106, 30).expect("frame")).join("\n")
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

fn press_mark(state: &mut ClientShellState) -> ClientShellInput {
    screen(state);
    let (rect, _) = state.assumptions.hits.last().expect("a mark").clone();
    click(state, rect.right() - 2, rect.y)
}

fn click(state: &mut ClientShellState, column: u16, row: u16) -> ClientShellInput {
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
    outcome
}

fn key(state: &mut ClientShellState, code: KeyCode) -> ClientShellInput {
    state.handle_raw_events(vec![RawInputEvent::Key(crate::input::TerminalKey::new(
        code,
        KeyModifiers::NONE,
    ))])
}

fn type_text(state: &mut ClientShellState, text: &str) {
    for character in text.chars() {
        key(state, KeyCode::Char(character));
    }
}

/// Presses the mark of an agent that answered with `items`.
fn open(state: &mut ClientShellState, items: Vec<Assumption>) {
    listed(state, info(AssumptionsState::Ready, items.len()));
    let requests = sent(&press_mark(state));
    let [(id, Method::AssumptionsGet(_))] = &requests[..] else {
        panic!("{requests:?}");
    };
    state.handle_endpoint_result("boot-1", id, Ok(answer(items, None)));
}

fn is_open(state: &ClientShellState) -> bool {
    matches!(state.overlay, Some(ClientShellOverlay::Assumptions(_)))
}

#[test]
fn each_agent_row_shows_where_its_question_stands() {
    let mut state = shell();
    assert!(screen(&mut state).contains("[?]"));

    for (info, mark) in [
        (info(AssumptionsState::Asking, 0), "[…]"),
        (info(AssumptionsState::NeedsInput, 0), "[…]"),
        (info(AssumptionsState::Ready, 3), "[3]"),
        (info(AssumptionsState::Failed, 0), "[!]"),
        (info(AssumptionsState::Answered, 3), "[?]"),
    ] {
        listed(&mut state, info);
        let drawn = screen(&mut state);
        assert!(drawn.contains(mark), "{mark}: {drawn}");
    }
}

#[test]
fn a_server_without_the_methods_shows_no_mark_and_no_menu_item() {
    let mut state = shell_with(&["pane.split"]);
    assert!(!screen(&mut state).contains("[?]"));
    state.open_pane_context_menu("pane_1".into(), 5, 3);
    let Some(ClientShellOverlay::ContextMenu(menu)) = state.overlay.as_ref() else {
        panic!("no menu");
    };
    assert!(menu.items().iter().all(|item| item.label != CHECK_LABEL));
}

#[test]
fn pressing_the_mark_asks_the_agent_and_does_not_focus_its_pane() {
    let mut state = shell();

    let requests = sent(&press_mark(&mut state));

    match &requests[..] {
        [(_, Method::AssumptionsAsk(params))] => {
            assert_eq!(params.pane_id, "pane_1");
            assert!(!params.allow_off_host);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_pane_menu_and_the_key_action_ask_the_agent_too() {
    let mut state = shell();
    state.open_pane_context_menu("pane_1".into(), 5, 3);
    let Some(ClientShellOverlay::ContextMenu(menu)) = state.overlay.as_ref() else {
        panic!("no menu");
    };
    let index = menu
        .items()
        .iter()
        .position(|item| item.label == CHECK_LABEL)
        .expect("the menu item");
    let mut outcome = ClientShellInput::default();
    state.activate_context_menu_item(index, &mut outcome);
    assert!(matches!(
        &sent(&outcome)[..],
        [(_, Method::AssumptionsAsk(_))]
    ));

    let mut outcome = ClientShellInput::default();
    state.check_focused_assumptions(&mut outcome);
    assert!(matches!(
        &sent(&outcome)[..],
        [(_, Method::AssumptionsAsk(_))]
    ));
}

#[test]
fn a_waiting_agent_is_not_asked_twice_and_a_blocked_one_is_focused() {
    let mut state = shell();
    listed(&mut state, info(AssumptionsState::Asking, 0));
    assert!(sent(&press_mark(&mut state)).is_empty());

    listed(&mut state, info(AssumptionsState::NeedsInput, 0));
    assert!(matches!(
        &sent(&press_mark(&mut state))[..],
        [(_, Method::PaneFocus(_))]
    ));
}

#[test]
fn the_board_marks_agent_cards_as_boxes_and_as_rows_but_not_task_cards() {
    for box_drawn in [true, false] {
        let mut state = state_choosing(if box_drawn { "herdr.board" } else { "ex.desk" });
        if !box_drawn {
            give_plugin_layout(&mut state, "ex.desk", COMPACT_BOARD);
        }
        state.set_snapshot(Box::new(agent_snapshot()));
        advertise(&mut state, &METHODS);
        let card = |id: &str, space: &str| PluginViewItem {
            id: id.into(),
            label: id.into(),
            badges: vec![crate::api::schema::PluginViewBadge {
                text: space.into(),
                tone: None,
            }],
            ..PluginViewItem::default()
        };
        let items = vec![card("pane_1", "space"), card("t_7", "space")];
        state.receive_plugin_view(
            "herdr.board",
            Ok(ResponseResult::PluginView {
                view: PluginViewSnapshot {
                    view: "herdr.board".into(),
                    title: "Agent board".into(),
                    kind: PluginViewKind::Board,
                    revision: 1,
                    state: PluginViewState::Ready,
                    content: Some(PluginViewContent::Board {
                        columns: vec![PluginViewColumn {
                            id: "done".into(),
                            title: "Answered".into(),
                            items,
                            ..PluginViewColumn::default()
                        }],
                    }),
                    error: None,
                    refreshed_unix_ms: None,
                    selectable: true,
                    menu: Vec::new(),
                    movable: true,
                },
            }),
        );

        let frame = state.compose(130, 40).expect("frame");
        let drawn = frame_rows(&frame);

        assert_eq!(state.assumptions.hits.len(), 1, "{drawn:#?}");
        let (rect, pane) = state.assumptions.hits[0].clone();
        assert_eq!(pane, "pane_1");
        let row = &drawn[usize::from(rect.y)];
        assert!(row.contains("[?]"), "{row}");
        assert_eq!(row.contains("─[?]"), box_drawn, "{row}");
        if !box_drawn {
            assert!(row.contains("space [?]"), "the badge stays whole: {row}");
        }
        let requests = sent(&click(&mut state, rect.right() - 1, rect.y));
        assert!(
            matches!(&requests[..], [(_, Method::AssumptionsAsk(_))]),
            "{requests:?}"
        );

        super::check_results::stand(&mut state, super::check_results::failed());
        let drawn = frame_rows(&state.compose(130, 40).expect("frame"));
        let row = &drawn[usize::from(rect.y)];
        assert_eq!(state.check_marks.hits.len(), 1, "{drawn:#?}");
        assert_eq!(row.contains("[✗]─[?]"), box_drawn, "{row}");
        if !box_drawn {
            assert!(row.contains("space [✗] [?]"), "{row}");
        }
    }
}

#[test]
fn the_replies_go_out_together_once_every_item_has_one() {
    let mut state = shell();
    open(&mut state, vec![item("A"), item("B"), item("C")]);
    let drawn = screen(&mut state);
    for shown in ["claude", "1/3", "A", "not said", "done again", "y right"] {
        assert!(drawn.contains(shown), "{shown}: {drawn}");
    }
    assert!(!drawn.contains("send"), "{drawn}");

    key(&mut state, KeyCode::Char('y'));
    key(&mut state, KeyCode::Char('n'));
    assert!(sent(&key(&mut state, KeyCode::Enter)).is_empty());
    key(&mut state, KeyCode::Char('e'));
    type_text(&mut state, "yes n");
    key(&mut state, KeyCode::Enter);
    assert!(screen(&mut state).contains("↵ send"));
    let requests = sent(&key(&mut state, KeyCode::Enter));

    let [(id, Method::AssumptionsReply(params))] = &requests[..] else {
        panic!("{requests:?}");
    };
    assert_eq!(params.task_id, "t_1");
    assert_eq!(
        params.replies,
        [
            AssumptionReply {
                verdict: Some(AssumptionVerdict::Right),
                text: None
            },
            AssumptionReply {
                verdict: Some(AssumptionVerdict::Wrong),
                text: None
            },
            AssumptionReply {
                verdict: None,
                text: Some("yes n".into())
            },
        ]
    );
    state.handle_endpoint_result(
        "boot-1",
        id,
        Ok(ResponseResult::Assumptions {
            assumptions: info(AssumptionsState::Answered, 3),
        }),
    );
    assert!(!is_open(&state));
    assert!(screen(&mut state).contains("[?]"));
}

#[test]
fn replies_not_sent_are_there_when_the_screen_opens_again() {
    let mut state = shell();
    open(&mut state, vec![item("A"), item("B")]);
    key(&mut state, KeyCode::Char('n'));
    key(&mut state, KeyCode::Esc);
    assert!(!is_open(&state));

    open(&mut state, vec![item("A"), item("B")]);

    assert!(screen(&mut state).contains("2/2"));
    key(&mut state, KeyCode::Left);
    assert!(screen(&mut state).contains("wrong"));
}

#[test]
fn escape_while_typing_leaves_the_reply_and_not_the_screen() {
    let mut state = shell();
    open(&mut state, vec![item("A")]);
    key(&mut state, KeyCode::Char('e'));
    type_text(&mut state, "y");

    key(&mut state, KeyCode::Esc);

    assert!(is_open(&state));
    assert!(!screen(&mut state).contains("↵ send"));
}

#[test]
fn the_buttons_work_with_the_mouse() {
    let mut state = shell();
    open(&mut state, vec![item("A")]);
    screen(&mut state);
    let (right, _) = state.hits.assumptions_buttons[0];

    click(&mut state, right.x + 1, right.y);

    screen(&mut state);
    let (send, _) = state.hits.assumptions_buttons[0];
    let requests = sent(&click(&mut state, send.x + 1, send.y));
    assert!(
        matches!(&requests[..], [(_, Method::AssumptionsReply(_))]),
        "{requests:?}"
    );
}

#[test]
fn an_answer_in_free_text_is_shown_as_written_and_a_failure_with_its_reason() {
    let mut state = shell();
    listed(&mut state, info(AssumptionsState::Ready, 0));
    assert!(screen(&mut state).contains("[0]"));
    let requests = sent(&press_mark(&mut state));
    state.handle_endpoint_result(
        "boot-1",
        &requests[0].0,
        Ok(answer(Vec::new(), Some("Nothing was left unsaid."))),
    );
    assert!(screen(&mut state).contains("Nothing was left unsaid."));
    key(&mut state, KeyCode::Esc);

    listed(&mut state, info(AssumptionsState::Failed, 0));
    assert!(press_mark(&mut state).actions.is_empty());
    assert!(screen(&mut state).contains("the agent wrote no answer"));
    assert!(matches!(
        &sent(&key(&mut state, KeyCode::Enter))[..],
        [(_, Method::AssumptionsAsk(_))]
    ));
}

#[test]
fn an_off_host_agent_is_asked_after_the_user_allows_it_once() {
    let mut state = shell();
    let requests = sent(&press_mark(&mut state));
    state.handle_endpoint_result(
        "boot-1",
        &requests[0].0,
        Err(ClientShellEndpointError {
            code: Some("agent_off_host_undeclared".into()),
            message: "run `herdr pane declare-agent`".into(),
        }),
    );
    let drawn = screen(&mut state);
    assert!(drawn.contains("allow and send"), "{drawn}");
    assert!(!drawn.contains("declare-agent"), "{drawn}");

    let requests = sent(&key(&mut state, KeyCode::Enter));

    match &requests[..] {
        [(_, Method::AssumptionsAsk(params))] => assert!(params.allow_off_host),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_long_item_scrolls_to_its_end_and_no_further() {
    let mut state = shell();
    let mut long = item("A");
    long.if_wrong = (0..40).map(|n| format!("line{n}\n")).collect();
    open(&mut state, vec![long]);
    assert!(!screen(&mut state).contains("line39"));

    for _ in 0..20 {
        key(&mut state, KeyCode::PageDown);
        screen(&mut state);
    }
    assert!(screen(&mut state).contains("line39"));
    key(&mut state, KeyCode::PageUp);
    assert!(!screen(&mut state).contains("line39"));
}

#[test]
fn the_questions_are_listed_soon_when_awaited_or_an_agent_changed_and_seldom_otherwise() {
    let mut state = shell();
    let start = Instant::now();
    let lists = |state: &mut ClientShellState, after_ms: u64, info: AssumptionsInfo| {
        let mut outcome = ClientShellInput::default();
        state.sync_assumptions(start + Duration::from_millis(after_ms), &mut outcome);
        let ids: Vec<_> = outcome
            .actions
            .iter()
            .filter_map(|action| match action {
                ClientShellAction::EndpointQuery { request, .. } => Some(request.id.clone()),
                _ => None,
            })
            .collect();
        for id in &ids {
            let active = state.active_endpoint_id.clone();
            state.handle_endpoint_query_result(
                &active,
                "boot-1",
                id,
                Ok(ResponseResult::AssumptionsList {
                    assumptions: vec![info.clone()],
                }),
            );
        }
        ids.len()
    };

    assert_eq!(lists(&mut state, 0, info(AssumptionsState::Ready, 1)), 1);
    assert_eq!(
        lists(&mut state, 9_000, info(AssumptionsState::Ready, 1)),
        0
    );
    assert_eq!(
        lists(&mut state, 60_000, info(AssumptionsState::Ready, 1)),
        1
    );
    let mut changed = agent_snapshot();
    changed.revision = 2;
    changed.agents[0].agent_status = AgentStatus::Working;
    state.set_snapshot(Box::new(changed));
    assert_eq!(
        lists(&mut state, 60_100, info(AssumptionsState::Asking, 0)),
        1
    );
    assert_eq!(
        lists(&mut state, 60_500, info(AssumptionsState::Asking, 0)),
        0
    );
    assert_eq!(
        lists(&mut state, 61_200, info(AssumptionsState::Ready, 1)),
        1
    );
}

#[test]
fn another_dialog_opened_meanwhile_is_not_replaced() {
    let mut state = shell();
    listed(&mut state, info(AssumptionsState::Ready, 1));
    let requests = sent(&press_mark(&mut state));
    state.open_memo();

    state.handle_endpoint_result("boot-1", &requests[0].0, Ok(answer(vec![item("A")], None)));

    assert!(matches!(state.overlay, Some(ClientShellOverlay::Memo(_))));
}

#[test]
fn a_late_answer_leaves_the_screen_of_another_agent_as_it_is() {
    let mut state = shell();
    let asked = sent(&press_mark(&mut state));
    let mut other = info(AssumptionsState::Ready, 1);
    other.pane_id = "pane_2".into();
    other.task_id = "t_2".into();
    state.show_answer(AssumptionsAnswer {
        info: other,
        items: vec![item("other")],
        text: None,
    });

    state.handle_endpoint_result(
        "boot-1",
        &asked[0].0,
        Ok(ResponseResult::Assumptions {
            assumptions: info(AssumptionsState::Asking, 0),
        }),
    );

    let drawn = screen(&mut state);
    assert!(drawn.contains("other"), "{drawn}");
}

#[test]
fn replies_not_sent_outlive_a_visit_to_another_server_but_not_a_new_question() {
    let mut state = shell();
    open(&mut state, vec![item("A"), item("B")]);
    key(&mut state, KeyCode::Char('n'));
    key(&mut state, KeyCode::Esc);
    state.reset_endpoint_projection();
    state.set_pane_surface(surface());

    open(&mut state, vec![item("A"), item("B")]);
    assert!(screen(&mut state).contains("2/2"));
    key(&mut state, KeyCode::Esc);

    open(&mut state, vec![item("C"), item("D")]);
    assert!(screen(&mut state).contains("1/2"));
}

#[test]
fn an_answer_another_client_replied_to_only_changes_the_mark() {
    let mut state = shell();
    listed(&mut state, info(AssumptionsState::Ready, 1));
    let requests = sent(&press_mark(&mut state));

    state.handle_endpoint_result(
        "boot-1",
        &requests[0].0,
        Ok(ResponseResult::AssumptionsAnswer {
            answer: AssumptionsAnswer {
                info: info(AssumptionsState::Answered, 1),
                items: vec![item("A")],
                text: None,
            },
        }),
    );

    assert!(!is_open(&state));
    assert!(screen(&mut state).contains("[?]"));
}

#[test]
fn a_frame_without_marks_leaves_nothing_to_press() {
    let mut state = shell();
    screen(&mut state);
    let (rect, _) = state.assumptions.hits[0].clone();
    advertise(&mut state, &["pane.focus"]);
    state.pane_surface = None;
    screen(&mut state);

    let requests = sent(&click(&mut state, rect.right() - 1, rect.y));

    assert!(
        !requests
            .iter()
            .any(|(_, method)| matches!(method, Method::AssumptionsAsk(_))),
        "{requests:?}"
    );
}

#[test]
fn a_toast_over_a_mark_takes_the_click() {
    let mut state = shell();
    screen(&mut state);
    let (rect, _) = state.assumptions.hits[0].clone();
    state.hits.notification_toast = rect;

    let requests = sent(&click(&mut state, rect.right() - 1, rect.y));

    assert!(
        !requests
            .iter()
            .any(|(_, method)| matches!(method, Method::AssumptionsAsk(_))),
        "{requests:?}"
    );
}

#[test]
fn replies_that_wait_to_be_allowed_are_not_swapped_for_a_new_question() {
    let mut state = shell();
    open(&mut state, vec![item("A")]);
    key(&mut state, KeyCode::Char('y'));
    let requests = sent(&key(&mut state, KeyCode::Enter));
    state.handle_endpoint_result(
        "boot-1",
        &requests[0].0,
        Err(ClientShellEndpointError {
            code: Some("agent_off_host_undeclared".into()),
            message: "not declared".into(),
        }),
    );

    assert!(sent(&key(&mut state, KeyCode::Char('r'))).is_empty());

    match &sent(&key(&mut state, KeyCode::Enter))[..] {
        [(_, Method::AssumptionsReply(params))] => assert!(params.allow_off_host),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_narrow_screen_keeps_the_button_that_closes_it() {
    let mut state = shell();
    open(&mut state, vec![item("A"), item("B")]);
    key(&mut state, KeyCode::Char('y'));
    key(&mut state, KeyCode::Char('y'));
    state.compose(50, 24).expect("frame");
    let (close, _) = *state
        .hits
        .assumptions_buttons
        .iter()
        .find(|(_, button)| *button == crate::client::shell::assumptions::AssumptionsButton::Close)
        .expect("a close button");

    click(&mut state, close.x + 1, close.y);

    assert!(!is_open(&state));
}
