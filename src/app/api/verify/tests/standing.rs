use bytes::Bytes;

use super::*;
use crate::api::schema::{
    PaneStanding, PluginViewContent, PluginViewReadParams, TaskPurpose, TaskState,
    VerifySendBackParams,
};
use crate::detect::{Agent, AgentState};
use crate::events::AppEvent;
use crate::layout::PaneId;

type Pty = tokio::sync::mpsc::Receiver<Bytes>;

impl Fixture {
    fn terminal(&self, pane: PaneId) -> TerminalId {
        self.app.state.workspaces[0].tabs[0].panes[&pane]
            .attached_terminal_id
            .clone()
    }

    /// Puts an idle agent in the pane, with a terminal that takes input.
    fn with_agent(&mut self, pane: PaneId, in_ssh: bool) -> Pty {
        let terminal = self.terminal(pane);
        self.app
            .state
            .terminals
            .get_mut(&terminal)
            .unwrap()
            .set_detected_state(Some(Agent::Claude), AgentState::Idle);
        let (mut runtime, pty) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                80, 24, 0, b"", 8,
            );
        runtime.test_set_in_ssh(in_ssh);
        self.app.state.insert_test_runtime(pane, runtime);
        pty
    }

    fn second_agent(&mut self, folder: &str) -> (PaneId, Pty) {
        let pane = self.app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        self.app.state.ensure_test_terminals();
        let terminal = self.terminal(pane);
        self.app.state.terminals.get_mut(&terminal).unwrap().cwd = self.repo.join(folder);
        let pty = self.with_agent(pane, false);
        (pane, pty)
    }

    fn answer(&mut self, method: Method) -> Result<ResponseResult, String> {
        let response = self.app.handle_api_request(Request {
            id: "req".into(),
            method,
        });
        match serde_json::from_str::<SuccessResponse>(&response) {
            Ok(success) => Ok(success.result),
            Err(_) => Err(serde_json::from_str::<ErrorResponse>(&response)
                .unwrap()
                .error
                .code),
        }
    }

    fn standings(&mut self) -> Vec<PaneStanding> {
        match self.answer(Method::VerifyStandings(EmptyParams {})) {
            Ok(ResponseResult::VerifyStandings { standings }) => standings,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn standing(&mut self) -> PaneStanding {
        let mut standings = self.standings();
        assert_eq!(standings.len(), 1, "{standings:?}");
        standings.remove(0)
    }

    fn send_back(&mut self, run: &VerifyInfo, note: &str, allow: bool) -> Result<String, String> {
        let method = Method::VerifySendBack(VerifySendBackParams {
            verify_id: run.verify_id.clone(),
            pane_id: self.pane.clone(),
            note: Some(note.into()),
            allow_off_host: allow,
        });
        match self.answer(method)? {
            ResponseResult::TaskInfo { task } => {
                assert_eq!(task.purpose, Some(TaskPurpose::CheckFailure));
                Ok(task.task_id)
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    fn agent_becomes(&mut self, state: AgentState) {
        let pane_id = self.agent_pane();
        self.app.handle_internal_event(AppEvent::StateChanged {
            pane_id,
            agent: Some(Agent::Claude),
            state,
            visible_blocker: false,
            visible_working: state == AgentState::Working,
            process_exited: false,
            observed_at: Instant::now(),
        });
    }

    fn task_state(&self, task: &str) -> TaskState {
        let task = TaskId::parse(task).unwrap();
        self.app.state.tasks.get(task).unwrap().state
    }

    /// The titles of the board's columns with the footers of their cards.
    fn board(&mut self) -> Vec<(String, Vec<Option<String>>)> {
        let read = Method::PluginViewRead(PluginViewReadParams {
            view: "herdr.board".into(),
            since_revision: None,
        });
        let Ok(ResponseResult::PluginView { view }) = self.answer(read) else {
            panic!("no board");
        };
        let Some(PluginViewContent::Board { columns }) = view.content else {
            panic!("no board");
        };
        columns
            .into_iter()
            .filter(|column| !column.items.is_empty())
            .map(|column| {
                let footers = column.items.into_iter().map(|item| item.footer).collect();
                (column.title, footers)
            })
            .collect()
    }
}

fn written(pty: &mut Pty) -> String {
    let mut text = Vec::new();
    while let Ok(bytes) = pty.try_recv() {
        text.extend_from_slice(&bytes);
    }
    String::from_utf8_lossy(&text).into_owned()
}

#[tokio::test]
async fn an_agent_has_no_standing_until_its_checks_were_asked_for() {
    let mut fixture = fixture(&check("test", "true"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    assert_eq!(fixture.standings(), []);

    let run = fixture.run().unwrap();
    assert_eq!(fixture.standing().state, VerifyState::Waiting);
    fixture.allow(&run).unwrap();
    fixture.settled(&run.verify_id);

    let standing = fixture.standing();
    assert_eq!(standing.pane_id, fixture.pane);
    assert_eq!(standing.verify_id, run.verify_id);
    assert_eq!(standing.state, VerifyState::Passed);
    assert_eq!(standing.standing, VerifyStanding::Current);
    assert_eq!(standing.failed, None);
}

#[tokio::test]
async fn a_pane_without_an_agent_has_no_standing() {
    let mut fixture = fixture(&check("test", "true"));
    fixture.run_allowed();

    assert_eq!(fixture.standings(), []);
}

#[tokio::test]
async fn a_failure_is_named_and_a_pass_tells_that_guards_changed() {
    let mut fixture = fixture(&check("test", "exit 3"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    fixture.run_allowed();
    assert_eq!(
        fixture.standing().failed.as_deref(),
        Some("test exited with 3")
    );

    fixture.define(&check("test", "exit 0"));
    fixture.run_allowed();

    let standing = fixture.standing();
    assert_eq!(standing.state, VerifyState::Passed);
    assert!(standing.guards_changed);
}

#[tokio::test]
async fn a_result_is_outdated_while_an_agent_works_and_when_it_left_changes() {
    let mut fixture = fixture(&check("test", "true"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    fixture.run_allowed();

    fixture.set_agent(pane, AgentState::Working);
    assert_eq!(fixture.standing().standing, VerifyStanding::Outdated);

    fixture.agent_stops();
    assert_eq!(
        fixture.standing().standing,
        VerifyStanding::Current,
        "it changed nothing"
    );

    fixture.write("file.txt", "two\n");
    fixture.set_agent(pane, AgentState::Working);
    fixture.set_agent(pane, AgentState::Idle);
    fixture
        .app
        .start_due_checks(Instant::now() + auto::QUIET * 2);
    fixture.drain_until(|fixture| {
        let terminal = fixture.terminal(pane);
        (!fixture.app.verify.auto.is_unsettled(&terminal)).then_some(())
    });
    assert_eq!(fixture.standing().standing, VerifyStanding::Outdated);
    assert_eq!(fixture.runs(), 1, "not automatic");
}

#[tokio::test]
async fn a_result_nobody_can_compare_any_more_does_not_hold() {
    for asked in [true, false] {
        let mut fixture = fixture(&check("test", "true"));
        let pane = fixture.agent_pane();
        let _pty = fixture.with_agent(pane, false);
        fixture.run_allowed();
        // A folder nobody has looked at yet.
        let terminal = fixture.terminal(pane);
        fixture.app.state.terminals.get_mut(&terminal).unwrap().cwd = fixture.repo.join(".herdr");
        std::fs::remove_file(fixture.repo.join(".herdr/verify.toml")).unwrap();

        if asked {
            assert_eq!(fixture.status(), Err("verify_not_defined".into()));
        } else {
            fixture.set_agent(pane, AgentState::Working);
            fixture.set_agent(pane, AgentState::Idle);
            fixture
                .app
                .start_due_checks(Instant::now() + auto::QUIET * 2);
            fixture.drain_until(|fixture| {
                let terminal = fixture.terminal(pane);
                (!fixture.app.verify.auto.is_unsettled(&terminal)).then_some(())
            });
        }

        fixture.standings();
        fixture.drain_until(|fixture| {
            let nested = fixture.app.verify.nested.borrow().looked_at(1);
            nested.then_some(())
        });
        assert_eq!(fixture.standing().standing, VerifyStanding::Outdated);
    }
}

#[tokio::test]
async fn every_agent_of_a_work_tree_has_its_standing_and_none_of_a_tree_inside_it() {
    let mut fixture = fixture(&check("test", "true"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    let (_, _below) = fixture.second_agent(".herdr");
    std::fs::create_dir_all(fixture.repo.join("trees/a/src")).unwrap();
    fixture.write("trees/a/.git", "gitdir: elsewhere\n");
    let (_, _nested) = fixture.second_agent("trees/a/src");
    fixture.run_allowed();

    // The first answer leaves out folders nobody has looked at yet.
    let known = fixture.standings().len();
    let standings = fixture.drain_until(|fixture| {
        let nested = fixture.app.verify.nested.borrow().looked_at(2);
        nested.then(|| fixture.standings())
    });

    assert_eq!(known, 1);
    assert_eq!(standings.len(), 2, "{standings:?}");
    assert_eq!(standings[0].verify_id, standings[1].verify_id);
}

#[tokio::test]
async fn a_stopped_agent_whose_checks_failed_or_wait_needs_the_user_on_the_board() {
    let mut fixture = fixture(&check("test", "exit 1"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    let titles = |board: &[(String, Vec<Option<String>>)]| board[0].0.clone();
    assert_ne!(titles(&fixture.board()), "Needs you");

    let run = fixture.run().unwrap();
    assert_eq!(
        fixture.board(),
        [("Needs you".into(), vec![Some("checks wait for you".into())])]
    );

    fixture.allow(&run).unwrap();
    fixture.settled(&run.verify_id);
    assert_eq!(
        fixture.board(),
        [("Needs you".into(), vec![Some("test exited with 1".into())])]
    );

    fixture.write("file.txt", "two\n");
    fixture.status().unwrap();
    assert_ne!(titles(&fixture.board()), "Needs you", "outdated");
}

#[tokio::test]
async fn a_failure_goes_back_to_the_agent_once_with_the_note() {
    let mut fixture = fixture(&check("test", "echo left 2; exit 1"));
    let pane = fixture.agent_pane();
    let mut pty = fixture.with_agent(pane, false);
    let run = fixture.run_allowed();

    let task = fixture.send_back(&run, "keep empty rows", false).unwrap();

    let sent = written(&mut pty);
    assert!(sent.contains("`test` ran `echo left 2; exit 1` and exited with 1"));
    assert!(sent.contains("left 2") && sent.contains("My note: keep empty rows"));
    assert_eq!(fixture.standing().sent_back, Some(task));
    assert_ne!(fixture.board()[0].0, "Needs you", "the agent has to act");
    assert_eq!(
        fixture.send_back(&run, "", false),
        Err("verify_sent_back".into())
    );
}

#[tokio::test]
async fn only_a_failure_that_still_holds_can_go_back() {
    let mut fixture = fixture(&check("test", "test ! -e bad"));
    let pane = fixture.agent_pane();
    let mut pty = fixture.with_agent(pane, false);
    let passed = fixture.run_allowed();
    assert_eq!(
        fixture.send_back(&passed, "", false),
        Err("verify_not_failed".into())
    );

    fixture.write("bad", "");
    let failed = fixture.run().unwrap();
    let failed = fixture.settled(&failed.verify_id);
    fixture.write("file.txt", "two\n");
    fixture.status().unwrap();
    assert_eq!(
        fixture.send_back(&failed, "", false),
        Err("verify_outdated".into())
    );

    let newer = fixture.run().unwrap();
    fixture.settled(&newer.verify_id);
    assert_eq!(
        fixture.send_back(&failed, "", false),
        Err("verify_outdated".into())
    );
    assert_eq!(written(&mut pty), "");
}

#[tokio::test]
async fn an_agent_herdr_cannot_check_gets_a_failure_only_with_the_users_yes() {
    let mut fixture = fixture(&check("test", "exit 1"));
    let run = fixture.run_allowed();
    let pane = fixture.agent_pane();
    let mut pty = fixture.with_agent(pane, true);

    let refused = fixture.send_back(&run, "", false);
    assert_eq!(refused, Err("agent_off_host_undeclared".into()));
    assert_eq!(written(&mut pty), "");
}

#[tokio::test]
async fn the_checks_run_once_after_the_agent_answered_a_failure() {
    let mut fixture = fixture(&check("test", "test -e fixed"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    let run = fixture.run_allowed();
    let task = fixture.send_back(&run, "", false).unwrap();

    fixture.agent_becomes(AgentState::Working);
    fixture.write("file.txt", "two\n");
    fixture.agent_becomes(AgentState::Idle);
    fixture
        .drain_until(|fixture| (fixture.task_state(&task) == TaskState::Completed).then_some(()));
    fixture.look_after_quiet();
    fixture.await_runs(2);
    let again = fixture.standing();
    assert_eq!(again.state, VerifyState::Failed);
    assert_eq!(again.sent_back, None, "not sent back by itself");

    fixture.write("file.txt", "three\n");
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 2, "only once");
}

#[tokio::test]
async fn an_answer_without_changes_runs_nothing_and_the_failure_can_go_back_again() {
    let mut fixture = fixture(&check("test", "exit 1"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    let run = fixture.run_allowed();
    let task = fixture.send_back(&run, "", false).unwrap();

    fixture.agent_becomes(AgentState::Working);
    fixture.agent_becomes(AgentState::Idle);
    fixture
        .drain_until(|fixture| (fixture.task_state(&task) == TaskState::Completed).then_some(()));
    fixture.look_after_quiet();

    assert_eq!(fixture.runs(), 1);
    assert_eq!(fixture.board()[0].0, "Needs you");

    fixture.write("file.txt", "two\n");
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 1, "a later change is not the answer");

    fixture.write("file.txt", "one\n");
    fixture.status().unwrap();
    assert!(fixture.send_back(&run, "really", false).is_ok());
}

#[tokio::test]
async fn a_failure_does_not_go_to_an_agent_that_left_the_work_tree() {
    let mut fixture = fixture(&check("test", "exit 1"));
    let run = fixture.run_allowed();
    let pane = fixture.agent_pane();
    let mut pty = fixture.with_agent(pane, false);
    let terminal = fixture.terminal(pane);
    let elsewhere = std::env::temp_dir();
    fixture.app.state.terminals.get_mut(&terminal).unwrap().cwd = elsewhere;

    assert_eq!(
        fixture.send_back(&run, "", false),
        Err("invalid_params".into())
    );
    assert_eq!(written(&mut pty), "");
}

#[test]
fn only_the_users_own_clients_can_send_a_failure_back() {
    let denied = public_denial(&Request {
        id: "req".into(),
        method: Method::VerifySendBack(VerifySendBackParams {
            verify_id: "v_1".into(),
            pane_id: "p_1".into(),
            note: None,
            allow_off_host: false,
        }),
    });

    assert!(denied.unwrap().contains("verify_send_back_in_tui"));
}

#[tokio::test]
async fn a_cancelled_run_after_an_answer_does_not_start_again() {
    let mut fixture = fixture(&check("test", "test ! -e slow || sleep 300; exit 1"));
    let pane = fixture.agent_pane();
    let _pty = fixture.with_agent(pane, false);
    let run = fixture.run_allowed();
    let task = fixture.send_back(&run, "", false).unwrap();
    fixture.agent_becomes(AgentState::Working);
    fixture.write("slow", "");
    fixture.agent_becomes(AgentState::Idle);
    assert_eq!(fixture.task_state(&task), TaskState::Completed);
    fixture
        .app
        .start_due_checks(Instant::now() + auto::QUIET * 2);
    let again = fixture.drain_until(|fixture| {
        let table = &fixture.app.verify.table;
        let last = table.iter().last()?;
        (table.iter().count() == 2).then(|| last.id.public())
    });
    let target = VerifyTarget {
        verify_id: again.clone(),
    };
    fixture.call(Method::VerifyCancel(target)).unwrap();
    fixture.settled(&again);

    fixture.agent_stops();

    assert_eq!(fixture.runs(), 2);
}
