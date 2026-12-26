mod standing;

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use super::*;
use crate::api::schema::{
    EmptyParams, ErrorResponse, SuccessResponse, VerifyInfo, VerifyRunParams, VerifyStanding,
    VerifyStatus, VerifyStatusParams,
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
            guards_changed: false,
            guards_unknown: false,
        },
    });

    assert_eq!(fixture.get(&run.verify_id).state, VerifyState::Stopped);
}

impl Fixture {
    fn status(&mut self) -> Result<VerifyStatus, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let request = Request {
            id: "req".into(),
            method: Method::VerifyStatus(VerifyStatusParams {
                pane_id: Some(self.pane.clone()),
                task_id: None,
            }),
        };
        assert!(self
            .app
            .handle_deferred_verify_api_request(request, tx, false));
        let response = self.drain_until(|_| rx.try_recv().ok());
        match serde_json::from_str::<SuccessResponse>(&response) {
            Ok(success) => match success.result {
                ResponseResult::VerifyStatus { status } => Ok(status),
                other => panic!("expected a status: {other:?}"),
            },
            Err(_) => {
                let error: ErrorResponse = serde_json::from_str(&response).unwrap();
                Err(error.error.code)
            }
        }
    }

    fn set_agent(&mut self, pane: crate::layout::PaneId, state: crate::detect::AgentState) {
        let terminal = self.app.state.workspaces[0].tabs[0].panes[&pane]
            .attached_terminal_id
            .clone();
        self.app.state.terminals.get_mut(&terminal).unwrap().state = state;
        self.app.note_agent_for_checks(0, pane);
    }

    fn agent_pane(&self) -> crate::layout::PaneId {
        self.app.state.workspaces[0].tabs[0].root_pane
    }

    /// The agent works, stops, and stays quiet.
    fn agent_stops(&mut self) {
        let pane = self.agent_pane();
        self.set_agent(pane, crate::detect::AgentState::Working);
        self.set_agent(pane, crate::detect::AgentState::Idle);
        self.look_after_quiet();
    }

    /// Lets the quiet time pass and the look at the files finish.
    fn look_after_quiet(&mut self) {
        self.app
            .start_due_checks(Instant::now() + auto::QUIET + Duration::from_secs(1));
        self.drain_until(|fixture| {
            let auto = &fixture.app.verify.auto;
            (!auto.is_looking()).then_some(())
        });
        self.drain_until(|fixture| {
            fixture
                .app
                .verify
                .table
                .iter()
                .all(|run| run.state != VerifyState::Running)
                .then_some(())
        });
    }

    /// Waits until the look at the files started run number `count` and it ended.
    fn await_runs(&mut self, count: usize) {
        self.drain_until(|fixture| {
            let table = &fixture.app.verify.table;
            (table.iter().count() == count
                && table.iter().all(|run| run.state != VerifyState::Running))
            .then_some(())
        });
    }

    fn runs(&self) -> usize {
        self.app.verify.table.iter().count()
    }
}

#[tokio::test]
async fn a_result_holds_until_a_file_changes_and_again_when_it_is_changed_back() {
    let mut fixture = fixture(&check("test", "true"));
    assert_eq!(fixture.status().unwrap().standing, VerifyStanding::None);
    fixture.run_allowed();
    assert_eq!(fixture.status().unwrap().standing, VerifyStanding::Current);

    fixture.write("file.txt", "two\n");
    let outdated = fixture.status().unwrap();
    fixture.write("file.txt", "one\n");
    let back = fixture.status().unwrap();

    assert_eq!(outdated.standing, VerifyStanding::Outdated);
    assert_eq!(outdated.changed_since, ["file.txt"]);
    assert_eq!(outdated.verify.unwrap().state, VerifyState::Passed);
    assert_eq!(back.standing, VerifyStanding::Current);
    assert!(back.changed_since.is_empty());
}

#[tokio::test]
async fn a_commit_does_not_outdate_a_result() {
    let mut fixture = fixture(&check("test", "true"));
    fixture.write("file.txt", "two\n");
    fixture.run_allowed();

    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "--quiet", "--message", "two"]);

    assert_eq!(fixture.status().unwrap().standing, VerifyStanding::Current);
}

#[tokio::test]
async fn an_ignored_definition_that_changed_outdates_a_result() {
    let mut fixture = fixture(&check("test", "true"));
    fixture.git(&["rm", "--quiet", "--cached", ".herdr/verify.toml"]);
    fixture.write(".gitignore", ".herdr/\n");
    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "--quiet", "--message", "ignore"]);
    fixture.run_allowed();
    assert_eq!(fixture.status().unwrap().standing, VerifyStanding::Current);

    fixture.define(&check("test", "exit 0"));

    let status = fixture.status().unwrap();
    assert_eq!(status.standing, VerifyStanding::Outdated);
    assert_eq!(status.changed_since, [".herdr/verify.toml"]);
}

#[tokio::test]
async fn a_cancelled_run_does_not_replace_the_last_result() {
    let mut fixture = fixture(&check("test", "true"));
    let passed = fixture.run_allowed();
    fixture.define(&check("test", "sleep 300"));
    let waiting = fixture.run().unwrap();
    fixture
        .call(Method::VerifyCancel(VerifyTarget {
            verify_id: waiting.verify_id,
        }))
        .unwrap();
    fixture.define(&check("test", "true"));

    let status = fixture.status().unwrap();

    assert_eq!(status.standing, VerifyStanding::Current);
    assert_eq!(status.verify.unwrap().verify_id, passed.verify_id);
}

#[tokio::test]
async fn a_status_needs_checks_to_talk_about() {
    let mut fixture = fixture(&check("test", "true"));
    std::fs::remove_file(fixture.repo.join(".herdr/verify.toml")).unwrap();

    assert_eq!(fixture.status(), Err("verify_not_defined".into()));
}

#[tokio::test]
async fn a_passed_run_tells_which_guards_changed() {
    let mut fixture = fixture(&format!("guards = [\"rules\"]\n{}", check("test", "true")));
    assert_eq!(fixture.run_allowed().reason, None);
    std::fs::create_dir(fixture.repo.join("rules")).unwrap();
    fixture.write("rules/a", "weaker\n");
    fixture.write("file.txt", "two\n");

    let run = fixture.run().unwrap();
    let run = fixture.settled(&run.verify_id);
    let status = fixture.status().unwrap();

    assert_eq!(run.state, VerifyState::Passed);
    assert_eq!(run.reason.as_deref(), Some("also changed: rules/a"));
    assert_eq!(status.standing, VerifyStanding::Current);
    assert_eq!(status.guards_changed, ["rules/a"]);
}

fn started_site(fixture: &mut Fixture) -> VerifySite {
    let pane = fixture.pane.clone();
    let (_, mut site) = fixture.app.verify_site(None, Some(pane)).unwrap();
    let store = Store::view(crate::tasks::unix_ms());
    let tree = snapshot(&site, &store).unwrap();
    site.start = Some((store, tree));
    site
}

fn guarded_fixture() -> Fixture {
    let fixture = fixture(&format!("guards = [\"rules\"]\n{}", check("test", "true")));
    std::fs::create_dir(fixture.repo.join("rules")).unwrap();
    fixture.write("rules/a", "strict\n");
    fixture.git(&["add", "--all"]);
    fixture.git(&["commit", "--quiet", "--message", "rules"]);
    fixture
}

fn ending(site: &VerifySite) -> Ending {
    let (_, definition) = find(site).unwrap();
    run_checks(site, &definition, &AtomicBool::new(false), |_| {})
}

#[tokio::test]
async fn a_guard_hidden_from_git_leaves_it_unknown_whether_guards_changed() {
    let mut fixture = guarded_fixture();
    let site = started_site(&mut fixture);
    let untouched = ending(&site);
    assert!(!untouched.guards_unknown && !untouched.guards_changed);

    fixture.write("rules/a", "weaker\n");
    fixture.git(&["rm", "--quiet", "--cached", "rules/a"]);
    fixture.write(".gitignore", "rules/\n");

    let hidden = ending(&site);
    assert_eq!(hidden.state, VerifyState::Passed);
    assert!(hidden.guards_unknown);
    assert!(hidden.reason.unwrap().contains("rules/a"));
    let judged = status::judge(&site, &[]).unwrap();
    assert!(judged.guards_truncated);
}

#[tokio::test]
async fn a_file_hidden_from_git_that_is_no_guard_does_not_matter() {
    let mut fixture = guarded_fixture();
    let site = started_site(&mut fixture);
    fixture.git(&["rm", "--quiet", "--cached", "file.txt"]);
    fixture.write(".gitignore", "file.txt\n");

    let run = ending(&site);

    assert_eq!(run.state, VerifyState::Passed);
    assert!(!run.guards_unknown);
    assert!(!status::judge(&site, &[]).unwrap().guards_truncated);
}

#[tokio::test]
async fn a_lost_start_leaves_it_unknown_whether_guards_changed() {
    let mut fixture = guarded_fixture();
    let mut site = started_site(&mut fixture);
    site.start.as_mut().unwrap().1 = "1".repeat(40);

    let run = ending(&site);

    assert_eq!(run.state, VerifyState::Passed);
    assert!(run.guards_unknown);
    assert!(status::judge(&site, &[]).unwrap().guards_truncated);
}

fn auto_checks(run: &str) -> String {
    format!("auto = true\n{}", check("test", run))
}

#[tokio::test]
async fn checks_start_when_an_agent_stops_after_it_changed_files() {
    let mut fixture = fixture(&auto_checks("true"));
    fixture.run_allowed();

    fixture.agent_stops();
    assert_eq!(fixture.runs(), 1, "nothing changed");

    fixture.write("file.txt", "two\n");
    fixture.agent_stops();
    fixture.await_runs(2);
    assert_eq!(fixture.status().unwrap().standing, VerifyStanding::Current);

    fixture.agent_stops();
    assert_eq!(fixture.runs(), 2, "nothing changed since");
}

#[tokio::test]
async fn a_failed_result_is_not_repeated_for_the_same_files() {
    let mut fixture = fixture(&auto_checks("exit 1"));
    fixture.run_allowed();

    fixture.agent_stops();

    assert_eq!(fixture.runs(), 1);
}

#[tokio::test]
async fn checks_that_are_not_allowed_or_not_automatic_do_not_start_by_themselves() {
    let mut fixture = fixture(&auto_checks("true"));
    fixture.write("file.txt", "two\n");
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 0, "never allowed");

    fixture.run_allowed();
    fixture.define(&auto_checks("exit 0"));
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 1, "changed since");

    fixture.define(&check("test", "true"));
    fixture.run_allowed();
    fixture.write("file.txt", "three\n");
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 2, "not automatic");
}

#[tokio::test]
async fn checks_wait_until_no_agent_works_in_the_work_tree() {
    let mut fixture = fixture(&auto_checks("true"));
    let other = fixture.app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
    fixture.app.state.ensure_test_terminals();
    let terminal = fixture.app.state.workspaces[0].tabs[0].panes[&other]
        .attached_terminal_id
        .clone();
    fixture.app.state.terminals.get_mut(&terminal).unwrap().cwd = fixture.repo.join(".herdr");
    fixture.run_allowed();
    fixture.write("file.txt", "two\n");

    fixture.set_agent(other, crate::detect::AgentState::Working);
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 1);

    fixture.set_agent(other, crate::detect::AgentState::Idle);
    fixture.look_after_quiet();

    fixture.await_runs(2);
}

#[tokio::test]
async fn checks_that_waited_for_an_agent_go_on_when_its_tab_is_gone() {
    let mut fixture = fixture(&auto_checks("true"));
    let tab = fixture.app.state.workspaces[0].test_add_tab(Some("other"));
    fixture.app.state.ensure_test_terminals();
    let other = fixture.app.state.workspaces[0].tabs[tab].root_pane;
    let terminal = fixture.app.state.workspaces[0].tabs[tab].panes[&other]
        .attached_terminal_id
        .clone();
    fixture.app.state.terminals.get_mut(&terminal).unwrap().cwd = fixture.repo.clone();
    fixture.run_allowed();
    fixture.write("file.txt", "two\n");
    let working = fixture.app.state.terminals.get_mut(&terminal).unwrap();
    working.state = crate::detect::AgentState::Working;
    fixture.app.note_agent_for_checks(0, other);
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 1);

    fixture.app.state.workspaces[0].tabs.remove(tab);
    fixture.app.state.terminals.remove(&terminal);
    fixture.app.start_due_checks(Instant::now());
    fixture.look_after_quiet();

    fixture.await_runs(2);
}

#[tokio::test]
async fn a_run_that_ended_during_the_look_is_not_repeated() {
    let mut fixture = fixture(&auto_checks("true"));
    fixture.run_allowed();
    fixture.write("file.txt", "two\n");
    let pane = fixture.agent_pane();
    fixture.set_agent(pane, crate::detect::AgentState::Working);
    fixture.set_agent(pane, crate::detect::AgentState::Idle);
    fixture
        .app
        .start_due_checks(Instant::now() + auto::QUIET * 2);
    // The look has its answer, but the app has not read it yet.
    let look = tokio::time::timeout(Duration::from_secs(30), fixture.app.event_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let run = fixture.run().unwrap();
    fixture.settled(&run.verify_id);

    let crate::events::AppEvent::Verify(look) = look else {
        panic!("expected the look: {look:?}");
    };
    fixture.app.handle_verify_event(*look);
    assert_eq!(fixture.runs(), 2);

    fixture.look_after_quiet();
    assert_eq!(fixture.runs(), 2);
}

#[tokio::test]
async fn a_status_tells_when_too_many_files_changed_to_name_every_guard() {
    let mut fixture = fixture(&check("test", "true"));
    std::fs::create_dir(fixture.repo.join("many")).unwrap();
    for index in 0..=crate::changes::MAX_FILES {
        fixture.write(&format!("many/{index}"), "");
    }

    assert!(fixture.status().unwrap().guards_truncated);
}

#[tokio::test]
async fn a_status_tells_when_too_many_files_changed_since_the_run_to_name_them() {
    let mut fixture = fixture(&check("test", "true"));
    fixture.run_allowed();
    assert!(!fixture.status().unwrap().changed_since_truncated);

    std::fs::create_dir(fixture.repo.join("many")).unwrap();
    for index in 0..=crate::changes::MAX_FILES {
        fixture.write(&format!("many/{index}"), "");
    }

    assert!(fixture.status().unwrap().changed_since_truncated);
}

#[tokio::test]
async fn checks_wait_for_a_working_agent_whose_folder_is_not_known() {
    let mut fixture = fixture(&auto_checks("true"));
    let other = fixture.app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
    fixture.app.state.ensure_test_terminals();
    let terminal = fixture.app.state.workspaces[0].tabs[0].panes[&other]
        .attached_terminal_id
        .clone();
    fixture.app.state.terminals.get_mut(&terminal).unwrap().cwd = Default::default();
    fixture.run_allowed();
    fixture.write("file.txt", "two\n");

    fixture.set_agent(other, crate::detect::AgentState::Working);
    fixture.agent_stops();
    assert_eq!(fixture.runs(), 1);

    fixture.set_agent(other, crate::detect::AgentState::Idle);
    fixture.look_after_quiet();

    fixture.await_runs(2);
}

#[tokio::test]
async fn a_working_agent_in_a_container_counts_unless_it_is_known_to_be_elsewhere() {
    let launch = |workdir: Option<&str>| crate::container::ContainerLaunch {
        reference: crate::container::ContainerRef::Name("scratch".into()),
        canonical: "scratch".into(),
        id: "cid".into(),
        workdir: workdir.map(Into::into),
        start_dir: None,
        user: None,
        shell: ContainerShell::BashOrSh,
        ssh: None,
    };
    for (workdir, reported, counts) in [
        (None, None, true),
        (Some("/repo/src"), None, true),
        (Some("/repo"), Some("/other"), false),
        (None, Some("/"), false),
    ] {
        let mut fixture = fixture(&auto_checks("true"));
        let pane = fixture.agent_pane();
        let mut runtime =
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(20, 5, 1000, b"");
        runtime.test_set_in_container(true);
        if let Some(reported) = reported {
            runtime.test_set_reported_cwd(reported.into());
        }
        let terminal = fixture.app.state.workspaces[0]
            .terminal_id(pane)
            .unwrap()
            .clone();
        let terminal = fixture.app.state.terminals.get_mut(&terminal).unwrap();
        terminal.container = Some(launch(workdir));
        terminal.state = crate::detect::AgentState::Working;
        fixture.app.state.insert_test_runtime(pane, runtime);
        let (location, _) = fixture.app.pane_changes_dir(0, pane).unwrap();
        let place = Place {
            location,
            top: "/repo".into(),
            git_dir: "/repo/.git".into(),
        };

        assert_eq!(
            fixture.app.agent_works_in(&place),
            counts,
            "workdir {workdir:?}, reported {reported:?}"
        );
    }
}
