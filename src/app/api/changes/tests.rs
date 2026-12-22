use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use super::*;
use crate::api::schema::{
    ChangesDiffParams, ChangesListParams, ChangesSince, ErrorResponse, SuccessResponse,
    TaskSubmitParams,
};
use crate::app::AppPolicy;
use crate::config::Config;
use crate::detect::{Agent, AgentState};
use crate::workspace::Workspace;

struct Fixture {
    app: App,
    pane_id: PaneId,
    repo: PathBuf,
    _pty: tokio::sync::mpsc::Receiver<bytes::Bytes>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.repo);
    }
}

/// An idle agent in a pane whose directory is a repository with one commit.
fn fixture() -> Fixture {
    let repo = std::env::temp_dir().join(format!(
        "herdr-api-changes-{}",
        crate::tasks::unguessable_name()
    ));
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(repo).unwrap();
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        &Config::default(),
        AppPolicy {
            record_task_bases: true,
            ..AppPolicy::TEST
        },
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    app.state.workspaces = vec![Workspace::test_new("agent")];
    app.state.ensure_test_terminals();
    app.state.active = Some(0);
    let pane_id = app.state.workspaces[0].tabs[0].root_pane;
    let terminal = app.state.workspaces[0].tabs[0].panes[&pane_id]
        .attached_terminal_id
        .clone();
    let state = app.state.terminals.get_mut(&terminal).unwrap();
    state.set_agent_name("reviewer".into());
    state.set_detected_state(Some(Agent::OpenCode), AgentState::Idle);
    state.cwd = repo.clone();
    let (runtime, pty) =
        crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(80, 24, 0, b"", 8);
    app.state.insert_test_runtime(pane_id, runtime);
    let fixture = Fixture {
        app,
        pane_id,
        repo,
        _pty: pty,
    };
    fixture.git(&["init", "--quiet", "--initial-branch=main"]);
    fixture.write("file.txt", "one\n");
    fixture.commit();
    fixture
}

impl Fixture {
    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(&self.repo)
            .args([
                "-c",
                "user.email=herdr@example.invalid",
                "-c",
                "user.name=Herdr Test",
                "-c",
                "core.hooksPath=no-hooks",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.repo.join(name), text).unwrap();
    }

    fn commit(&self) {
        self.git(&["add", "--all"]);
        self.git(&["commit", "--quiet", "--message", "change"]);
    }

    fn submit(&mut self, text: &str) -> String {
        let response = self.app.handle_task_submit(
            "req".into(),
            TaskSubmitParams {
                target: "reviewer".into(),
                text: text.into(),
                key: None,
                result_file: false,
                requested_by: None,
            },
        );
        let success: SuccessResponse =
            serde_json::from_str(&response).unwrap_or_else(|_| panic!("{response}"));
        match success.result {
            ResponseResult::TaskInfo { task } => task.task_id,
            _ => panic!("expected task info: {response}"),
        }
    }

    fn base(&self, task: &str) -> Option<TaskBase> {
        self.app
            .state
            .tasks
            .get(TaskId::parse(task).unwrap())
            .unwrap()
            .base
            .clone()
    }

    /// Lets the worker report back, as the app loop would.
    fn wait_for_base(&mut self, task: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.base(task) == Some(TaskBase::Pending) {
            assert!(Instant::now() < deadline, "no snapshot of {task}");
            std::thread::sleep(Duration::from_millis(10));
            self.app.drain_all_internal_events();
        }
    }

    fn send(&mut self, method: Method) -> Result<ResponseResult, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let request = Request {
            id: "req".into(),
            method,
        };
        assert!(self.app.handle_deferred_changes_api_request(request, tx));
        let response = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        match serde_json::from_str::<SuccessResponse>(&response) {
            Ok(success) => Ok(success.result),
            Err(_) => {
                let error: ErrorResponse = serde_json::from_str(&response).unwrap();
                Err(error.error.code)
            }
        }
    }

    fn list(&mut self, params: ChangesListParams) -> Result<ChangeSet, String> {
        self.send(Method::ChangesList(params))
            .map(|result| match result {
                ResponseResult::ChangesList { changes } => changes,
                other => panic!("expected changes: {other:?}"),
            })
    }

    fn list_task(&mut self, task: &str) -> Result<ChangeSet, String> {
        self.list(ChangesListParams {
            task_id: Some(task.into()),
            ..Default::default()
        })
    }

    fn public_pane(&self) -> String {
        self.app.public_pane_id(0, self.pane_id).unwrap()
    }
}

#[tokio::test]
async fn a_task_lists_only_what_changed_after_it_was_sent() {
    let mut fixture = fixture();
    fixture.write("mine.txt", "before\n");
    let task = fixture.submit("work");
    fixture.wait_for_base(&task);
    fixture.write("file.txt", "one\ntwo\n");
    fixture.commit();

    let changes = fixture.list_task(&task).unwrap();

    assert_eq!(changes.since, ChangesSince::TaskStart);
    assert_eq!(changes.since_reason, None);
    assert_eq!(changes.location.id, "local");
    assert_eq!(changes.files.len(), 1);
    assert_eq!(changes.files[0].path, "file.txt");
    let diff = fixture.send(Method::ChangesDiff(ChangesDiffParams {
        task_id: Some(task),
        base: changes.base,
        now: changes.now,
        path: "file.txt".into(),
        ..Default::default()
    }));
    let Ok(ResponseResult::ChangesDiff { diff, .. }) = diff else {
        panic!("expected a diff: {diff:?}");
    };
    assert!(diff.contains("+two"), "{diff}");
}

#[tokio::test]
async fn a_task_whose_start_was_not_recorded_says_why_and_lists_the_branch() {
    let mut fixture = fixture();
    let task = fixture.submit("work");
    fixture.wait_for_base(&task);
    fixture
        .app
        .keep_task_base(TaskId::parse(&task).unwrap(), Err("too slow".into()));
    fixture.write("new.txt", "x\n");

    let changes = fixture.list_task(&task).unwrap();

    assert_eq!(changes.since, ChangesSince::Head);
    assert_eq!(changes.since_reason.as_deref(), Some("too slow"));
    assert_eq!(changes.files.len(), 1);
}

#[tokio::test]
async fn a_pane_lists_changes_without_a_task() {
    let mut fixture = fixture();
    fixture.write("new.txt", "x\n");

    let changes = fixture
        .list(ChangesListParams {
            pane_id: Some(fixture.public_pane()),
            ..Default::default()
        })
        .unwrap();

    assert_eq!(changes.since, ChangesSince::Head);
    assert_eq!(changes.since_reason, None);
    assert_eq!(changes.files.len(), 1);
}

#[tokio::test]
async fn a_queued_task_has_no_changes_yet() {
    let mut fixture = fixture();
    fixture.submit("first");
    let queued = fixture.submit("second");

    assert_eq!(fixture.base(&queued), None);
    assert_eq!(fixture.list_task(&queued).unwrap_err(), "task_not_sent");
}

#[tokio::test]
async fn a_request_must_name_one_known_subject() {
    let mut fixture = fixture();
    let both = ChangesListParams {
        task_id: Some("t_1".into()),
        pane_id: Some(fixture.public_pane()),
        ..Default::default()
    };

    assert_eq!(fixture.list(both).unwrap_err(), "invalid_params");
    assert_eq!(
        fixture.list(ChangesListParams::default()).unwrap_err(),
        "invalid_params"
    );
    assert_eq!(fixture.list_task("t_99").unwrap_err(), "task_not_found");
}
