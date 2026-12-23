use std::time::{Duration, Instant};

use bytes::Bytes;

use crate::api::schema::{
    AssumptionReply, AssumptionVerdict, AssumptionsAnswer, AssumptionsAskParams, AssumptionsInfo,
    AssumptionsReplyParams, AssumptionsState, AssumptionsTarget, EmptyParams, ErrorResponse,
    Method, PluginViewContent, PluginViewReadParams, Request, ResponseResult, SuccessResponse,
    TaskPurpose, TaskSubmitParams, TaskTarget,
};
use crate::app::App;
use crate::config::Config;
use crate::detect::{Agent, AgentState};
use crate::events::AppEvent;
use crate::workspace::Workspace;

const ANSWER: &str = "Decided: A\nBasis: b\nIf wrong: c\n\nDecided: B\nBasis: b\nIf wrong: c\n";

struct Fixture {
    app: App,
    pane_id: crate::layout::PaneId,
    pane: String,
    pty: tokio::sync::mpsc::Receiver<Bytes>,
}

fn fixture(state: AgentState, in_ssh: bool) -> Fixture {
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        &Config::default(),
        crate::app::AppPolicy::TEST,
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    app.state.workspaces = vec![Workspace::test_new("agent")];
    app.state.ensure_test_terminals();
    app.state.active = Some(0);
    app.state.selected = 0;
    let pane_id = app.state.workspaces[0].tabs[0].root_pane;
    let terminal = app.state.terminal_id_for_pane(0, pane_id).unwrap();
    app.state
        .terminals
        .get_mut(&terminal)
        .unwrap()
        .set_detected_state(Some(Agent::Claude), state);
    let (mut runtime, pty) =
        crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(80, 24, 0, b"", 8);
    runtime.test_set_in_ssh(in_ssh);
    app.state.insert_test_runtime(pane_id, runtime);
    let pane = app.public_pane_id(0, pane_id).unwrap();
    Fixture {
        app,
        pane_id,
        pane,
        pty,
    }
}

impl Fixture {
    fn call(&mut self, method: Method) -> Result<ResponseResult, ErrorResponse> {
        let response = self.app.handle_api_request(Request {
            id: "req".into(),
            method,
        });
        match serde_json::from_str::<SuccessResponse>(&response) {
            Ok(success) => Ok(success.result),
            Err(_) => Err(serde_json::from_str(&response).expect("a response")),
        }
    }

    fn ask_with(&mut self, allow_off_host: bool) -> Result<AssumptionsInfo, String> {
        match self.call(Method::AssumptionsAsk(AssumptionsAskParams {
            pane_id: self.pane.clone(),
            allow_off_host,
        })) {
            Ok(ResponseResult::Assumptions { assumptions }) => Ok(assumptions),
            Ok(other) => panic!("unexpected {other:?}"),
            Err(error) => Err(error.error.code),
        }
    }

    fn ask(&mut self) -> AssumptionsInfo {
        self.ask_with(false).expect("asked")
    }

    fn list(&mut self) -> Vec<AssumptionsInfo> {
        match self.call(Method::AssumptionsList(EmptyParams::default())) {
            Ok(ResponseResult::AssumptionsList { assumptions }) => assumptions,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn state(&mut self) -> AssumptionsState {
        match &self.list()[..] {
            [only] => only.state,
            other => panic!("expected one question: {other:?}"),
        }
    }

    fn get(&mut self, task_id: &str) -> AssumptionsAnswer {
        match self.call(Method::AssumptionsGet(AssumptionsTarget {
            task_id: task_id.into(),
        })) {
            Ok(ResponseResult::AssumptionsAnswer { answer }) => answer,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn reply(
        &mut self,
        task_id: &str,
        replies: Vec<AssumptionReply>,
    ) -> Result<AssumptionsInfo, String> {
        match self.call(Method::AssumptionsReply(AssumptionsReplyParams {
            task_id: task_id.into(),
            replies,
            allow_off_host: false,
        })) {
            Ok(ResponseResult::Assumptions { assumptions }) => Ok(assumptions),
            Ok(other) => panic!("unexpected {other:?}"),
            Err(error) => Err(error.error.code),
        }
    }

    fn agent_becomes(&mut self, state: AgentState) {
        self.app.handle_internal_event(AppEvent::StateChanged {
            pane_id: self.pane_id,
            agent: Some(Agent::Claude),
            state,
            visible_blocker: state == AgentState::Blocked,
            visible_working: state == AgentState::Working,
            process_exited: false,
            observed_at: Instant::now(),
        });
    }

    fn session(&mut self, value: &str) {
        let terminal = self
            .app
            .state
            .terminal_id_for_pane(0, self.pane_id)
            .unwrap();
        self.app
            .state
            .terminals
            .get_mut(&terminal)
            .unwrap()
            .hook_authority = Some(crate::terminal::state::HookAuthority {
            source: "herdr:claude".into(),
            agent_label: "claude".into(),
            state: AgentState::Idle,
            message: None,
            session_ref: crate::agent_resume::AgentSessionRef::id(value),
            reported_at: Instant::now(),
        });
    }

    fn result_path(&mut self, task_id: &str) -> String {
        match self.call(Method::TaskGet(TaskTarget {
            task_id: task_id.into(),
        })) {
            Ok(ResponseResult::TaskInfo { task }) => task.result_path.expect("a result file"),
            other => panic!("unexpected {other:?}"),
        }
    }

    /// The agent works, writes `text` to its result file if there is one, and
    /// stops; then the copy of the file lands.
    fn answers(&mut self, task_id: &str, text: Option<&str>) {
        self.agent_becomes(AgentState::Working);
        if let Some(text) = text {
            std::fs::write(self.result_path(task_id), text).expect("result file");
        }
        self.agent_becomes(AgentState::Idle);
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.state() == AssumptionsState::Asking {
            assert!(Instant::now() < deadline, "the answer was never read");
            self.app.drain_all_internal_events();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn shows(&mut self, text: &str) {
        self.app
            .state
            .runtime_for_pane_in_workspace(&self.app.terminal_runtimes, 0, self.pane_id)
            .unwrap()
            .test_process_pty_bytes(text.replace('\n', "\r\n").as_bytes());
    }

    fn typed(&mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut written = Vec::new();
        while Instant::now() < deadline && !written.ends_with(b"\r") {
            while let Ok(bytes) = self.pty.try_recv() {
                written.extend_from_slice(&bytes);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        String::from_utf8_lossy(&written).into_owned()
    }

    /// The ids of the cards on the agent board.
    fn cards(&mut self) -> Vec<String> {
        let view = self.call(Method::PluginViewRead(PluginViewReadParams {
            view: "herdr.board".into(),
            since_revision: None,
        }));
        let Ok(ResponseResult::PluginView { view }) = view else {
            panic!("unexpected {view:?}");
        };
        let Some(PluginViewContent::Board { columns }) = view.content else {
            panic!("not a board");
        };
        columns
            .iter()
            .flat_map(|column| column.items.iter().map(|item| item.id.clone()))
            .collect()
    }

    fn protect(&mut self) {
        let terminal = self
            .app
            .state
            .terminal_id_for_pane(0, self.pane_id)
            .unwrap();
        self.app.state.terminals.get_mut(&terminal).unwrap().ssh =
            crate::ssh_host::SshLaunch::new("noref_prod".into(), None);
    }
}

fn right() -> AssumptionReply {
    AssumptionReply {
        verdict: Some(AssumptionVerdict::Right),
        text: None,
    }
}

fn text(text: &str) -> AssumptionReply {
    AssumptionReply {
        verdict: None,
        text: Some(text.into()),
    }
}

#[tokio::test]
async fn an_agent_is_asked_answers_and_gets_the_replies() {
    let mut fixture = fixture(AgentState::Idle, false);

    let asked = fixture.ask();
    assert_eq!(asked.state, AssumptionsState::Asking);
    assert!(fixture.typed().contains("Pause the work here."));
    fixture.answers(&asked.task_id, Some(ANSWER));

    let listed = fixture.list().remove(0);
    assert_eq!((listed.state, listed.count), (AssumptionsState::Ready, 2));
    assert_eq!(listed.pane_id, fixture.pane);
    let answer = fixture.get(&asked.task_id);
    assert_eq!(answer.items[1].decided, "B");
    assert_eq!(answer.text, None);

    let replied = fixture
        .reply(&asked.task_id, vec![right(), text("three")])
        .unwrap();
    assert_eq!(replied.state, AssumptionsState::Answered);
    let typed = fixture.typed();
    assert!(typed.contains("Answer: right"), "{typed}");
    assert!(typed.contains("Answer: three"), "{typed}");
    assert_eq!(
        fixture
            .reply(&asked.task_id, vec![right(), right()])
            .unwrap_err(),
        "assumptions_answered"
    );
}

#[tokio::test]
async fn asking_a_working_agent_waits_and_asking_twice_asks_once() {
    let mut fixture = fixture(AgentState::Working, false);

    let first = fixture.ask();
    let second = fixture.ask();

    assert_eq!(first.task_id, second.task_id);
    assert_eq!(first.state, AssumptionsState::Asking);
    assert!(fixture.pty.try_recv().is_err(), "nothing is typed yet");
}

#[tokio::test]
async fn an_agent_that_asks_its_user_for_permission_shows_it() {
    let mut fixture = fixture(AgentState::Idle, false);
    fixture.ask();

    fixture.agent_becomes(AgentState::Blocked);
    assert_eq!(fixture.state(), AssumptionsState::NeedsInput);

    fixture.agent_becomes(AgentState::Working);
    assert_eq!(fixture.state(), AssumptionsState::Asking);
}

#[tokio::test]
async fn an_answer_in_no_known_form_is_kept_as_written() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();

    fixture.answers(&asked.task_id, Some("該当なし。\n"));

    let answer = fixture.get(&asked.task_id);
    assert_eq!(answer.info.state, AssumptionsState::Ready);
    assert_eq!(answer.info.count, 0);
    assert_eq!(answer.text.as_deref(), Some("該当なし。"));
}

#[tokio::test]
async fn an_answer_only_on_the_screen_is_read_from_below_its_question() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();
    let path = fixture.result_path(&asked.task_id);
    fixture.shows(&format!("Decided: old\n\n> write to {}\n{ANSWER}", path));

    fixture.answers(&asked.task_id, None);

    let items = fixture.get(&asked.task_id).items;
    assert_eq!(
        items.iter().map(|it| &it.decided[..]).collect::<Vec<_>>(),
        ["A", "B"]
    );
}

#[tokio::test]
async fn an_earlier_answer_on_the_screen_is_not_the_new_one() {
    let mut fixture = fixture(AgentState::Idle, false);
    fixture.shows(ANSWER);
    let asked = fixture.ask();

    fixture.answers(&asked.task_id, None);

    assert_eq!(fixture.state(), AssumptionsState::Failed);
}

#[tokio::test]
async fn an_agent_that_writes_nothing_failed_and_can_be_asked_again() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();

    fixture.answers(&asked.task_id, None);

    let listed = fixture.list().remove(0);
    assert_eq!(listed.state, AssumptionsState::Failed);
    assert!(listed.reason.is_some());
    assert_ne!(fixture.ask().task_id, asked.task_id);
}

#[tokio::test]
async fn replies_that_never_reached_the_agent_can_be_sent_again() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();
    fixture.answers(&asked.task_id, Some(ANSWER));
    fixture
        .reply(&asked.task_id, vec![right(), right()])
        .unwrap();

    fixture
        .app
        .expire_due_tasks(Instant::now() + Duration::from_secs(60));

    assert_eq!(fixture.state(), AssumptionsState::Ready);
    assert!(fixture
        .reply(&asked.task_id, vec![right(), right()])
        .is_ok());
}

#[tokio::test]
async fn an_off_host_agent_is_asked_only_once_the_user_allows_it() {
    let mut fixture = fixture(AgentState::Idle, true);

    assert_eq!(
        fixture.ask_with(false).unwrap_err(),
        "agent_off_host_undeclared"
    );
    assert!(fixture.pty.try_recv().is_err());

    let first = fixture.ask_with(true).expect("allowed");
    assert!(fixture.typed().contains("Pause the work here."));
    fixture.agent_becomes(AgentState::Working);
    fixture.agent_becomes(AgentState::Idle);

    let second = fixture.ask_with(false).expect("allowed before");
    assert_ne!(second.task_id, first.task_id);
}

#[tokio::test]
async fn allowing_the_question_lets_no_other_message_reach_the_agent() {
    let mut fixture = fixture(AgentState::Idle, true);
    fixture.ask_with(true).expect("allowed");

    let refused = fixture.call(Method::TaskSubmit(TaskSubmitParams {
        target: fixture.pane.clone(),
        text: "do something else".into(),
        key: None,
        result_file: false,
        requested_by: None,
    }));

    assert_eq!(refused.unwrap_err().error.code, "agent_off_host_undeclared");
}

#[tokio::test]
async fn a_question_waits_for_the_user_when_its_agent_blocks_before_it_was_sent() {
    let mut fixture = fixture(AgentState::Working, false);
    fixture.ask();
    assert_eq!(fixture.state(), AssumptionsState::Asking);

    fixture.agent_becomes(AgentState::Blocked);

    assert_eq!(fixture.state(), AssumptionsState::NeedsInput);
}

#[tokio::test]
async fn replies_the_agent_took_stay_sent_when_it_ends_or_the_server_restarts() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();
    fixture.answers(&asked.task_id, Some(ANSWER));
    fixture
        .reply(&asked.task_id, vec![right(), right()])
        .unwrap();
    fixture.agent_becomes(AgentState::Working);

    let terminal = fixture
        .app
        .state
        .terminal_id_for_pane(0, fixture.pane_id)
        .unwrap();
    fixture.app.end_tasks_for_terminal(&terminal, "agent ended");

    assert_eq!(fixture.state(), AssumptionsState::Answered);
}

#[tokio::test]
async fn another_agent_in_the_pane_gets_neither_the_answer_nor_the_replies() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();
    fixture.answers(&asked.task_id, Some(ANSWER));
    let terminal = fixture
        .app
        .state
        .terminal_id_for_pane(0, fixture.pane_id)
        .unwrap();
    fixture
        .app
        .state
        .terminals
        .get_mut(&terminal)
        .unwrap()
        .set_detected_state(Some(Agent::Codex), AgentState::Idle);

    assert_eq!(fixture.list(), []);
    assert_eq!(
        fixture
            .reply(&asked.task_id, vec![right(), right()])
            .unwrap_err(),
        "assumptions_not_found"
    );
}

#[tokio::test]
async fn an_agent_on_a_protected_host_is_not_asked() {
    let mut fixture = fixture(AgentState::Idle, true);
    fixture.protect();

    assert_eq!(fixture.ask_with(true).unwrap_err(), "protected_host");
    assert!(fixture.pty.try_recv().is_err());
}

#[tokio::test]
async fn the_board_keeps_the_agents_card_while_it_is_asked_and_told() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();
    fixture.agent_becomes(AgentState::Working);
    assert_eq!(fixture.cards(), [fixture.pane.clone()]);

    fixture.answers(&asked.task_id, Some(ANSWER));
    fixture
        .reply(&asked.task_id, vec![right(), right()])
        .unwrap();
    fixture.agent_becomes(AgentState::Working);

    assert_eq!(fixture.cards(), [fixture.pane.clone()]);
}

#[tokio::test]
async fn the_question_is_marked_in_the_task_list_and_survives_a_restart() {
    let mut fixture = fixture(AgentState::Idle, false);
    let asked = fixture.ask();
    fixture.answers(&asked.task_id, Some(ANSWER));
    let Ok(ResponseResult::TaskInfo { task }) = fixture.call(Method::TaskGet(TaskTarget {
        task_id: asked.task_id.clone(),
    })) else {
        panic!("no task");
    };
    assert_eq!(task.purpose, Some(TaskPurpose::Assumptions));

    let file = serde_json::to_string(&fixture.app.state.tasks.to_file()).unwrap();
    fixture.app.state.tasks = crate::tasks::TaskTable::from_file(
        serde_json::from_str(&file).unwrap(),
        crate::tasks::Now {
            at: Instant::now(),
            unix_ms: 0,
        },
        crate::tasks::record::Unfinished::Lose,
    );

    assert_eq!(fixture.get(&asked.task_id).items.len(), 2);
}

#[tokio::test]
async fn a_new_session_reported_by_a_hook_ends_the_question() {
    let mut fixture = fixture(AgentState::Idle, false);
    fixture.session("first");
    let asked = fixture.ask();
    assert_eq!(fixture.list().len(), 1);

    fixture.session("second");

    assert_eq!(fixture.list(), []);
    assert_ne!(fixture.ask().task_id, asked.task_id);
}

#[tokio::test]
async fn a_waiting_question_is_not_sent_to_a_session_that_came_later() {
    let mut fixture = fixture(AgentState::Working, false);
    fixture.session("first");
    let asked = fixture.ask();
    fixture.session("second");

    fixture.agent_becomes(AgentState::Idle);

    assert!(fixture.pty.try_recv().is_err());
    let Ok(ResponseResult::TaskInfo { task }) = fixture.call(Method::TaskGet(TaskTarget {
        task_id: asked.task_id,
    })) else {
        panic!("no task");
    };
    assert_eq!(task.state, crate::api::schema::TaskState::Lost);
}
