//! `agent.sessions.*`: the sessions agents keep where Herdr has panes.
//!
//! The app thread only decides what to read and answers; places are read on
//! workers, and only when somebody asks.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::agent_sessions::marks::{MarkStore, Marks, SessionKey};
use crate::agent_sessions::rows::{key_of, Listing, LiveSession, PlaceRead, Places};
use crate::agent_sessions::{Session, SessionAgent, DAYS, READ_SCRIPT};
use crate::api::schema::{
    AgentSessionFailure, AgentSessionMarkParams, AgentSessionOpenParams, Method, PaneTarget,
    Request, ResponseResult, SuccessResponse, TabCreateParams,
};
use crate::app::App;
use crate::events::AppEvent;
use crate::noninteractive_process::RunError;
use crate::offhost::PaneEnvironment;
use crate::pane::PaneLaunchTarget;
use crate::ssh_host::SshLaunch;
use crate::terminal::TerminalId;

use super::responses::{encode_error, encode_success};

/// Places read more lately than this are not read again for a screen.
const FRESH: Duration = Duration::from_secs(20);
const READ_DEADLINE: Duration = Duration::from_secs(8);
/// How long the agent may take to show in a tab that was opened for it. Past
/// [`READ_DEADLINE`], so a read that started before cannot end its tab; a
/// login can ask for a password first.
const STARTING: Duration = Duration::from_secs(120);
/// Places read at once. Each is a process here, and may be one over ssh.
const MAX_READERS: usize = 8;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// Whether a folder is there: `sh -c SCRIPT sh <folder>`.
const FOLDER_SCRIPT: &str = r#"if [ -d "$1" ]; then echo yes; else echo no; fi"#;

pub(crate) struct AgentSessions {
    marks: MarkStore,
    places: Places,
    /// The places that answered when they were read last.
    answered: BTreeSet<String>,
    /// Why the others did not, by location.
    failures: BTreeMap<String, String>,
    /// Why one read for all: several clients with the list open would
    /// otherwise each start one.
    reading: bool,
    /// The places of the last read, or of the one under way.
    asked: BTreeSet<String>,
    read_at: Option<Instant>,
    /// Who waits for the read under way.
    waiting: Vec<Waiting>,
    /// What was opened in which terminal. Why: an agent over ssh or in a
    /// container has no way to tell its session.
    opened: HashMap<TerminalId, Opened>,
    /// The reads that tests see instead of starting them.
    #[cfg(all(test, unix))]
    pub(crate) started: Vec<Vec<Place>>,
}

struct Opened {
    key: SessionKey,
    at: Instant,
}

/// Somewhere with a pane, and how to run a command there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) location: String,
    /// `None` on this host.
    pub(crate) environment: Option<PaneEnvironment>,
}

#[derive(Debug)]
struct Waiting {
    id: String,
    respond_to: Sender<String>,
    want: Want,
}

#[derive(Debug)]
enum Want {
    List,
    Mark(SessionKey, AgentSessionMarkParams),
}

/// An `agent.sessions.open` on its way.
#[derive(Debug)]
pub(crate) struct Opening {
    pub(crate) id: String,
    pub(crate) respond_to: Sender<String>,
    pub(crate) focus: bool,
    /// It came from a client, which moves only itself.
    pub(crate) client_local: bool,
    key: SessionKey,
    place: Place,
}

type Failure = (&'static str, String);

#[derive(Debug)]
pub(crate) enum AgentSessionsEvent {
    /// One place answered. Why each alone: a slow host must not hold back
    /// what the others said.
    Read(PlaceRead),
    AllRead,
    /// The session as its place has it now, in a folder that is there.
    Open(Box<Opening>, Result<Option<Session>, Failure>),
}

impl AgentSessions {
    pub(crate) fn load(persist: bool) -> Self {
        Self {
            marks: MarkStore::open(persist),
            places: Places::new(),
            answered: BTreeSet::new(),
            failures: BTreeMap::new(),
            reading: false,
            asked: BTreeSet::new(),
            read_at: None,
            waiting: Vec::new(),
            opened: HashMap::new(),
            #[cfg(all(test, unix))]
            started: Vec::new(),
        }
    }
}

fn run(place: &Place, script: &str, args: &[&str]) -> Result<String, String> {
    let deadline = Instant::now() + READ_DEADLINE;
    let output = match &place.environment {
        Some(environment) => crate::offhost::exec::run_script_with(
            &crate::offhost::exec::Programs::system(),
            environment,
            script,
            args,
            deadline,
        )
        .map_err(|err| err.failure().1)?,
        None => {
            let mut argv = vec!["-c", script, "sh"];
            argv.extend(args);
            let output = crate::noninteractive_process::run_with_deadline_limited(
                Path::new("sh"),
                &argv,
                &[],
                None,
                MAX_OUTPUT_BYTES,
                deadline,
            )
            .map_err(|err| match err {
                RunError::NotFound => "this host has no `sh`".to_owned(),
                RunError::Timeout => "the read took too long".to_owned(),
                RunError::Failed { detail, .. } => detail,
            })?;
            if output.status != Some(0) {
                return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
            }
            output.stdout
        }
    };
    Ok(String::from_utf8_lossy(&output).into_owned())
}

fn read_place(place: &Place, favorites: &[String]) -> Result<Vec<Session>, String> {
    let mut args = vec![DAYS];
    args.extend(favorites.iter().map(String::as_str));
    let output = run(place, READ_SCRIPT, &args)?;
    crate::agent_sessions::parse(&output, favorites, crate::tasks::unix_ms())
        .ok_or_else(|| "the answer was cut off".to_owned())
}

/// Favorites are read however old they are.
fn favorites_at(marks: &Marks, location: &str) -> Vec<String> {
    marks
        .iter()
        .filter(|(key, mark)| mark.favorite && key.location == location)
        .filter(|(key, _)| crate::agent_sessions::is_plain_id(&key.id))
        .map(|(key, _)| key.id.clone())
        .collect()
}

fn read_places(places: &[Place], marks: &Marks, answer: impl Fn(PlaceRead) + Sync) {
    for group in places.chunks(MAX_READERS) {
        std::thread::scope(|scope| {
            for place in group {
                let favorites = favorites_at(marks, &place.location);
                let answer = &answer;
                let told = move |result: Result<_, String>| {
                    if let Err(reason) = &result {
                        tracing::debug!(location = %place.location, %reason, "agent sessions not read");
                    }
                    answer(PlaceRead {
                        location: place.location.clone(),
                        result,
                    });
                };
                let reader = std::thread::Builder::new()
                    .name("herdr-sessions".into())
                    .spawn_scoped(scope, move || told(read_place(place, &favorites)));
                if let Err(err) = reader {
                    told(Err(format!("could not start the read: {err}")));
                }
            }
        });
    }
}

/// Reads the session again, since the list can be a minute old.
fn find_to_open(opening: &Opening) -> Result<Option<Session>, Failure> {
    let failed = |reason| ("agent_sessions_unavailable", reason);
    let sessions =
        read_place(&opening.place, std::slice::from_ref(&opening.key.id)).map_err(failed)?;
    let session = sessions
        .into_iter()
        .find(|session| session.agent == opening.key.agent && session.id == opening.key.id)
        .ok_or_else(|| {
            (
                "agent_session_not_found",
                "the record of this session is gone".to_owned(),
            )
        })?;
    if session.running == Some(true) && session.background.is_none() {
        return Err((
            "agent_session_in_use",
            format!(
                "another terminal at {} has this session open",
                opening.place.location
            ),
        ));
    }
    // A background session runs in its own folder whatever the shell's is.
    if session.background.is_none() {
        if let Some(cwd) = &session.start_cwd {
            if run(&opening.place, FOLDER_SCRIPT, &[cwd])
                .map_err(failed)?
                .trim()
                != "yes"
            {
                return Err((
                    "agent_session_folder_gone",
                    format!("the folder of this session is gone: {cwd}"),
                ));
            }
        }
    }
    Ok(Some(session))
}

/// How many folders two paths share from the top.
fn shared_depth(a: &Path, b: &Path) -> usize {
    a.components()
        .zip(b.components())
        .take_while(|(a, b)| a == b)
        .count()
}

impl App {
    /// The places with a pane, each once, and this host. Protected hosts are
    /// never read.
    fn session_places(&self) -> Vec<Place> {
        let mut places = BTreeMap::from([("local".to_owned(), None)]);
        for (ws_idx, pane_id) in self.session_panes() {
            if let Some(environment) = self.pane_environment(ws_idx, pane_id) {
                places
                    .entry(location_id(Some(&environment)))
                    .or_insert(Some(environment));
            }
        }
        places
            .into_iter()
            .map(|(location, environment)| Place {
                location,
                environment,
            })
            .collect()
    }

    fn session_locations(&self) -> BTreeSet<String> {
        let places = self.session_places().into_iter();
        places.map(|place| place.location).collect()
    }

    fn has_unread_place(&self) -> bool {
        !self
            .session_locations()
            .is_subset(&self.agent_sessions.asked)
    }

    /// Panes with a running shell outside protected hosts and their assists.
    fn session_panes(&self) -> Vec<(usize, crate::layout::PaneId)> {
        let mut panes = Vec::new();
        for (ws_idx, workspace) in self.state.workspaces.iter().enumerate() {
            for tab in &workspace.tabs {
                for pane_id in tab.layout.pane_ids() {
                    if !self.pane_is_protected(ws_idx, pane_id)
                        && self.pane_usage_place(ws_idx, pane_id).is_some()
                    {
                        panes.push((ws_idx, pane_id));
                    }
                }
            }
        }
        panes
    }

    fn live_sessions(&self) -> BTreeMap<SessionKey, LiveSession> {
        let mut live = BTreeMap::new();
        let mut unnamed: BTreeMap<SessionKey, Vec<LiveSession>> = BTreeMap::new();
        for agent in self.collect_agent_infos() {
            let Some(location) = agent.location.as_ref().map(|location| &location.id) else {
                continue;
            };
            if self.terminal_reaches_protected(&agent.terminal_id) {
                continue;
            }
            let shown = LiveSession {
                pane_id: agent.pane_id.clone(),
                status: agent.agent_status,
            };
            let told = agent
                .agent_session
                .as_ref()
                .and_then(|session| key_of(location, &session.agent, &session.value));
            let opened = || {
                let (_, Opened { key, .. }) = self
                    .agent_sessions
                    .opened
                    .iter()
                    .find(|(terminal, _)| terminal.as_str() == agent.terminal_id)?;
                (agent.agent.as_deref() == Some(key.agent.label())).then(|| key.clone())
            };
            if let Some(key) = told.or_else(opened) {
                live.insert(key, shown);
            } else if let Some(key) = self.session_titled(
                location,
                agent.agent.as_deref(),
                agent.terminal_title_stripped.as_deref(),
            ) {
                unnamed.entry(key).or_default().push(shown);
            }
        }
        for (key, mut panes) in unnamed {
            // Two panes with one title: no telling which one it is.
            if let (Some(pane), true) = (panes.pop(), panes.is_empty()) {
                live.entry(key).or_insert(pane);
            }
        }
        live
    }

    /// The session with the title an agent gave its terminal, when only one that
    /// can be running has it.
    fn session_titled(
        &self,
        location: &str,
        agent: Option<&str>,
        title: Option<&str>,
    ) -> Option<SessionKey> {
        let (agent, title) = (SessionAgent::parse(agent?)?, title?.trim());
        let mut found = self
            .agent_sessions
            .places
            .get(location)?
            .iter()
            .filter(|session| {
                session.agent == agent && session.running != Some(false) && session.title == title
            });
        let session = found.next().filter(|_| found.next().is_none())?;
        key_of(location, agent.label(), &session.id)
    }

    pub(crate) fn handle_deferred_agent_sessions_api_request(
        &mut self,
        request: Request,
        respond_to: Sender<String>,
        client_local: bool,
    ) {
        let id = request.id;
        // The scripts need `sh`.
        if cfg!(windows) {
            let _ = respond_to.send(encode_error(
                id,
                "platform_unsupported",
                "agent sessions are not available on a Windows host yet",
            ));
            return;
        }
        self.forget_left_sessions();
        let not_found = |id| encode_error(id, "agent_session_not_found", "no such agent session");
        match request.method {
            Method::AgentSessionsList(params) if params.at_once => {
                let old = self.agent_sessions.read_at;
                if old.is_none_or(|at| at.elapsed() >= FRESH) || self.has_unread_place() {
                    self.read_sessions();
                }
                let _ = respond_to.send(encode_success(id, self.sessions_result()));
            }
            Method::AgentSessionsList(_) => self.await_sessions(Waiting {
                id,
                respond_to,
                want: Want::List,
            }),
            Method::AgentSessionsMark(params) => {
                let Some(key) = key_of(&params.location, &params.agent, &params.session_id) else {
                    let _ = respond_to.send(not_found(id));
                    return;
                };
                if self.known_session(&key).is_some() {
                    self.mark_session(id, respond_to, key, params);
                } else {
                    self.await_sessions(Waiting {
                        id,
                        respond_to,
                        want: Want::Mark(key, params),
                    });
                }
            }
            Method::AgentSessionsOpen(params) => {
                self.open_session(id, respond_to, params, client_local);
            }
            _ => {
                let _ = respond_to.send(encode_error(
                    id,
                    "invalid_request",
                    "not an agent sessions method",
                ));
            }
        }
    }

    fn await_sessions(&mut self, waiting: Waiting) {
        self.agent_sessions.waiting.push(waiting);
        self.read_sessions();
    }

    /// Reads every place, unless a read is under way.
    fn read_sessions(&mut self) {
        if self.agent_sessions.reading {
            return;
        }
        self.agent_sessions.reading = true;
        let places = self.session_places();
        let here: BTreeSet<_> = places.iter().map(|place| place.location.clone()).collect();
        let sessions = &mut self.agent_sessions;
        sessions
            .failures
            .retain(|location, _| here.contains(location));
        sessions.asked = here;
        #[cfg(all(test, unix))]
        sessions.started.push(places.clone());
        // Why: it would be the real `$HOME`, and real hosts.
        if cfg!(test) {
            return;
        }
        let marks = sessions.marks.snapshot();
        let event_tx = self.event_tx.clone();
        let spawned = crate::thread_spawn::spawn_named("herdr-sessions-list", move || {
            let tell = |event| {
                let _ = event_tx.blocking_send(AppEvent::AgentSessions(Box::new(event)));
            };
            read_places(&places, &marks, |read| {
                tell(AgentSessionsEvent::Read(read));
            });
            tell(AgentSessionsEvent::AllRead);
        });
        if let Err(err) = spawned {
            tracing::warn!(err = %err, "failed to spawn agent sessions thread");
            self.agent_sessions.reading = false;
            for waiting in std::mem::take(&mut self.agent_sessions.waiting) {
                let _ = waiting.respond_to.send(encode_error(
                    waiting.id,
                    "agent_sessions_unavailable",
                    format!("could not start: {err}"),
                ));
            }
        }
    }

    fn sessions_result(&self) -> ResponseResult {
        let sessions = &self.agent_sessions;
        // A place whose last pane closed since is not connected any more.
        let here = self.session_locations();
        ResponseResult::AgentSessions {
            sessions: Listing {
                places: &sessions.places,
                read: &sessions.answered.intersection(&here).cloned().collect(),
                marks: &sessions.marks.snapshot(),
                live: &self.live_sessions(),
            }
            .rows(),
            failures: sessions
                .failures
                .iter()
                .map(|(location, reason)| AgentSessionFailure {
                    location: location.clone(),
                    reason: reason.clone(),
                })
                .collect(),
            reading: sessions.reading,
        }
    }

    fn known_session(&self, key: &SessionKey) -> Option<(String, u64)> {
        self.agent_sessions
            .places
            .get(&key.location)
            .and_then(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.agent == key.agent && session.id == key.id)
            })
            .map(|session| (session.title.clone(), session.last_active_ms))
            .or_else(|| {
                let marks = self.agent_sessions.marks.snapshot();
                let mark = marks.get(key)?;
                Some((mark.title.clone(), mark.last_active_ms))
            })
    }

    fn mark_session(
        &mut self,
        id: String,
        respond_to: Sender<String>,
        key: SessionKey,
        params: AgentSessionMarkParams,
    ) {
        let Some((title, last_active_ms)) = self.known_session(&key) else {
            let _ = respond_to.send(encode_error(
                id,
                "agent_session_not_found",
                "no such agent session",
            ));
            return;
        };
        let marks = self.agent_sessions.marks.clone();
        let work = move |(id, respond_to): (String, Sender<String>)| {
            let changed = marks.change(&key, crate::tasks::unix_ms(), |mark| {
                mark.title = title;
                mark.last_active_ms = last_active_ms;
                if let Some(favorite) = params.favorite {
                    mark.favorite = favorite;
                }
                if let Some(dismissed) = params.dismissed {
                    mark.dismissed_at = dismissed.then_some(last_active_ms);
                }
            });
            let _ = respond_to.send(match changed {
                Ok(()) => encode_success(id, ResponseResult::Ok {}),
                Err(reason) => encode_error(id, "agent_session_mark_failed", reason),
            });
        };
        let job = (id, respond_to);
        if let Err(((id, respond_to), err)) =
            crate::thread_spawn::spawn_named_with("herdr-sessions-mark", job, work)
        {
            let _ = respond_to.send(encode_error(
                id,
                "agent_session_mark_failed",
                format!("could not start: {err}"),
            ));
        }
    }

    fn open_session(
        &mut self,
        id: String,
        respond_to: Sender<String>,
        params: AgentSessionOpenParams,
        client_local: bool,
    ) {
        let key = key_of(&params.location, &params.agent, &params.session_id);
        let place = self
            .session_places()
            .into_iter()
            .find(|place| place.location == params.location);
        let (Some(key), Some(place)) = (key, place) else {
            let _ = respond_to.send(encode_error(
                id,
                "agent_session_not_found",
                format!("no such agent session, or no pane at {}", params.location),
            ));
            return;
        };
        let live = self.live_sessions().contains_key(&key);
        let opening = Opening {
            id,
            respond_to,
            focus: params.focus,
            client_local,
            key,
            place,
        };
        let event_tx = self.event_tx.clone();
        // Why a worker even for a pane that shows it: its answer then takes
        // the one way that also moves the client that asked.
        let spawned =
            crate::thread_spawn::spawn_named_with("herdr-sessions-open", opening, move |opening| {
                let found = if live {
                    Ok(None)
                } else {
                    find_to_open(&opening)
                };
                let _ = event_tx.blocking_send(AppEvent::AgentSessions(Box::new(
                    AgentSessionsEvent::Open(Box::new(opening), found),
                )));
            });
        if let Err((opening, err)) = spawned {
            let _ = opening.respond_to.send(encode_error(
                opening.id,
                "agent_sessions_unavailable",
                format!("could not start: {err}"),
            ));
        }
    }

    pub(crate) fn handle_agent_sessions_event(&mut self, event: AgentSessionsEvent) {
        match event {
            AgentSessionsEvent::Read(PlaceRead { location, result }) => {
                let sessions = &mut self.agent_sessions;
                match result {
                    Ok(read) => {
                        // Another session can have taken its pane.
                        sessions.opened.retain(|_, Opened { key, at }| {
                            key.location != location
                                || at.elapsed() < STARTING
                                || !read.iter().any(|session| {
                                    session.agent == key.agent
                                        && session.id == key.id
                                        && session.running == Some(false)
                                })
                        });
                        sessions.failures.remove(&location);
                        sessions.answered.insert(location.clone());
                        sessions.places.insert(location, read);
                    }
                    Err(reason) => {
                        sessions.answered.remove(&location);
                        sessions.failures.insert(location, reason);
                    }
                }
            }
            AgentSessionsEvent::AllRead => self.finish_sessions_read(),
            AgentSessionsEvent::Open(opening, found) => {
                let response = match self.finish_open(&opening, found) {
                    Ok(result) => encode_success(opening.id, result),
                    Err((code, message)) => encode_error(opening.id, code, message),
                };
                let _ = opening.respond_to.send(response);
            }
        }
    }

    fn finish_sessions_read(&mut self) {
        self.agent_sessions.reading = false;
        self.agent_sessions.read_at = Some(Instant::now());
        // Who came while it ran can wait for a place it did not know.
        if !self.agent_sessions.waiting.is_empty() && self.has_unread_place() {
            self.read_sessions();
            return;
        }
        for waiting in std::mem::take(&mut self.agent_sessions.waiting) {
            match waiting.want {
                Want::List => {
                    let _ = waiting
                        .respond_to
                        .send(encode_success(waiting.id, self.sessions_result()));
                }
                Want::Mark(key, params) => {
                    self.mark_session(waiting.id, waiting.respond_to, key, params);
                }
            }
        }
    }

    fn finish_open(
        &mut self,
        opening: &Opening,
        found: Result<Option<Session>, Failure>,
    ) -> Result<ResponseResult, Failure> {
        // A pane can have opened it while the place was read.
        if let Some(live) = self.live_sessions().remove(&opening.key) {
            return self.show_session_pane(opening, live.pane_id);
        }
        if let Some(pane_id) = self.starting_pane(&opening.key) {
            return self.show_session_pane(opening, pane_id);
        }
        let gone = || {
            (
                "agent_session_not_found",
                "its pane closed meanwhile; try again".to_owned(),
            )
        };
        let session = found?.ok_or_else(gone)?;
        let command = session
            .command()
            .and_then(|argv| crate::app::agent_resume::shell_command_from_argv(&argv))
            .ok_or_else(|| {
                (
                    "agent_session_open_failed",
                    "no command resumes this session".to_owned(),
                )
            })?;
        let cwd = session
            .start_cwd
            .as_deref()
            .filter(|_| session.background.is_none());
        self.start_session_tab(opening, cwd, command)
    }

    fn show_session_pane(
        &mut self,
        opening: &Opening,
        pane_id: String,
    ) -> Result<ResponseResult, Failure> {
        let not_found = || ("pane_not_found", "pane not found".to_owned());
        let (ws_idx, pane) = self.parse_pane_id(&pane_id).ok_or_else(not_found)?;
        if opening.focus {
            self.handle_pane_focus(
                String::new(),
                PaneTarget {
                    pane_id: pane_id.clone(),
                },
            );
        }
        let workspace = self.state.workspaces.get(ws_idx);
        let tab_id = workspace
            .and_then(|workspace| workspace.find_tab_index_for_pane(pane))
            .and_then(|tab_idx| self.public_tab_id(ws_idx, tab_idx))
            .ok_or_else(not_found)?;
        Ok(ResponseResult::AgentSessionOpened {
            tab_id,
            pane_id,
            started: false,
        })
    }

    /// The pane the session was opened in a moment ago, whose agent does not
    /// show yet. Why: a second request must not resume it a second time.
    fn starting_pane(&self, key: &SessionKey) -> Option<String> {
        let (terminal, _) = self
            .agent_sessions
            .opened
            .iter()
            .find(|(_, opened)| opened.key == *key && opened.at.elapsed() < STARTING)?;
        let (ws_idx, pane_id) = self.state.pane_of_terminal(terminal)?;
        self.public_pane_id(ws_idx, pane_id)
    }

    /// The agent in the pane ended.
    pub(super) fn forget_opened_session(&mut self, ws_idx: usize, pane_id: crate::layout::PaneId) {
        if let Some(terminal) = self.state.terminal_id_for_pane(ws_idx, pane_id) {
            self.agent_sessions.opened.remove(&terminal);
        }
    }

    /// Panes that closed, or where no agent came up.
    fn forget_left_sessions(&mut self) {
        let terminals = &self.state.terminals;
        self.agent_sessions.opened.retain(|terminal, opened| {
            terminals.get(terminal).is_some_and(|terminal| {
                terminal.effective_agent_label().is_some() || opened.at.elapsed() < STARTING
            })
        });
    }

    /// The workspace that has the place open; of several, the one whose pane
    /// is closest to the session's folder.
    fn workspace_for_session(&self, opening: &Opening, cwd: Option<&str>) -> Option<usize> {
        let place = &opening.place;
        // As for `tab.create`: only the user's own window adds a tab there.
        let allowed = |ws_idx: usize| opening.client_local || !self.workspace_is_protected(ws_idx);
        let mut best = None;
        for (ws_idx, pane_id) in self.session_panes() {
            if !allowed(ws_idx) {
                continue;
            }
            let environment = self.pane_environment(ws_idx, pane_id);
            if location_id(environment.as_ref()) != place.location {
                continue;
            }
            let depth = cwd
                .and_then(|cwd| {
                    let pane_cwd = self
                        .state
                        .runtime_for_pane_in_workspace(&self.terminal_runtimes, ws_idx, pane_id)?
                        .foreground_cwd()?;
                    Some(shared_depth(&pane_cwd, Path::new(cwd)))
                })
                .unwrap_or(0);
            let rank = (
                depth,
                self.state.active == Some(ws_idx),
                std::cmp::Reverse(ws_idx),
            );
            best = best.max(Some(rank));
        }
        best.map(|(_, _, ws_idx)| ws_idx.0)
            // This host is always there, even when only other places have panes.
            .or_else(|| {
                let active = self.state.active.into_iter();
                active
                    .chain(0..self.state.workspaces.len())
                    .find(|ws_idx| place.environment.is_none() && allowed(*ws_idx))
            })
    }

    fn start_session_tab(
        &mut self,
        opening: &Opening,
        cwd: Option<&str>,
        command: String,
    ) -> Result<ResponseResult, Failure> {
        let failed = |message: String| ("agent_session_open_failed", message);
        let ws_idx = self.workspace_for_session(opening, cwd).ok_or_else(|| {
            failed(format!(
                "no workspace that a tab can be added to has a pane at {}",
                opening.place.location
            ))
        })?;
        let mut environment = opening.place.environment.clone();
        if let Some(PaneEnvironment::Ssh(SshLaunch {
            has_remote_command: true,
            ..
        })) = &environment
        {
            // Its tab shows another program than a shell in the folder.
            return Err(failed(format!(
                "{} has a RemoteCommand in its ssh config; resume it there yourself: {command}",
                opening.place.location
            )));
        }
        match &mut environment {
            Some(PaneEnvironment::Ssh(launch)) => launch.start_dir = cwd.map(PathBuf::from),
            Some(PaneEnvironment::Container(launch)) => launch.start_dir = cwd.map(PathBuf::from),
            None => {}
        }
        let params = TabCreateParams {
            workspace_id: Some(self.public_workspace_id(ws_idx)),
            cwd: cwd
                .filter(|_| environment.is_none())
                .map(std::borrow::ToOwned::to_owned),
            focus: opening.focus,
            label: None,
            env: Default::default(),
        };
        let launch = match &environment {
            Some(PaneEnvironment::Ssh(launch)) => PaneLaunchTarget::Ssh(launch),
            Some(PaneEnvironment::Container(launch)) => PaneLaunchTarget::Container(launch),
            None => PaneLaunchTarget::Host,
        };
        let response = self.handle_tab_create(String::new(), params, launch);
        let Ok(SuccessResponse {
            result: ResponseResult::TabCreated { tab, root_pane },
            ..
        }) = serde_json::from_str::<SuccessResponse>(&response)
        else {
            let reason = serde_json::from_str::<serde_json::Value>(&response)
                .ok()
                .and_then(|response| Some(response.pointer("/error/message")?.as_str()?.to_owned()))
                .unwrap_or_else(|| "the tab could not be created".to_owned());
            return Err(failed(reason));
        };
        let pane = self.parse_pane_id(&root_pane.pane_id);
        let typed = pane
            .and_then(|(ws_idx, pane_id)| {
                self.state
                    .runtime_for_pane_in_workspace(&self.terminal_runtimes, ws_idx, pane_id)
            })
            .is_some_and(|runtime| {
                runtime
                    .try_send_bytes(bytes::Bytes::from(format!("{command}\r")))
                    .is_ok()
            });
        if !typed {
            return Err(failed(format!(
                "the tab opened, but the command could not be typed: {command}"
            )));
        }
        if let Some(terminal) =
            pane.and_then(|(ws_idx, pane_id)| self.state.terminal_id_for_pane(ws_idx, pane_id))
        {
            let opened = Opened {
                key: opening.key.clone(),
                at: Instant::now(),
            };
            self.agent_sessions.opened.insert(terminal, opened);
        }
        Ok(ResponseResult::AgentSessionOpened {
            tab_id: tab.tab_id,
            pane_id: root_pane.pane_id,
            started: true,
        })
    }
}

fn location_id(environment: Option<&PaneEnvironment>) -> String {
    let location = environment.map(PaneEnvironment::location);
    crate::api::schema::Location::new(
        location
            .as_ref()
            .and_then(|location| location.ssh_host.as_deref()),
        location
            .as_ref()
            .and_then(|location| location.container.as_deref()),
    )
    .id
}

// The feature answers `platform_unsupported` on Windows.
#[cfg(all(test, unix))]
mod tests;
