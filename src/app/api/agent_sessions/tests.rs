use super::*;
use crate::agent_sessions::SessionAgent;
use crate::api::schema::{
    AgentSessionAvailability, AgentSessionListParams, AgentSessionRow, AgentSessionState,
    ErrorResponse,
};
use crate::app::api::test_support::{exiting_test_command, shutdown_test_runtimes};
use crate::config::Config;
use crate::detect::AgentState;
use crate::ssh_host::SshLaunch;
use crate::terminal::TerminalRuntime;
use crate::workspace::Workspace;

const SSH: &str = "ssh:devbox";

/// One workspace for every host: a local shell, or one in ssh.
fn app_at(hosts: &[Option<&str>]) -> App {
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        &Config::default(),
        crate::app::AppPolicy::TEST,
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    app.state.default_shell = exiting_test_command().into();
    app.state.workspaces = hosts.iter().map(|_| Workspace::test_new("w")).collect();
    app.state.ensure_test_terminals();
    app.state.active = Some(0);
    for (ws_idx, host) in hosts.iter().enumerate() {
        let pane = app.state.workspaces[ws_idx].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[ws_idx].terminal_id(pane).cloned();
        let terminal_id = terminal_id.unwrap();
        let mut runtime = TerminalRuntime::test_with_scrollback_bytes(20, 5, 1000, b"");
        if let Some(host) = host {
            let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
            terminal.ssh = Some(
                SshLaunch::new((*host).into(), None)
                    .unwrap()
                    .with_remote_command(false),
            );
            runtime.test_set_in_ssh(true);
        }
        app.terminal_runtimes.insert(terminal_id, runtime);
    }
    app
}

/// The first pane of a workspace runs Claude with this session.
fn show_session(app: &mut App, ws_idx: usize, id: &str, state: AgentState) -> String {
    let pane = app.state.workspaces[ws_idx].tabs[0].root_pane;
    let terminal_id = app.state.workspaces[ws_idx].terminal_id(pane).cloned();
    let terminal = app.state.terminals.get_mut(&terminal_id.unwrap()).unwrap();
    terminal.detected_agent = Some(crate::detect::Agent::Claude);
    terminal.state = state;
    terminal.hook_authority = Some(crate::terminal::state::HookAuthority {
        source: "herdr:claude".into(),
        agent_label: "claude".into(),
        state,
        message: None,
        session_ref: crate::agent_resume::AgentSessionRef::id(id),
        reported_at: Instant::now(),
    });
    app.public_pane_id(ws_idx, pane).unwrap()
}

fn session(id: &str, last_active_ms: u64, state: AgentSessionState) -> Session {
    Session {
        agent: SessionAgent::Claude,
        id: id.into(),
        title: format!("about {id}"),
        last_active_ms,
        state,
        running: Some(false),
        background: None,
        cwd: Some("/srv/app/sub".into()),
        start_cwd: Some("/srv/app".into()),
        branch: None,
        pr_url: None,
        last_prompt: None,
        web_url: None,
    }
}

fn place(location: &str, result: Result<Vec<Session>, &str>) -> PlaceRead {
    PlaceRead {
        location: location.into(),
        result: result.map_err(str::to_owned),
    }
}

fn send(app: &mut App, method: Method) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let request = Request {
        id: "req".into(),
        method,
    };
    app.handle_deferred_agent_sessions_api_request(request, tx, false);
    rx
}

fn answer(rx: &std::sync::mpsc::Receiver<String>) -> Result<ResponseResult, String> {
    let response = rx.recv_timeout(Duration::from_secs(10)).expect("an answer");
    serde_json::from_str::<SuccessResponse>(&response)
        .map(|response| response.result)
        .map_err(|_| {
            serde_json::from_str::<ErrorResponse>(&response)
                .unwrap()
                .error
                .code
        })
}

fn finish(app: &mut App, reads: Vec<PlaceRead>) {
    for read in reads {
        app.handle_agent_sessions_event(AgentSessionsEvent::Read(read));
    }
    app.handle_agent_sessions_event(AgentSessionsEvent::AllRead);
}

fn list(app: &mut App, reads: Vec<PlaceRead>) -> Vec<AgentSessionRow> {
    let rx = send(
        app,
        Method::AgentSessionsList(AgentSessionListParams::default()),
    );
    finish(app, reads);
    match answer(&rx) {
        Ok(ResponseResult::AgentSessions { sessions, .. }) => sessions,
        other => panic!("unexpected {other:?}"),
    }
}

fn mark(
    app: &mut App,
    location: &str,
    id: &str,
    favorite: Option<bool>,
    dismissed: Option<bool>,
) -> std::sync::mpsc::Receiver<String> {
    send(
        app,
        Method::AgentSessionsMark(AgentSessionMarkParams {
            agent: "claude".into(),
            session_id: id.into(),
            location: location.into(),
            favorite,
            dismissed,
        }),
    )
}

#[tokio::test]
async fn every_place_with_a_pane_is_read_once_and_this_host_always() {
    let mut app = app_at(&[Some("devbox"), Some("devbox"), Some("noref_prod")]);
    let _rx = send(
        &mut app,
        Method::AgentSessionsList(AgentSessionListParams::default()),
    );
    let locations: Vec<_> = app.agent_sessions.started[0]
        .iter()
        .map(|place| place.location.as_str())
        .collect();
    assert_eq!(locations, ["local", SSH]);
}

#[tokio::test]
async fn clients_that_ask_at_the_same_time_share_one_read() {
    let mut app = app_at(&[None]);
    let first = send(
        &mut app,
        Method::AgentSessionsList(AgentSessionListParams::default()),
    );
    let second = send(
        &mut app,
        Method::AgentSessionsList(AgentSessionListParams::default()),
    );
    assert_eq!(app.agent_sessions.started.len(), 1);
    finish(&mut app, vec![place("local", Ok(vec![]))]);
    assert!(answer(&first).is_ok());
    assert!(answer(&second).is_ok());
}

#[tokio::test]
async fn a_screen_shows_what_answered_while_others_are_read() {
    let mut app = app_at(&[None, Some("devbox")]);
    let mut at_once = || {
        let params = AgentSessionListParams { at_once: true };
        let rx = send(&mut app, Method::AgentSessionsList(params));
        let Ok(ResponseResult::AgentSessions {
            sessions, reading, ..
        }) = answer(&rx)
        else {
            panic!("no list")
        };
        let starts = app.agent_sessions.started.len();
        let read = vec![session("a", 10, AgentSessionState::Ended)];
        app.handle_agent_sessions_event(AgentSessionsEvent::Read(place("local", Ok(read))));
        if !sessions.is_empty() {
            app.handle_agent_sessions_event(AgentSessionsEvent::AllRead);
        }
        (sessions.len(), reading, starts)
    };
    assert_eq!(at_once(), (0, true, 1));
    assert_eq!(at_once(), (1, true, 1));
    assert_eq!(at_once(), (1, false, 1));
}

#[tokio::test]
async fn sessions_of_all_places_are_listed_newest_first() {
    let mut app = app_at(&[None, Some("devbox")]);
    let rows = list(
        &mut app,
        vec![
            place(
                "local",
                Ok(vec![session("a", 10, AgentSessionState::Ended)]),
            ),
            place(SSH, Ok(vec![session("b", 20, AgentSessionState::Lost)])),
        ],
    );
    let ids: Vec<_> = rows
        .iter()
        .map(|row| (row.session_id.as_str(), row.location.as_str()))
        .collect();
    assert_eq!(ids, [("b", SSH), ("a", "local")]);
}

#[tokio::test]
async fn a_place_that_stops_answering_keeps_its_last_sessions() {
    let mut app = app_at(&[None]);
    let read = vec![session("b", 20, AgentSessionState::Ended)];
    list(&mut app, vec![place(SSH, Ok(read))]);
    let rows = list(&mut app, vec![place(SSH, Err("no answer"))]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].availability, AgentSessionAvailability::Disconnected);
}

#[tokio::test]
async fn a_pane_that_shows_a_session_tells_its_state() {
    let mut app = app_at(&[None]);
    let pane = show_session(&mut app, 0, "a", AgentState::Working);
    let rows = list(
        &mut app,
        vec![place(
            "local",
            Ok(vec![session("a", 10, AgentSessionState::Lost)]),
        )],
    );
    assert_eq!(rows[0].state, AgentSessionState::Working);
    assert_eq!(rows[0].pane_id, Some(pane));
}

#[tokio::test]
async fn a_favorite_stays_after_its_record_is_gone() {
    let mut app = app_at(&[None]);
    let read = || {
        place(
            "local",
            Ok(vec![session("a", 10, AgentSessionState::Ended)]),
        )
    };
    list(&mut app, vec![read()]);
    assert!(answer(&mark(&mut app, "local", "a", Some(true), None)).is_ok());
    assert!(list(&mut app, vec![read()])[0].favorite);

    let rows = list(&mut app, vec![place("local", Ok(vec![]))]);
    assert_eq!(rows[0].title, "about a");
    assert_eq!(rows[0].availability, AgentSessionAvailability::Gone);
}

#[tokio::test]
async fn a_hidden_stop_shows_again_once_the_session_goes_on() {
    let mut app = app_at(&[None]);
    let at = |ms| {
        place(
            "local",
            Ok(vec![session("a", ms, AgentSessionState::Interrupted)]),
        )
    };
    let now = crate::tasks::unix_ms();
    list(&mut app, vec![at(now)]);
    assert!(answer(&mark(&mut app, "local", "a", None, Some(true))).is_ok());
    assert!(list(&mut app, vec![at(now)])[0].dismissed);
    assert!(!list(&mut app, vec![at(now + 1)])[0].dismissed);
}

#[tokio::test]
async fn a_mark_before_any_listing_reads_first() {
    let mut app = app_at(&[None]);
    let known = mark(&mut app, "local", "a", Some(true), None);
    let unknown = mark(&mut app, "local", "zz", Some(true), None);
    let read = vec![session("a", 10, AgentSessionState::Ended)];
    finish(&mut app, vec![place("local", Ok(read))]);
    assert!(answer(&known).is_ok());
    assert_eq!(answer(&unknown).unwrap_err(), "agent_session_not_found");
}

/// `agent.sessions.open` once its place answered.
fn open(
    app: &mut App,
    location: &str,
    found: Result<Option<Session>, Failure>,
) -> Result<ResponseResult, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let place = app
        .session_places()
        .into_iter()
        .find(|place| place.location == location)
        .unwrap();
    let opening = Opening {
        id: "req".into(),
        respond_to: tx,
        focus: true,
        client_local: false,
        key: key_of(location, "claude", "a").unwrap(),
        place,
    };
    app.handle_agent_sessions_event(AgentSessionsEvent::Open(Box::new(opening), found));
    answer(&rx)
}

#[tokio::test]
async fn a_session_in_a_pane_is_shown_there() {
    let mut app = app_at(&[None, None]);
    let pane = show_session(&mut app, 1, "a", AgentState::Idle);
    let Ok(ResponseResult::AgentSessionOpened {
        pane_id, started, ..
    }) = open(&mut app, "local", Ok(None))
    else {
        panic!("not opened")
    };
    assert_eq!((pane_id, started), (pane, false));
    assert_eq!(app.state.active, Some(1));
}

#[tokio::test]
async fn a_session_opens_in_a_new_tab_where_its_place_is_open() {
    let mut app = app_at(&[None, Some("devbox")]);
    let found = Ok(Some(session("a", 10, AgentSessionState::Lost)));
    let opened = open(&mut app, SSH, found);

    let tabs = &app.state.workspaces[1].tabs;
    assert_eq!(tabs.len(), 2);
    let pane = tabs[1].root_pane;
    let terminal = app.state.workspaces[1].terminal_id(pane).unwrap();
    let launch = app.state.terminals[terminal].ssh.clone().unwrap();
    assert_eq!(launch.canonical, "devbox");
    assert_eq!(launch.start_dir, Some(PathBuf::from("/srv/app")));
    let expected = app.public_pane_id(1, pane).unwrap();
    shutdown_test_runtimes(&mut app);
    assert!(matches!(
        opened,
        Ok(ResponseResult::AgentSessionOpened { pane_id, started: true, .. }) if pane_id == expected
    ));
}

#[tokio::test]
async fn a_session_that_cannot_be_opened_tells_why() {
    let mut app = app_at(&[None]);
    let found = Err(("agent_session_in_use", "busy".to_owned()));
    assert_eq!(
        open(&mut app, "local", found).unwrap_err(),
        "agent_session_in_use"
    );
    assert_eq!(app.state.workspaces[0].tabs.len(), 1);
}

/// The first pane of a workspace runs Claude, which told only its title.
fn show_title(app: &mut App, ws_idx: usize, title: &str) -> String {
    let pane = app.state.workspaces[ws_idx].tabs[0].root_pane;
    let terminal_id = app.state.workspaces[ws_idx].terminal_id(pane).cloned();
    let terminal = app.state.terminals.get_mut(&terminal_id.unwrap()).unwrap();
    terminal.detected_agent = Some(crate::detect::Agent::Claude);
    terminal.state = AgentState::Working;
    terminal.terminal_title = Some(format!("✳ {title}"));
    app.public_pane_id(ws_idx, pane).unwrap()
}

#[tokio::test]
async fn a_pane_over_ssh_is_known_by_the_title_of_its_running_session() {
    let mut app = app_at(&[Some("devbox"), Some("devbox")]);
    let pane = show_title(&mut app, 0, "about a");
    let read = |running| {
        let session = Session {
            running: Some(running),
            ..session("a", 10, AgentSessionState::Working)
        };
        vec![place(SSH, Ok(vec![session]))]
    };
    assert_eq!(list(&mut app, read(true))[0].pane_id, Some(pane));
    assert_eq!(list(&mut app, read(false))[0].pane_id, None);
    show_title(&mut app, 1, "about a");
    assert_eq!(list(&mut app, read(true))[0].pane_id, None, "either pane");
}

#[tokio::test]
async fn a_session_opened_over_ssh_is_shown_where_it_was_opened() {
    let mut app = app_at(&[Some("devbox")]);
    let found = Ok(Some(session("a", 10, AgentSessionState::Ended)));
    let Ok(ResponseResult::AgentSessionOpened { pane_id, .. }) = open(&mut app, SSH, found) else {
        panic!("not opened")
    };
    let (ws_idx, pane) = app.parse_pane_id(&pane_id).unwrap();
    let terminal = app.state.workspaces[ws_idx].terminal_id(pane).cloned();
    let terminal = terminal.unwrap();
    let state = app.state.terminals.get_mut(&terminal).unwrap();
    state.detected_agent = Some(crate::detect::Agent::Claude);

    let again = open(&mut app, SSH, Ok(None));
    shutdown_test_runtimes(&mut app);
    assert!(matches!(
        again,
        Ok(ResponseResult::AgentSessionOpened { pane_id: shown, started: false, .. }) if shown == pane_id
    ));
}

/// A local workspace, and one with a pane on a protected host and its assist.
fn app_with_protected_assist() -> App {
    let mut app = app_at(&[Some("noref_prod"), None]);
    let terminal = |app: &App, ws_idx: usize| {
        let pane = app.state.workspaces[ws_idx].tabs[0].root_pane;
        let terminal = app.state.workspaces[ws_idx].terminal_id(pane).cloned();
        terminal.unwrap()
    };
    let link = crate::assist::AssistLink {
        helper: terminal(&app, 1),
        target: Some(terminal(&app, 0)),
        product: crate::api::schema::AssistProduct::Claude,
        context_path: "/tmp/herdr-assist-test/context.md".into(),
        protected: true,
    };
    app.state.assists.insert(link);
    app
}

#[tokio::test]
async fn the_assist_of_a_protected_pane_is_not_shown() {
    let mut app = app_with_protected_assist();
    show_session(&mut app, 1, "a", AgentState::Idle);
    let read = vec![session("a", 10, AgentSessionState::Ended)];
    let rows = list(&mut app, vec![place("local", Ok(read))]);
    assert_eq!(rows[0].pane_id, None);
}

#[tokio::test]
async fn no_tab_is_added_to_a_workspace_with_a_protected_pane() {
    let mut app = app_with_protected_assist();
    let found = Ok(Some(session("a", 10, AgentSessionState::Ended)));
    assert_eq!(
        open(&mut app, "local", found).unwrap_err(),
        "agent_session_open_failed"
    );
    assert!(app.state.workspaces.iter().all(|ws| ws.tabs.len() == 1));
}

#[tokio::test]
async fn nothing_is_typed_on_a_host_that_starts_its_own_command() {
    let mut app = app_at(&[Some("devbox")]);
    for terminal in app.state.terminals.values_mut() {
        terminal.ssh = terminal.ssh.take().map(|ssh| ssh.with_remote_command(true));
    }
    let found = Ok(Some(session("a", 10, AgentSessionState::Ended)));
    assert_eq!(
        open(&mut app, SSH, found).unwrap_err(),
        "agent_session_open_failed"
    );
    assert_eq!(app.state.workspaces[0].tabs.len(), 1);
}

#[tokio::test]
async fn a_second_request_does_not_resume_a_session_twice() {
    let mut app = app_at(&[Some("devbox")]);
    let found = || Ok(Some(session("a", 10, AgentSessionState::Ended)));
    let first = open(&mut app, SSH, found());
    let second = open(&mut app, SSH, found());
    let tabs = app.state.workspaces[0].tabs.len();
    shutdown_test_runtimes(&mut app);
    let (
        Ok(ResponseResult::AgentSessionOpened { pane_id: a, .. }),
        Ok(ResponseResult::AgentSessionOpened {
            pane_id: b,
            started,
            ..
        }),
    ) = (first, second)
    else {
        panic!("not opened")
    };
    assert_eq!((a, false, 2), (b, started, tabs));
}

#[tokio::test]
async fn a_pane_that_went_on_to_another_session_is_not_taken_for_the_first() {
    let mut app = app_at(&[Some("devbox")]);
    show_title(&mut app, 0, "something else");
    let pane = app.state.workspaces[0].tabs[0].root_pane;
    let terminal = app.state.workspaces[0].terminal_id(pane).cloned().unwrap();
    let read = || {
        let session = session("a", 10, AgentSessionState::Ended);
        vec![place(SSH, Ok(vec![session]))]
    };
    let mut opened = |ago: Duration| {
        let opened = Opened {
            key: key_of(SSH, "claude", "a").unwrap(),
            at: Instant::now().checked_sub(ago).unwrap(),
        };
        app.agent_sessions.opened.insert(terminal.clone(), opened);
        list(&mut app, read())[0].pane_id.is_some()
    };
    assert!(opened(Duration::ZERO));
    assert!(!opened(STARTING));
}

/// A session opened over ssh long ago, in a pane where Codex told its status.
fn app_with_codex_opened_long_ago() -> App {
    let mut app = app_at(&[Some("devbox")]);
    let pane = app.state.workspaces[0].tabs[0].root_pane;
    let terminal = app.state.workspaces[0].terminal_id(pane).cloned().unwrap();
    let opened = Opened {
        key: key_of(SSH, "codex", "a").unwrap(),
        at: Instant::now().checked_sub(STARTING).unwrap(),
    };
    app.agent_sessions.opened.insert(terminal, opened);
    codex_tells(&mut app, Some(AgentState::Idle));
    app
}

fn codex_tells(app: &mut App, state: Option<AgentState>) {
    let pane_id = app.state.workspaces[0].tabs[0].root_pane;
    app.handle_internal_event(AppEvent::ProgramStatusChanged {
        pane_id,
        status: state.map(|state| crate::detect::ProgramStatus {
            state,
            agent: Some(crate::detect::Agent::Codex),
        }),
        observed_at: Instant::now(),
    });
}

fn codex_row(app: &mut App) -> AgentSessionRow {
    let session = Session {
        agent: SessionAgent::Codex,
        running: None,
        ..session("a", 10, AgentSessionState::Ended)
    };
    list(app, vec![place(SSH, Ok(vec![session]))]).remove(0)
}

#[tokio::test]
async fn an_opened_session_keeps_its_pane_while_its_agent_tells_its_status() {
    let mut app = app_with_codex_opened_long_ago();
    assert!(codex_row(&mut app).pane_id.is_some());
}

#[tokio::test]
async fn a_new_codex_in_the_pane_is_not_taken_for_the_session_opened_there() {
    let mut app = app_with_codex_opened_long_ago();
    codex_tells(&mut app, None);
    codex_tells(&mut app, Some(AgentState::Idle));
    assert_eq!(codex_row(&mut app).pane_id, None);
}

#[tokio::test]
async fn a_host_opened_after_the_last_read_is_read_at_once() {
    let mut app = app_at(&[None, Some("devbox")]);
    let closed = app.state.workspaces.pop().unwrap();
    list(&mut app, vec![place("local", Ok(vec![]))]);
    app.state.workspaces.push(closed);

    let params = AgentSessionListParams { at_once: true };
    send(&mut app, Method::AgentSessionsList(params));
    assert_eq!(app.agent_sessions.started.len(), 2);
}

#[tokio::test]
async fn who_asks_during_a_read_also_gets_a_host_opened_meanwhile() {
    let mut app = app_at(&[None, Some("devbox")]);
    let opened = app.state.workspaces.pop().unwrap();
    let params = AgentSessionListParams { at_once: true };
    send(&mut app, Method::AgentSessionsList(params));
    app.state.workspaces.push(opened);
    let waits = send(
        &mut app,
        Method::AgentSessionsList(AgentSessionListParams::default()),
    );
    finish(&mut app, vec![place("local", Ok(vec![]))]);
    assert!(waits.try_recv().is_err());
    let read = vec![session("a", 10, AgentSessionState::Ended)];
    finish(&mut app, vec![place(SSH, Ok(read))]);
    let Ok(ResponseResult::AgentSessions { sessions, .. }) = answer(&waits) else {
        panic!("no list")
    };
    assert_eq!(sessions.len(), 1);
}

mod read {
    use super::*;

    fn home(record: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!(
            "herdr-open-session-{}",
            crate::tasks::unguessable_name()
        ));
        std::fs::create_dir_all(home.join(record)).unwrap();
        home
    }

    #[test]
    fn a_folder_is_looked_for_where_the_session_is() {
        let home = home("it's here");
        let place = Place {
            location: "local".into(),
            environment: None,
        };
        let there = |path: PathBuf| {
            run(&place, FOLDER_SCRIPT, &[path.to_str().unwrap()])
                .unwrap()
                .trim()
                .to_owned()
        };
        let found = there(home.join("it's here"));
        let missing = there(home.join("gone"));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!((found.as_str(), missing.as_str()), ("yes", "no"));
    }
}
