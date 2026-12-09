use crate::api::schema::{
    AgentReportUsageParams, AgentUsageWindowInfo, ErrorResponse, ResponseResult, SuccessResponse,
};
use crate::app::{App, Mode};
use crate::config::Config;
use crate::detect::{Agent, AgentState};
use crate::workspace::Workspace;

fn app_with_claude_pane() -> (App, String) {
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        &Config::default(),
        crate::app::AppPolicy::TEST,
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    app.state.workspaces = vec![Workspace::test_new("usage")];
    app.state.ensure_test_terminals();
    app.state.active = Some(0);
    app.state.mode = Mode::Terminal;
    let pane_id = app.state.workspaces[0].tabs[0].root_pane;
    let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
        .attached_terminal_id
        .clone();
    app.state
        .terminals
        .get_mut(&terminal_id)
        .unwrap()
        .set_detected_state(Some(Agent::Claude), AgentState::Idle);
    let (runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
    app.state.insert_test_runtime(pane_id, runtime);
    let pane = app.public_pane_id(0, pane_id).unwrap();
    (app, pane)
}

fn window(window_minutes: u32, used_percent: u8, resets_at: i64) -> AgentUsageWindowInfo {
    AgentUsageWindowInfo {
        window_minutes,
        used_percent,
        resets_at,
    }
}

fn report(app: &mut App, pane: &str, agent: &str) -> String {
    app.handle_agent_report_usage(
        "report".into(),
        AgentReportUsageParams {
            pane_id: pane.into(),
            agent: agent.into(),
            windows: vec![
                window(300, 42, 1_796_301_952),
                window(10_080, 18, 1_796_888_752),
            ],
        },
    )
}

fn error_code(response: &str) -> String {
    serde_json::from_str::<ErrorResponse>(response)
        .unwrap_or_else(|_| panic!("expected an error: {response}"))
        .error
        .code
}

#[tokio::test]
async fn reported_usage_is_listed_for_the_running_agent() {
    let (mut app, pane) = app_with_claude_pane();

    let reported = report(&mut app, &pane, "claude");
    assert!(matches!(
        serde_json::from_str::<SuccessResponse>(&reported)
            .unwrap_or_else(|_| panic!("expected success: {reported}"))
            .result,
        ResponseResult::Ok {}
    ));

    let listed: SuccessResponse =
        serde_json::from_str(&app.handle_agent_usage("usage".into())).unwrap();
    let ResponseResult::AgentUsage { accounts } = listed.result else {
        panic!("expected agent usage: {:?}", listed.result);
    };
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].agent, "claude");
    assert_eq!(accounts[0].locations, vec!["local".to_owned()]);
    assert_eq!(
        accounts[0].windows,
        vec![
            window(300, 42, 1_796_301_952),
            window(10_080, 18, 1_796_888_752)
        ]
    );
}

#[tokio::test]
async fn usage_for_an_unknown_agent_is_refused() {
    let (mut app, pane) = app_with_claude_pane();

    assert_eq!(
        error_code(&report(&mut app, &pane, "gemini")),
        "invalid_agent"
    );
}

/// A Claude Code background session keeps the pane id of the pane that
/// started its daemon, after that pane is gone.
#[tokio::test]
async fn usage_from_a_pane_that_is_gone_counts_for_this_host() {
    let (mut app, _pane) = app_with_claude_pane();

    let reply = report(&mut app, "w_gone:p7", "claude");

    assert!(!reply.contains("\"error\""), "{reply}");
    let rows = app.agent_usage_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].windows.len(), 2);
}

#[tokio::test]
async fn the_poll_wakes_the_server_only_while_an_agent_it_reads_runs() {
    let (mut app, _pane) = app_with_claude_pane();
    let now = std::time::Instant::now();

    assert_eq!(app.next_agent_usage_deadline(), None);
    app.handle_agent_usage_tasks(now);
    assert!(app.next_agent_usage_deadline().is_some_and(|at| at > now));

    for terminal in app.state.terminals.values_mut() {
        terminal.set_detected_state(None, AgentState::Unknown);
    }
    app.handle_agent_usage_tasks(now + std::time::Duration::from_secs(61));
    assert_eq!(app.next_agent_usage_deadline(), None);
}

// Why Unix only: off-host reads are, so Windows never plans one.
#[cfg(unix)]
/// Adds a Claude pane whose shell runs on the ssh host `host`.
fn add_ssh_claude_pane(app: &mut App, host: &str, protected: bool) {
    add_ssh_agent_pane(app, host, protected, Agent::Claude);
}

#[cfg(unix)]
/// Adds a pane running `agent` whose shell runs on the ssh host `host`.
fn add_ssh_agent_pane(
    app: &mut App,
    host: &str,
    protected: bool,
    agent: Agent,
) -> crate::terminal::TerminalId {
    let pane = app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
    app.state.ensure_test_terminals();
    let terminal_id = app.state.workspaces[0].terminal_id(pane).unwrap().clone();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    let mut launch = crate::ssh_host::SshLaunch::new(host.into(), None).unwrap();
    launch.protected = protected;
    terminal.ssh = Some(launch);
    terminal.set_detected_state(Some(agent), AgentState::Idle);
    let (mut runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
    runtime.test_set_in_ssh(true);
    app.state.insert_test_runtime(pane, runtime);
    terminal_id
}

// Why Unix only: off-host reads are, so Windows never plans one.
#[cfg(unix)]
#[tokio::test]
async fn the_poll_reads_usage_once_per_account_and_skips_protected_hosts() {
    use crate::agent_usage::read::ReadMode;
    use crate::agent_usage::{AccountInfo, UsageAgent, UsagePlace, IDENTITY_TTL_SECS};

    let (mut app, _pane) = app_with_claude_pane();
    add_ssh_claude_pane(&mut app, "devbox", false);
    add_ssh_claude_pane(&mut app, "secret", true);
    let devbox = UsagePlace::Ssh {
        host: "devbox".into(),
        login: "devbox".into(),
    };
    let account = Some(AccountInfo {
        id: "u-1".into(),
        email: None,
    });
    let now = crate::protocol::usage_now();
    app.state.agent_usage.record_identity(
        UsageAgent::Claude,
        &UsagePlace::Host,
        account.clone(),
        now,
    );
    app.state.agent_usage.record_identity(
        UsageAgent::Claude,
        &devbox,
        account,
        now - IDENTITY_TTL_SECS - 1,
    );

    app.handle_agent_usage_tasks(std::time::Instant::now());

    let mut started = app.agent_usage_poll.started.clone();
    started.sort_by_key(|(place, ..)| place.clone());
    assert_eq!(
        started,
        vec![
            (
                UsagePlace::Host,
                ReadMode::Usage,
                [UsageAgent::Claude].into()
            ),
            (devbox, ReadMode::Identity, Default::default()),
        ]
    );
}

#[tokio::test]
async fn a_finished_read_shows_its_account_and_usage() {
    use crate::agent_usage::read::PlaceRead;
    use crate::agent_usage::{AccountInfo, AgentRead, UsagePlace, UsageWindow};

    let (mut app, _pane) = app_with_claude_pane();
    let read = PlaceRead {
        claude: AgentRead {
            account: Some(AccountInfo {
                id: "u-1".into(),
                email: Some("me@example.com".into()),
            }),
            windows: Some(vec![UsageWindow {
                minutes: 300,
                used_percent: 42,
                resets_at: 1_796_301_952,
            }]),
        },
        codex: AgentRead::default(),
    };

    assert!(app.handle_internal_event_with_render_impact(
        crate::events::AppEvent::AgentUsageRead {
            place: UsagePlace::Host,
            read,
        }
    ));

    let rows = app.agent_usage_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].label, "me");
    assert_eq!(rows[0].account_id.as_deref(), Some("u-1"));
}

// Why Unix only: off-host reads are, so Windows never plans one.
#[cfg(unix)]
#[tokio::test]
async fn a_new_agent_is_read_at_once_without_waiting_for_the_next_poll() {
    let (mut app, _pane) = app_with_claude_pane();
    let now = std::time::Instant::now();
    app.handle_agent_usage_tasks(now);
    assert_eq!(app.agent_usage_poll.started.len(), 1);

    app.handle_agent_usage_tasks(now + std::time::Duration::from_secs(1));
    assert_eq!(app.agent_usage_poll.started.len(), 1);

    add_ssh_claude_pane(&mut app, "devbox", false);
    app.handle_agent_usage_tasks(now + std::time::Duration::from_secs(2));
    assert!(app.agent_usage_poll.started.iter().any(|(place, ..)| *place
        == crate::agent_usage::UsagePlace::Ssh {
            host: "devbox".into(),
            login: "devbox".into(),
        }));
}

#[tokio::test]
async fn usage_settings_follow_their_own_section_on_reload() {
    let (mut app, _pane) = app_with_claude_pane();
    let mut config = Config::default();
    config.agent_usage.read_codex_email = true;
    config.agent_usage.account_labels = [("u-1".to_owned(), "work".to_owned())].into();

    app.apply_live_config(&config, &[], &["ui".to_owned()], false);
    assert!(app.state.agent_usage_read_codex_email);
    assert_eq!(
        app.state.agent_usage_labels.get("u-1").map(String::as_str),
        Some("work")
    );

    app.apply_live_config(&Config::default(), &[], &["agent_usage".to_owned()], false);
    assert!(app.state.agent_usage_read_codex_email);
    assert_eq!(
        app.state.agent_usage_labels.get("u-1").map(String::as_str),
        Some("work")
    );
}

// Why Unix only: off-host reads are, so Windows never plans one.
#[cfg(unix)]
#[tokio::test]
async fn a_place_reads_usage_only_for_the_agents_it_reads_accounts_for() {
    use crate::agent_usage::read::ReadMode;
    use crate::agent_usage::{AccountInfo, UsageAgent, UsagePlace};

    let (mut app, _pane) = app_with_claude_pane();
    add_ssh_claude_pane(&mut app, "devbox", false);
    add_ssh_agent_pane(&mut app, "devbox", false, Agent::Codex);
    let devbox = UsagePlace::Ssh {
        host: "devbox".into(),
        login: "devbox".into(),
    };
    let now = crate::protocol::usage_now();
    for place in [&UsagePlace::Host, &devbox] {
        app.state.agent_usage.record_identity(
            UsageAgent::Claude,
            place,
            Some(AccountInfo {
                id: "u-1".into(),
                email: None,
            }),
            now,
        );
    }

    app.handle_agent_usage_tasks(std::time::Instant::now());

    let mut started = app.agent_usage_poll.started.clone();
    started.sort_by_key(|(place, ..)| place.clone());
    assert_eq!(
        started,
        vec![
            (
                UsagePlace::Host,
                ReadMode::Usage,
                [UsageAgent::Claude].into()
            ),
            (devbox, ReadMode::Usage, [UsageAgent::Codex].into()),
        ]
    );
}

// Why Unix only: off-host reads are, so Windows never plans one.
#[cfg(unix)]
#[tokio::test]
async fn users_of_one_ssh_alias_are_read_as_different_places() {
    let (mut app, _pane) = app_with_claude_pane();
    add_ssh_claude_pane(&mut app, "alice@devbox", false);
    add_ssh_claude_pane(&mut app, "bob@devbox", false);

    app.handle_agent_usage_tasks(std::time::Instant::now());

    let mut logins: Vec<String> = app
        .agent_usage_poll
        .started
        .iter()
        .filter_map(|(place, ..)| match place {
            crate::agent_usage::UsagePlace::Ssh { host, login } => {
                assert_eq!(host, "devbox");
                Some(login.clone())
            }
            _ => None,
        })
        .collect();
    logins.sort();
    assert_eq!(logins, ["alice@devbox", "bob@devbox"]);
}

#[tokio::test]
async fn an_agent_replacing_another_in_a_terminal_is_read_at_once() {
    let (mut app, _pane) = app_with_claude_pane();
    let now = std::time::Instant::now();
    app.handle_agent_usage_tasks(now);
    let reads = app.agent_usage_poll.started.len();
    assert_eq!(reads, 1);
    app.agent_usage_poll.in_flight.clear();

    let terminal_id = app.state.terminals.keys().next().unwrap().clone();
    app.state
        .terminals
        .get_mut(&terminal_id)
        .unwrap()
        .set_detected_state(Some(Agent::Codex), AgentState::Idle);
    app.handle_agent_usage_tasks(now + std::time::Duration::from_secs(1));

    assert_eq!(app.agent_usage_poll.started.len(), reads + 1);
}

// Why Unix only: off-host reads are, so Windows never plans one.
#[cfg(unix)]
#[tokio::test]
async fn replicas_of_one_compose_service_are_read_as_different_places() {
    let (mut app, _pane) = app_with_claude_pane();
    for id in ["cid-1", "cid-2"] {
        let pane = app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        app.state.ensure_test_terminals();
        let terminal_id = app.state.workspaces[0].terminal_id(pane).unwrap().clone();
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.container = Some(crate::container::ContainerLaunch {
            reference: crate::container::ContainerRef::Compose {
                project: "app".into(),
                service: "web".into(),
            },
            canonical: "app/web".into(),
            id: id.into(),
            workdir: None,
            start_dir: None,
            user: None,
            shell: crate::container::ContainerShell::BashOrSh,
            ssh: None,
        });
        terminal.set_detected_state(Some(Agent::Claude), AgentState::Idle);
        let (mut runtime, _rx) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
        runtime.test_set_in_container(true);
        app.state.insert_test_runtime(pane, runtime);
    }

    app.handle_agent_usage_tasks(std::time::Instant::now());

    let mut instances: Vec<String> = app
        .agent_usage_poll
        .started
        .iter()
        .filter_map(|(place, ..)| match place {
            crate::agent_usage::UsagePlace::Container { name, instance, .. } => {
                assert_eq!(name, "app/web");
                Some(instance.clone())
            }
            _ => None,
        })
        .collect();
    instances.sort();
    assert_eq!(instances, ["cid-1", "cid-2"]);
}
