use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use super::*;
use crate::api::schema::{
    EmptyParams, ErrorResponse, SuccessResponse, VerifyInfo, VerifyRunParams,
};
use crate::app::AppPolicy;
use crate::config::Config;
use crate::workspace::Workspace;

struct Fixture {
    app: App,
    pane: String,
    repo: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.repo);
    }
}

/// A pane in a repository whose checks are `checks`.
fn fixture(checks: &str) -> Fixture {
    let repo = std::env::temp_dir().join(format!(
        "herdr-api-verify-{}",
        crate::tasks::unguessable_name()
    ));
    std::fs::create_dir_all(repo.join(".herdr")).unwrap();
    let repo = std::fs::canonicalize(repo).unwrap();
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        &Config::default(),
        AppPolicy::TEST,
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    app.state.default_shell = "sh".into();
    app.state.workspaces = vec![Workspace::test_new("agent")];
    app.state.ensure_test_terminals();
    app.state.active = Some(0);
    let pane_id = app.state.workspaces[0].tabs[0].root_pane;
    let terminal = app.state.workspaces[0].tabs[0].panes[&pane_id]
        .attached_terminal_id
        .clone();
    app.state.terminals.get_mut(&terminal).unwrap().cwd = repo.clone();
    let pane = app.public_pane_id(0, pane_id).unwrap();
    let fixture = Fixture { app, pane, repo };
    fixture.git(&["init", "--quiet", "--initial-branch=main"]);
    fixture.write("file.txt", "one\n");
    fixture.define(checks);
    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "--quiet", "--message", "start"]);
    fixture
}

fn check(name: &str, run: &str) -> String {
    format!("[[check]]\nname = \"{name}\"\nrun = \"{run}\"\n")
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

    fn define(&self, checks: &str) {
        self.write(".herdr/verify.toml", checks);
    }

    /// Lets the workers report back, as the app loop would, until `done`.
    fn drain_until<T>(&mut self, mut done: impl FnMut(&mut Self) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            self.app.drain_all_internal_events();
            if let Some(value) = done(self) {
                return value;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn run(&mut self) -> Result<VerifyInfo, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let request = Request {
            id: "req".into(),
            method: Method::VerifyRun(VerifyRunParams {
                pane_id: Some(self.pane.clone()),
                task_id: None,
            }),
        };
        assert!(self
            .app
            .handle_deferred_verify_api_request(request, tx, false));
        let response = self.drain_until(|_| rx.try_recv().ok());
        info(&response)
    }

    fn call(&mut self, method: Method) -> Result<VerifyInfo, String> {
        let response = self.app.handle_api_request(Request {
            id: "req".into(),
            method,
        });
        info(&response)
    }

    fn allow(&mut self, run: &VerifyInfo) -> Result<VerifyInfo, String> {
        self.call(Method::VerifyAllow(VerifyAllowParams {
            verify_id: run.verify_id.clone(),
            definition: run.definition.clone(),
        }))
    }

    fn get(&mut self, id: &str) -> VerifyInfo {
        self.call(Method::VerifyGet(VerifyTarget {
            verify_id: id.into(),
        }))
        .unwrap()
    }

    /// The run once it left the state `running`.
    fn settled(&mut self, id: &str) -> VerifyInfo {
        self.drain_until(|fixture| {
            let run = fixture.get(id);
            (run.state != VerifyState::Running).then_some(run)
        })
    }

    fn run_allowed(&mut self) -> VerifyInfo {
        let run = self.run().unwrap();
        self.allow(&run).unwrap();
        self.settled(&run.verify_id)
    }
}

fn info(response: &str) -> Result<VerifyInfo, String> {
    match serde_json::from_str::<SuccessResponse>(response) {
        Ok(success) => match success.result {
            ResponseResult::Verify { verify } => Ok(verify),
            other => panic!("expected a run: {other:?}"),
        },
        Err(_) => {
            let error: ErrorResponse = serde_json::from_str(response).unwrap();
            Err(error.error.code)
        }
    }
}

#[tokio::test]
async fn a_repository_without_checks_starts_no_run() {
    let mut fixture = fixture(&check("test", "true"));
    std::fs::remove_file(fixture.repo.join(".herdr/verify.toml")).unwrap();

    assert_eq!(fixture.run(), Err("verify_not_defined".into()));
}

#[tokio::test]
async fn nothing_runs_until_the_user_allows_it() {
    let mut fixture = fixture(&check("test", "touch ran"));

    let run = fixture.run().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    fixture.app.drain_all_internal_events();

    assert_eq!(run.state, VerifyState::Waiting);
    assert!(!fixture.repo.join("ran").exists());
    assert_eq!(fixture.get(&run.verify_id).state, VerifyState::Waiting);
}

#[tokio::test]
async fn allowed_checks_that_exit_with_zero_pass() {
    let mut fixture = fixture(&check("test", "cat file.txt"));

    let run = fixture.run_allowed();

    assert_eq!(run.state, VerifyState::Passed, "{:?}", run.reason);
    assert_eq!(run.checks[0].exit_code, Some(0));
    assert_eq!(run.checks[0].output.as_deref(), Some("one\n"));
    assert!(run.tree.is_some());
    assert_eq!(run.pane_id, Some(fixture.pane.clone()));
}

#[tokio::test]
async fn the_checks_after_a_failed_one_do_not_run() {
    let mut fixture = fixture(&(check("test", "exit 3") + &check("lint", "touch ran")));

    let run = fixture.run_allowed();

    assert_eq!(run.state, VerifyState::Failed);
    assert_eq!(run.checks[0].exit_code, Some(3));
    assert_eq!(run.checks[1].exit_code, None);
    assert!(!fixture.repo.join("ran").exists());
}

#[tokio::test]
async fn a_check_that_changes_files_does_not_pass() {
    let mut fixture = fixture(&check("fix", "echo two >> file.txt"));

    let run = fixture.run_allowed();

    assert_eq!(run.state, VerifyState::Changed);
    assert!(run.reason.unwrap().contains("file.txt"));
}

#[tokio::test]
async fn a_second_run_of_the_same_checks_needs_no_answer() {
    let mut fixture = fixture(&check("test", "true"));
    fixture.run_allowed();

    let run = fixture.run().unwrap();

    assert_eq!(run.state, VerifyState::Running);
    assert_eq!(fixture.settled(&run.verify_id).state, VerifyState::Passed);
}

#[tokio::test]
async fn checks_that_change_while_the_user_reads_them_wait_again() {
    let mut fixture = fixture(&check("test", "true"));
    let run = fixture.run().unwrap();
    fixture.define(&check("test", "touch ran"));

    fixture.allow(&run).unwrap();
    let run = fixture.settled(&run.verify_id);

    assert_eq!(run.state, VerifyState::Waiting);
    assert_eq!(run.checks[0].run, "touch ran");
    assert!(run.checks[0].changed);
    assert!(!fixture.repo.join("ran").exists());
}

#[tokio::test]
async fn a_cancelled_run_stops_while_it_waits_or_runs() {
    let mut fixture = fixture(&check("test", "sleep 300"));
    let cancel = |fixture: &mut Fixture, id: &str| {
        fixture
            .call(Method::VerifyCancel(VerifyTarget {
                verify_id: id.into(),
            }))
            .unwrap()
    };

    let waiting = fixture.run().unwrap();
    assert_eq!(
        cancel(&mut fixture, &waiting.verify_id).state,
        VerifyState::Stopped
    );

    let running = fixture.run().unwrap();
    fixture.allow(&running).unwrap();
    cancel(&mut fixture, &running.verify_id);

    let run = fixture.settled(&running.verify_id);
    assert_eq!(run.state, VerifyState::Stopped);
    assert_eq!(run.reason.as_deref(), Some("cancelled"));
}

#[tokio::test]
async fn a_list_names_every_run() {
    let mut fixture = fixture(&check("test", "echo out"));
    fixture.run_allowed();

    let response = fixture.app.handle_api_request(Request {
        id: "req".into(),
        method: Method::VerifyList(EmptyParams {}),
    });

    let success: SuccessResponse = serde_json::from_str(&response).unwrap();
    let ResponseResult::VerifyList { verify } = success.result else {
        panic!("expected runs: {response}");
    };
    assert_eq!(verify.len(), 1);
    assert_eq!(verify[0].checks[0].output, None);
}

#[tokio::test]
async fn the_user_hears_of_a_run_that_waits_and_how_it_ended() {
    let mut fixture = fixture(&check("test", "exit 3"));

    fixture.run_allowed();

    let notices = std::mem::take(&mut fixture.app.verify.notices);
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert!(notices[0].asks);
    assert_eq!(notices[0].title, "checks wait for you");
    assert_eq!(notices[1].title, "checks failed");
    assert!(notices[1].body.ends_with("test exited with 3"));
    assert_eq!(notices[1].pane_id, Some(fixture.pane.clone()));
}

#[tokio::test]
async fn a_large_new_file_counts_as_a_change_and_an_old_one_is_named() {
    let mut fixture = fixture(&check("make", "head -c 9000000 /dev/zero > big.bin"));

    let first = fixture.run_allowed();
    assert_eq!(first.state, VerifyState::Changed);
    assert!(first.reason.unwrap().contains("big.bin"));

    let run = fixture.run().unwrap();
    let second = fixture.settled(&run.verify_id);
    assert_eq!(second.state, VerifyState::Passed);
    assert!(second.reason.unwrap().contains("big.bin"));
    let notices = std::mem::take(&mut fixture.app.verify.notices);
    assert!(notices.last().unwrap().body.contains("big.bin"));
}

#[tokio::test]
async fn a_run_does_not_pass_when_the_files_left_out_do_not_fit_the_list() {
    let mut fixture = fixture(&check("test", "true"));
    for index in 0..=crate::changes::MAX_NOT_COMPARED {
        let file = std::fs::File::create(fixture.repo.join(format!("big{index}"))).unwrap();
        file.set_len(9_000_000).unwrap();
    }

    let run = fixture.run_allowed();

    assert_eq!(run.state, VerifyState::Stopped, "{:?}", run.reason);
    assert!(run.reason.unwrap().contains("too many files"));
}

#[tokio::test]
async fn a_run_cancelled_at_the_last_moment_does_not_pass() {
    let mut fixture = fixture(&check("test", "sleep 300"));
    let run = fixture.run().unwrap();
    fixture.allow(&run).unwrap();
    fixture
        .call(Method::VerifyCancel(VerifyTarget {
            verify_id: run.verify_id.clone(),
        }))
        .unwrap();

    fixture.app.handle_verify_event(VerifyEvent::Ended {
        id: VerifyId::parse(&run.verify_id).unwrap(),
        ending: Ending {
            state: VerifyState::Passed,
            tree: None,
            reason: None,
        },
    });

    assert_eq!(fixture.get(&run.verify_id).state, VerifyState::Stopped);
}
