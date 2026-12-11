use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use ratatui::layout::Direction;
use serde::{Deserialize, Serialize};

use crate::layout::Node;
use crate::terminal::TerminalRuntimeRegistry;
use crate::workspace::Workspace;

/// Current snapshot format version.
pub(super) const SNAPSHOT_VERSION: u32 = 3;

/// Serializable snapshot of the entire herdr session.
#[derive(Serialize, Deserialize)]
pub struct SessionSnapshot {
    /// Format version — used to detect incompatible changes.
    #[serde(default)]
    pub version: u32,
    pub workspaces: Vec<WorkspaceSnapshot>,
    pub active: Option<usize>,
    pub selected: usize,
    #[serde(default)]
    pub sidebar_width: Option<u16>,
    #[serde(default)]
    pub sidebar_section_split: Option<f32>,
    #[serde(default)]
    pub collapsed_space_keys: std::collections::HashSet<String>,
}

#[derive(Serialize, Deserialize)]
pub struct SessionHistorySnapshot {
    /// Format version follows the matching session snapshot version.
    #[serde(default)]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_fingerprint: Option<String>,
    pub workspaces: Vec<WorkspaceHistorySnapshot>,
}

#[derive(Serialize, Deserialize)]
pub struct WorkspaceHistorySnapshot {
    pub tabs: Vec<TabHistorySnapshot>,
}

#[derive(Serialize, Deserialize)]
pub struct TabHistorySnapshot {
    pub panes: HashMap<u32, PaneHistorySnapshot>,
}

#[derive(Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub custom_name: Option<String>,
    pub identity_cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_space: Option<crate::workspace::WorktreeSpaceMembership>,
    #[serde(default)]
    pub public_pane_numbers: HashMap<u32, usize>,
    #[serde(default)]
    pub next_public_pane_number: usize,
    #[serde(default)]
    pub public_tab_numbers: Vec<usize>,
    #[serde(default)]
    pub next_public_tab_number: usize,
    pub tabs: Vec<TabSnapshot>,
    #[serde(default)]
    pub active_tab: usize,
    /// Set while the space records after `recording.start`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<RecordingSnapshot>,
}

#[derive(Deserialize)]
struct LegacyWorkspaceSnapshot {
    #[serde(default)]
    custom_name: Option<String>,
    layout: LayoutSnapshot,
    panes: HashMap<u32, PaneSnapshot>,
    zoomed: bool,
    #[serde(default)]
    focused: Option<u32>,
    #[serde(default)]
    root_pane: Option<u32>,
}

#[derive(Serialize, Deserialize)]
pub struct TabSnapshot {
    #[serde(default)]
    pub custom_name: Option<String>,
    pub layout: LayoutSnapshot,
    pub panes: HashMap<u32, PaneSnapshot>,
    pub zoomed: bool,
    #[serde(default)]
    pub focused: Option<u32>,
    #[serde(default)]
    pub root_pane: Option<u32>,
}

#[derive(Serialize, Deserialize)]
pub struct PaneSnapshot {
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_agent_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session: Option<PaneAgentSessionSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_resume: Option<PaneAgentResumeSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_argv: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<PaneContainerSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<PaneSshSnapshot>,
    /// Directory of the container or ssh shell, on the other side. Why not in
    /// `cwd`: restore still needs a host directory to start the docker or ssh
    /// CLI in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_cwd: Option<PathBuf>,
    /// The terminal id before the restart, so saved tasks find the pane again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<crate::terminal::TerminalId>,
    /// Set while the pane records after `recording.start`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<RecordingSnapshot>,
}

/// Persisted mirror of `RecordingSettings`.
// Why not serialize `RecordingSettings` directly: the session file is a
// contract, so its wire names must not follow renames in the recording module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingSnapshot {
    pub dir: PathBuf,
    #[serde(default)]
    pub input: bool,
}

impl From<&crate::recording::RecordingSettings> for RecordingSnapshot {
    fn from(settings: &crate::recording::RecordingSettings) -> Self {
        Self {
            dir: settings.dir.clone(),
            input: settings.input,
        }
    }
}

impl From<&RecordingSnapshot> for crate::recording::RecordingSettings {
    fn from(snapshot: &RecordingSnapshot) -> Self {
        Self {
            dir: snapshot.dir.clone(),
            input: snapshot.input,
        }
    }
}

/// Persisted mirror of `SshLaunch`.
// Why not serialize `SshLaunch` directly: the session file is a contract, so
// its wire names must not follow renames in the ssh_host module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSshSnapshot {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_path: Option<PathBuf>,
    /// Absent means "present": a session written before the lookup existed must
    /// not start injecting a launcher over a command the user configured.
    #[serde(
        default = "remote_command_unknown",
        skip_serializing_if = "is_remote_command_unknown"
    )]
    pub has_remote_command: bool,
    /// The session's ssh config the pane was opened through; absent means
    /// ssh's own defaults, as for every session written before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<PathBuf>,
}

fn remote_command_unknown() -> bool {
    true
}

fn is_remote_command_unknown(has_remote_command: &bool) -> bool {
    *has_remote_command
}

impl From<&crate::ssh_host::SshLaunch> for PaneSshSnapshot {
    fn from(launch: &crate::ssh_host::SshLaunch) -> Self {
        Self {
            host: launch.host.clone(),
            control_path: launch.control_path.clone(),
            has_remote_command: launch.has_remote_command,
            config: launch.config.clone(),
        }
    }
}

impl PaneSshSnapshot {
    /// `None` when the stored host is not a destination herdr would hand to
    /// `ssh`. Why not trust it: the session file is user-editable, and a
    /// respawn would put the value straight into `ssh`'s argv.
    // Why not persist `canonical`: it is derived from `host`, and a stored
    // copy could disagree with it after a hand edit.
    // Why refuse a relative `config` instead of dropping it: reconnecting
    // through ssh's defaults could reach another machine under the same alias.
    pub(crate) fn to_launch(&self) -> Option<crate::ssh_host::SshLaunch> {
        if self
            .config
            .as_ref()
            .is_some_and(|config| !config.is_absolute())
        {
            return None;
        }
        crate::ssh_host::SshLaunch::new(self.host.clone(), self.control_path.clone()).map(
            |launch| {
                launch
                    .with_remote_command(self.has_remote_command)
                    .with_config(self.config.clone())
            },
        )
    }
}

/// Persisted mirror of `ContainerLaunch`.
// Why not serialize `ContainerLaunch` directly: the session file is a
// contract, so its wire names must not follow renames in the container module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneContainerSnapshot {
    pub reference: PaneContainerRefSnapshot,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub shell: PaneContainerShellSnapshot,
    /// The host whose docker CLI runs the shell; absent for the local docker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<PaneSshSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneContainerRefSnapshot {
    Compose { project: String, service: String },
    Name(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneContainerShellSnapshot {
    Explicit(String),
    BashOrSh,
}

impl From<&crate::container::ContainerLaunch> for PaneContainerSnapshot {
    fn from(launch: &crate::container::ContainerLaunch) -> Self {
        use crate::container::{ContainerRef, ContainerShell};
        Self {
            reference: match &launch.reference {
                ContainerRef::Compose { project, service } => PaneContainerRefSnapshot::Compose {
                    project: project.clone(),
                    service: service.clone(),
                },
                ContainerRef::Name(name) => PaneContainerRefSnapshot::Name(name.clone()),
            },
            id: launch.id.clone(),
            workdir: launch.workdir.clone(),
            user: launch.user.clone(),
            shell: match &launch.shell {
                ContainerShell::Explicit(shell) => {
                    PaneContainerShellSnapshot::Explicit(shell.clone())
                }
                ContainerShell::BashOrSh => PaneContainerShellSnapshot::BashOrSh,
            },
            ssh: launch.ssh.as_ref().map(PaneSshSnapshot::from),
        }
    }
}

impl PaneContainerSnapshot {
    /// `None` when the stored ssh host is invalid. Why not keep the container
    /// without its host: the id belongs to the docker on that host, and
    /// running it against the local docker would hit an unrelated container.
    pub(crate) fn to_launch(&self) -> Option<crate::container::ContainerLaunch> {
        use crate::container::{ContainerRef, ContainerShell};
        let snapshot = self;
        let ssh = match &snapshot.ssh {
            Some(saved) => Some(saved.to_launch()?),
            None => None,
        };
        let reference = match &snapshot.reference {
            PaneContainerRefSnapshot::Compose { project, service } => ContainerRef::Compose {
                project: project.clone(),
                service: service.clone(),
            },
            PaneContainerRefSnapshot::Name(name) => ContainerRef::Name(name.clone()),
        };
        // Why not persist `canonical`: it is derived from `reference`, and a
        // stored copy could disagree with it after a hand edit.
        let canonical = reference.canonical();
        Some(crate::container::ContainerLaunch {
            reference,
            canonical,
            id: snapshot.id.clone(),
            workdir: snapshot.workdir.clone(),
            start_dir: None,
            user: snapshot.user.clone(),
            shell: match &snapshot.shell {
                PaneContainerShellSnapshot::Explicit(shell) => {
                    ContainerShell::Explicit(shell.clone())
                }
                PaneContainerShellSnapshot::BashOrSh => ContainerShell::BashOrSh,
            },
            ssh,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneAgentResumeSnapshot {
    pub source: String,
    pub agent: String,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneAgentSessionSnapshot {
    pub source: String,
    pub agent: String,
    pub kind: crate::agent_resume::AgentSessionRefKind,
    pub value: String,
}

#[derive(Serialize, Deserialize)]
pub struct PaneHistorySnapshot {
    pub ansi: String,
    pub lines: usize,
}

/// Serializable BSP tree.
#[derive(Serialize, Deserialize)]
pub enum LayoutSnapshot {
    Pane(u32),
    Split {
        direction: DirectionSnapshot,
        ratio: f32,
        first: Box<LayoutSnapshot>,
        second: Box<LayoutSnapshot>,
    },
}

#[derive(Serialize, Deserialize)]
pub enum DirectionSnapshot {
    Horizontal,
    Vertical,
}

impl From<LegacyWorkspaceSnapshot> for WorkspaceSnapshot {
    fn from(snap: LegacyWorkspaceSnapshot) -> Self {
        let identity_cwd = legacy_identity_cwd(&snap);
        let tab = TabSnapshot {
            custom_name: None,
            layout: snap.layout,
            panes: snap.panes,
            zoomed: snap.zoomed,
            focused: snap.focused,
            root_pane: snap.root_pane,
        };

        Self {
            id: None,
            custom_name: snap.custom_name,
            identity_cwd,
            worktree_space: None,
            public_pane_numbers: HashMap::new(),
            next_public_pane_number: 0,
            public_tab_numbers: Vec::new(),
            next_public_tab_number: 0,
            tabs: vec![tab],
            active_tab: 0,
            recording: None,
        }
    }
}

#[derive(Deserialize)]
struct RawSessionSnapshot {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    workspaces: Vec<serde_json::Value>,
    #[serde(default)]
    active: Option<usize>,
    #[serde(default)]
    selected: usize,
    #[serde(default)]
    sidebar_width: Option<u16>,
    #[serde(default)]
    sidebar_section_split: Option<f32>,
    #[serde(default)]
    collapsed_space_keys: std::collections::HashSet<String>,
}

fn migrate_snapshot(raw: RawSessionSnapshot) -> Result<SessionSnapshot, String> {
    Ok(SessionSnapshot {
        version: raw.version,
        workspaces: raw
            .workspaces
            .into_iter()
            .map(migrate_workspace)
            .collect::<Result<Vec<_>, _>>()?,
        active: raw.active,
        selected: raw.selected,
        sidebar_width: raw.sidebar_width,
        sidebar_section_split: raw.sidebar_section_split,
        collapsed_space_keys: raw.collapsed_space_keys,
    })
}

fn migrate_workspace(raw: serde_json::Value) -> Result<WorkspaceSnapshot, String> {
    if raw.get("identity_cwd").is_some() {
        return serde_json::from_value(raw).map_err(|e| e.to_string());
    }

    if raw.get("layout").is_some() {
        let legacy =
            serde_json::from_value::<LegacyWorkspaceSnapshot>(raw).map_err(|e| e.to_string())?;
        return Ok(legacy.into());
    }

    Err("workspace snapshot is neither current nor legacy format".to_string())
}

fn legacy_identity_cwd(snap: &LegacyWorkspaceSnapshot) -> PathBuf {
    let root_pane = snap
        .root_pane
        .or_else(|| first_pane_id_in_layout(&snap.layout));

    root_pane
        .and_then(|pane_id| snap.panes.get(&pane_id))
        .map(|pane| pane.cwd.clone())
        .or_else(|| {
            first_pane_id_in_layout(&snap.layout)
                .and_then(|pane_id| snap.panes.get(&pane_id))
                .map(|pane| pane.cwd.clone())
        })
        .or_else(|| {
            snap.panes
                .keys()
                .min()
                .and_then(|pane_id| snap.panes.get(pane_id))
                .map(|pane| pane.cwd.clone())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()))
}

fn first_pane_id_in_layout(layout: &LayoutSnapshot) -> Option<u32> {
    match layout {
        LayoutSnapshot::Pane(id) => Some(*id),
        LayoutSnapshot::Split { first, second, .. } => {
            first_pane_id_in_layout(first).or_else(|| first_pane_id_in_layout(second))
        }
    }
}

/// Capture the current app state into a serializable snapshot.
// Why: see the export in `persist.rs`.
#[cfg(any(unix, test))]
pub fn capture(
    workspaces: &[Workspace],
    terminals: &std::collections::HashMap<
        crate::terminal::TerminalId,
        crate::terminal::TerminalState,
    >,
    terminal_runtimes: &TerminalRuntimeRegistry,
    active: Option<usize>,
    selected: usize,
) -> SessionSnapshot {
    capture_excluding(
        workspaces,
        terminals,
        terminal_runtimes,
        active,
        selected,
        &HashSet::new(),
    )
}

/// Like [`capture`], without the panes of `excluded` terminals: their splits
/// close as if the panes had closed. A pane alone in its tab stays, as a plain
/// shell, because a tab needs a pane.
pub fn capture_excluding(
    workspaces: &[Workspace],
    terminals: &std::collections::HashMap<
        crate::terminal::TerminalId,
        crate::terminal::TerminalState,
    >,
    terminal_runtimes: &TerminalRuntimeRegistry,
    active: Option<usize>,
    selected: usize,
    excluded: &HashSet<crate::terminal::TerminalId>,
) -> SessionSnapshot {
    SessionSnapshot {
        version: SNAPSHOT_VERSION,
        workspaces: workspaces
            .iter()
            .map(|workspace| capture_workspace(workspace, terminals, terminal_runtimes, excluded))
            .collect(),
        active,
        selected,
        sidebar_width: None,
        sidebar_section_split: None,
        collapsed_space_keys: std::collections::HashSet::new(),
    }
}

fn capture_workspace(
    ws: &Workspace,
    terminals: &std::collections::HashMap<
        crate::terminal::TerminalId,
        crate::terminal::TerminalState,
    >,
    terminal_runtimes: &TerminalRuntimeRegistry,
    excluded: &HashSet<crate::terminal::TerminalId>,
) -> WorkspaceSnapshot {
    let mut dropped = HashSet::new();
    let tabs: Vec<_> = ws
        .tabs
        .iter()
        .map(|tab| capture_tab(tab, terminals, terminal_runtimes, excluded, &mut dropped))
        .collect();
    let identity_cwd = tabs
        .first()
        .and_then(|tab| tab.root_pane.and_then(|id| tab.panes.get(&id)))
        .map(|pane| pane.cwd.clone())
        .unwrap_or_else(|| ws.identity_cwd.clone());
    WorkspaceSnapshot {
        id: Some(ws.id.clone()),
        custom_name: ws.custom_name.clone(),
        identity_cwd,
        worktree_space: ws.worktree_space.clone(),
        public_pane_numbers: ws
            .public_pane_numbers
            .iter()
            .map(|(pane_id, number)| (pane_id.raw(), *number))
            .filter(|(pane_id, _)| !dropped.contains(pane_id))
            .collect(),
        next_public_pane_number: ws.next_public_pane_number,
        public_tab_numbers: ws.tabs.iter().map(|tab| tab.number).collect(),
        next_public_tab_number: ws.next_public_tab_number,
        tabs,
        active_tab: ws.active_tab,
        recording: ws.recording.as_ref().map(RecordingSnapshot::from),
    }
}

fn capture_tab(
    tab: &crate::workspace::Tab,
    terminals: &std::collections::HashMap<
        crate::terminal::TerminalId,
        crate::terminal::TerminalState,
    >,
    terminal_runtimes: &TerminalRuntimeRegistry,
    excluded: &HashSet<crate::terminal::TerminalId>,
    dropped: &mut HashSet<u32>,
) -> TabSnapshot {
    let is_excluded = |id: &crate::layout::PaneId| {
        tab.terminal_id(*id)
            .is_some_and(|terminal| excluded.contains(terminal))
    };
    let mut layout = capture_node(tab.layout.root());
    let mut kept_as_shell = HashSet::new();
    for id in tab.panes.keys().filter(|id| is_excluded(id)) {
        match without_pane(layout, id.raw()) {
            Ok(rest) => {
                layout = rest;
                dropped.insert(id.raw());
            }
            Err(alone) => {
                layout = alone;
                kept_as_shell.insert(id.raw());
            }
        }
    }
    let mut panes = HashMap::new();
    for id in tab.panes.keys() {
        if dropped.contains(&id.raw()) {
            continue;
        }
        let terminal_id = tab.terminal_id(*id);
        let terminal = terminal_id.and_then(|id| terminals.get(id));
        let cwd = terminal_id
            .and_then(|id| terminal_runtimes.get(id))
            .and_then(|runtime| runtime.cwd_for_persistence())
            .or_else(|| terminal.map(|terminal| terminal.cwd.clone()))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()));
        let label = terminal.and_then(|terminal| terminal.manual_label.clone());
        let (agent_name, managed_agent_kind) = terminal
            .filter(|terminal| !terminal.managed_agent_launch_pending())
            .map(|terminal| {
                (
                    terminal.agent_name.clone(),
                    terminal
                        .managed_agent_kind()
                        .map(|agent| crate::detect::agent_label(agent).to_string()),
                )
            })
            .unwrap_or_default();
        let launch_argv = terminal.and_then(|terminal| terminal.launch_argv.clone());
        let container = terminal
            .and_then(|terminal| terminal.container.as_ref())
            .map(PaneContainerSnapshot::from);
        let ssh = terminal
            .and_then(|terminal| terminal.ssh.as_ref())
            .map(PaneSshSnapshot::from);
        let reported_remote_cwd = terminal_id
            .and_then(|id| terminal_runtimes.get(id))
            .filter(|runtime| runtime.shell_runs_off_host())
            .and_then(|runtime| runtime.foreground_cwd());
        let remote_cwd = remote_cwd_for_persistence(reported_remote_cwd, terminal);
        let agent_session = terminal.and_then(|terminal| {
            if let Some(authority) = terminal.hook_authority.as_ref() {
                if let Some(session_ref) = authority.session_ref.as_ref() {
                    return Some(PaneAgentSessionSnapshot {
                        source: authority.source.clone(),
                        agent: authority.agent_label.clone(),
                        kind: session_ref.kind,
                        value: session_ref.value.clone(),
                    });
                }
            }
            terminal
                .persisted_agent_session
                .as_ref()
                .map(|session| PaneAgentSessionSnapshot {
                    source: session.source.clone(),
                    agent: session.agent.clone(),
                    kind: session.session_ref.kind,
                    value: session.session_ref.value.clone(),
                })
        });
        let agent_resume = terminal
            .and_then(|terminal| terminal.reported_resume())
            .map(|resume| PaneAgentResumeSnapshot {
                source: resume.source.clone(),
                agent: resume.agent.clone(),
                argv: resume.argv.clone(),
            });
        // Why: a pane kept only because its tab needs one must not start
        // its program or agent again.
        let (launch_argv, agent_resume, agent_session) = if kept_as_shell.contains(&id.raw()) {
            (None, None, None)
        } else {
            (launch_argv, agent_resume, agent_session)
        };
        panes.insert(
            id.raw(),
            PaneSnapshot {
                cwd,
                label,
                agent_name,
                managed_agent_kind,
                agent_session,
                agent_resume,
                launch_argv,
                container,
                ssh,
                remote_cwd,
                terminal_id: terminal_id.cloned(),
                recording: terminal
                    .and_then(|terminal| terminal.recording.as_ref())
                    .map(RecordingSnapshot::from),
            },
        );
    }
    let first_kept = first_pane_id_in_layout(&layout);
    let keep = |id: u32| Some(id).filter(|id| !dropped.contains(id)).or(first_kept);
    TabSnapshot {
        custom_name: tab.custom_name.clone(),
        layout,
        panes,
        zoomed: tab.zoomed,
        focused: keep(tab.layout.focused().raw()),
        root_pane: keep(tab.root_pane.raw()),
    }
}

/// `node` with the pane `id` and its split removed, the other side taking
/// the split's place. `Err` gives `node` back when `id` is its only pane.
fn without_pane(node: LayoutSnapshot, id: u32) -> Result<LayoutSnapshot, LayoutSnapshot> {
    match node {
        LayoutSnapshot::Pane(pane) if pane == id => Err(LayoutSnapshot::Pane(pane)),
        LayoutSnapshot::Pane(pane) => Ok(LayoutSnapshot::Pane(pane)),
        LayoutSnapshot::Split {
            direction,
            ratio,
            first,
            second,
        } => match (without_pane(*first, id), without_pane(*second, id)) {
            (Err(_), Ok(rest)) | (Ok(rest), Err(_)) => Ok(rest),
            (Ok(first), Ok(second)) => Ok(LayoutSnapshot::Split {
                direction,
                ratio,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (Err(first), Err(second)) => Err(LayoutSnapshot::Split {
                direction,
                ratio,
                first: Box::new(first),
                second: Box::new(second),
            }),
        },
    }
}

/// The shell's own report wins. Until one arrives (a pane still connecting,
/// one that failed to, or a shell without the integration), the pane keeps the
/// directory it was asked to open in, so the next save does not lose it.
fn remote_cwd_for_persistence(
    reported: Option<PathBuf>,
    terminal: Option<&crate::terminal::TerminalState>,
) -> Option<PathBuf> {
    reported.or_else(|| {
        terminal
            .and_then(crate::terminal::TerminalState::off_host_start_dir)
            .cloned()
    })
}

pub(super) fn layout_fingerprint(snapshot: &SessionSnapshot) -> Option<String> {
    use sha2::{Digest, Sha256};

    let mut value = serde_json::to_value(snapshot).ok()?;
    // Sets serialize as arrays; normalize their order as well as JSON object keys.
    let mut collapsed: Vec<_> = snapshot.collapsed_space_keys.iter().collect();
    collapsed.sort_unstable();
    value["collapsed_space_keys"] = serde_json::to_value(collapsed).ok()?;
    let bytes = serde_json::to_vec(&value).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
}

/// Capture pane screen history separately from the structural session snapshot.
// Why test only: session saves and live handoff both choose their panes.
#[cfg(test)]
pub fn capture_history(
    snapshot: &SessionSnapshot,
    workspaces: &[Workspace],
    terminals: &HashMap<crate::terminal::TerminalId, crate::terminal::TerminalState>,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> SessionHistorySnapshot {
    capture_history_where(snapshot, workspaces, terminals, terminal_runtimes, |_| true)
}

/// [`capture_history`] for the panes whose terminal `include` accepts; the
/// others are not read at all, since a large scrollback is costly to render.
pub fn capture_history_where(
    snapshot: &SessionSnapshot,
    workspaces: &[Workspace],
    terminals: &HashMap<crate::terminal::TerminalId, crate::terminal::TerminalState>,
    terminal_runtimes: &TerminalRuntimeRegistry,
    include: impl Fn(&crate::terminal::TerminalId) -> bool,
) -> SessionHistorySnapshot {
    SessionHistorySnapshot {
        version: SNAPSHOT_VERSION,
        layout_fingerprint: layout_fingerprint(snapshot),
        workspaces: workspaces
            .iter()
            .map(|workspace| WorkspaceHistorySnapshot {
                tabs: workspace
                    .tabs
                    .iter()
                    .map(|tab| TabHistorySnapshot {
                        panes: capture_tab_history(tab, terminals, terminal_runtimes, &include),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn capture_tab_history(
    tab: &crate::workspace::Tab,
    terminals: &HashMap<crate::terminal::TerminalId, crate::terminal::TerminalState>,
    terminal_runtimes: &TerminalRuntimeRegistry,
    include: &impl Fn(&crate::terminal::TerminalId) -> bool,
) -> HashMap<u32, PaneHistorySnapshot> {
    let mut panes = HashMap::new();
    for (id, pane) in &tab.panes {
        if !include(&pane.attached_terminal_id) {
            continue;
        }
        if let Some(history) = capture_pane_history(pane, terminals, terminal_runtimes) {
            panes.insert(id.raw(), history);
        }
    }
    panes
}

/// A pane waiting for its container or ssh connection has no runtime yet; its
/// history lives in the pending connect until the shell starts.
fn capture_pane_history(
    pane: &crate::pane::PaneState,
    terminals: &HashMap<crate::terminal::TerminalId, crate::terminal::TerminalState>,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> Option<PaneHistorySnapshot> {
    let terminal_id = &pane.attached_terminal_id;
    let ansi = match terminal_runtimes.get(terminal_id) {
        Some(runtime) => runtime.snapshot_history()?,
        None => terminals
            .get(terminal_id)?
            .pending_offhost_connect
            .as_ref()?
            .initial_history_ansi
            .clone()?,
    };
    let lines = ansi.lines().count();
    Some(PaneHistorySnapshot { ansi, lines })
}

pub(super) fn capture_node(node: &Node) -> LayoutSnapshot {
    match node {
        Node::Pane(id) => LayoutSnapshot::Pane(id.raw()),
        Node::Split {
            direction,
            ratio,
            first,
            second,
        } => LayoutSnapshot::Split {
            direction: match direction {
                Direction::Horizontal => DirectionSnapshot::Horizontal,
                Direction::Vertical => DirectionSnapshot::Vertical,
            },
            ratio: *ratio,
            first: Box::new(capture_node(first)),
            second: Box::new(capture_node(second)),
        },
    }
}

pub(super) fn parse_snapshot(content: &str) -> Result<SessionSnapshot, String> {
    let raw = serde_json::from_str::<RawSessionSnapshot>(content).map_err(|e| e.to_string())?;
    if raw.version > SNAPSHOT_VERSION {
        return Err(format!(
            "snapshot version {} is newer than supported {}",
            raw.version, SNAPSHOT_VERSION
        ));
    }
    migrate_snapshot(raw)
}

pub(super) fn parse_history_snapshot(content: &str) -> Result<SessionHistorySnapshot, String> {
    let snapshot =
        serde_json::from_str::<SessionHistorySnapshot>(content).map_err(|e| e.to_string())?;
    if snapshot.version > SNAPSHOT_VERSION {
        return Err(format!(
            "history snapshot version {} is newer than supported {}",
            snapshot.version, SNAPSHOT_VERSION
        ));
    }
    Ok(snapshot)
}

pub(super) fn snapshot_file_version(content: &str) -> Option<u32> {
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    serde_json::from_str::<Header>(content)
        .ok()
        .map(|header| header.version)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    use ratatui::layout::{Direction, Rect};

    use super::*;
    use crate::app::{AppState, Mode};
    use crate::layout::NavDirection;
    use crate::workspace::Workspace;

    fn session_fixture(name: &str) -> &'static str {
        match name {
            "current-herdr" => {
                include_str!("../../tests/fixtures/session/current-herdr-session.json")
            }
            "current-herdr-dev" => {
                include_str!("../../tests/fixtures/session/current-herdr-dev-session.json")
            }
            "legacy-pre-tabs-v2" => {
                include_str!("../../tests/fixtures/session/legacy-pre-tabs-v2.json")
            }
            other => panic!("unknown session fixture: {other}"),
        }
    }

    fn test_session_path(name: &str) -> String {
        std::env::current_dir()
            .unwrap()
            .join(name)
            .display()
            .to_string()
    }

    fn state_with_workspaces(names: &[&str]) -> AppState {
        let mut state = AppState::test_new();
        state.workspaces = names.iter().map(|name| Workspace::test_new(name)).collect();
        state.ensure_test_terminals();
        if !state.workspaces.is_empty() {
            state.active = Some(0);
            state.selected = 0;
            state.mode = Mode::Terminal;
        }
        state
    }

    fn capture_from_state(state: &AppState) -> SessionSnapshot {
        let terminal_runtimes = TerminalRuntimeRegistry::new();
        capture_from_state_with_runtimes(state, &terminal_runtimes)
    }

    fn capture_from_state_with_runtimes(
        state: &AppState,
        terminal_runtimes: &TerminalRuntimeRegistry,
    ) -> SessionSnapshot {
        capture(
            &state.workspaces,
            &state.terminals,
            terminal_runtimes,
            state.active,
            state.selected,
        )
    }

    fn capture_history_from_state_with_runtimes(
        state: &AppState,
        terminal_runtimes: &TerminalRuntimeRegistry,
    ) -> SessionHistorySnapshot {
        let snapshot = capture_from_state_with_runtimes(state, terminal_runtimes);
        capture_history(
            &snapshot,
            &state.workspaces,
            &state.terminals,
            terminal_runtimes,
        )
    }

    fn root_split_ratio(tab: &TabSnapshot) -> Option<f32> {
        match &tab.layout {
            LayoutSnapshot::Split { ratio, .. } => Some(*ratio),
            LayoutSnapshot::Pane(_) => None,
        }
    }

    #[test]
    fn managed_agent_snapshot_omits_pending_and_persists_active_ownership() {
        let mut state = state_with_workspaces(&["managed-snapshot"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let now = std::time::Instant::now();
        state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .begin_managed_agent(
                "reviewer".into(),
                crate::detect::Agent::Pi,
                now,
                std::time::Duration::ZERO,
                std::time::Duration::from_secs(1),
            );

        let pending = capture_from_state(&state);
        let pending_pane = &pending.workspaces[0].tabs[0].panes[&root.raw()];
        assert_eq!(pending_pane.agent_name, None);
        assert_eq!(pending_pane.managed_agent_kind, None);

        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(
            Some(crate::detect::Agent::Pi),
            crate::detect::AgentState::Idle,
        );
        assert!(terminal.reconcile_managed_agent_at(now, false));
        let active = capture_from_state(&state);
        let active_pane = &active.workspaces[0].tabs[0].panes[&root.raw()];
        assert_eq!(active_pane.agent_name.as_deref(), Some("reviewer"));
        assert_eq!(active_pane.managed_agent_kind.as_deref(), Some("pi"));
    }

    #[test]
    fn layout_fingerprint_survives_json_round_trip() {
        let mut snapshot = parse_snapshot(include_str!(
            "../../tests/fixtures/session/current-herdr-session.json"
        ))
        .unwrap();
        snapshot.collapsed_space_keys = ["z", "a", "m"].map(String::from).into();
        let expected = layout_fingerprint(&snapshot).unwrap();
        for _ in 0..16 {
            snapshot = parse_snapshot(&serde_json::to_string(&snapshot).unwrap()).unwrap();
            assert_eq!(
                layout_fingerprint(&snapshot).as_deref(),
                Some(expected.as_str())
            );
        }
        snapshot.workspaces.swap(0, 1);
        assert_ne!(
            layout_fingerprint(&snapshot).as_deref(),
            Some(expected.as_str())
        );
    }

    #[test]
    fn round_trip_empty_session() {
        let snap = SessionSnapshot {
            version: SNAPSHOT_VERSION,
            workspaces: vec![],
            active: None,
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
        };
        let json = serde_json::to_string(&snap).unwrap();
        let restored = parse_snapshot(&json).unwrap();
        assert!(restored.workspaces.is_empty());
        assert_eq!(restored.active, None);
        assert_eq!(restored.sidebar_width, Some(26));
        assert_eq!(restored.sidebar_section_split, Some(0.5));
    }

    #[test]
    fn round_trip_layout_snapshot() {
        let layout = LayoutSnapshot::Split {
            direction: DirectionSnapshot::Horizontal,
            ratio: 0.6,
            first: Box::new(LayoutSnapshot::Pane(0)),
            second: Box::new(LayoutSnapshot::Split {
                direction: DirectionSnapshot::Vertical,
                ratio: 0.5,
                first: Box::new(LayoutSnapshot::Pane(1)),
                second: Box::new(LayoutSnapshot::Pane(2)),
            }),
        };
        let json = serde_json::to_string(&layout).unwrap();
        let restored: LayoutSnapshot = serde_json::from_str(&json).unwrap();

        match restored {
            LayoutSnapshot::Split { ratio, .. } => assert!((ratio - 0.6).abs() < 0.01),
            _ => panic!("expected split"),
        }
    }

    #[test]
    fn round_trip_full_workspace_snapshot() {
        let mut panes = HashMap::new();
        panes.insert(
            0,
            PaneSnapshot {
                cwd: PathBuf::from("/home/can/Projects/herdr"),
                label: None,
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                launch_argv: None,
                container: None,
                ssh: None,
                remote_cwd: None,
                terminal_id: None,
                recording: None,
            },
        );
        panes.insert(
            1,
            PaneSnapshot {
                cwd: PathBuf::from("/home/can/Projects/website"),
                label: Some("website".into()),
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                launch_argv: None,
                container: None,
                ssh: None,
                remote_cwd: None,
                terminal_id: None,
                recording: None,
            },
        );

        let snap = SessionSnapshot {
            workspaces: vec![WorkspaceSnapshot {
                id: Some("wproj".to_string()),
                custom_name: Some("pi-mono".to_string()),
                identity_cwd: PathBuf::from("/home/can/Projects/herdr"),
                worktree_space: None,
                public_pane_numbers: HashMap::from([(0, 1), (1, 2)]),
                next_public_pane_number: 3,
                public_tab_numbers: vec![1],
                next_public_tab_number: 2,
                tabs: vec![TabSnapshot {
                    custom_name: Some("api".to_string()),
                    layout: LayoutSnapshot::Split {
                        direction: DirectionSnapshot::Horizontal,
                        ratio: 0.5,
                        first: Box::new(LayoutSnapshot::Pane(0)),
                        second: Box::new(LayoutSnapshot::Pane(1)),
                    },
                    panes,
                    zoomed: false,
                    focused: Some(0),
                    root_pane: Some(0),
                }],
                active_tab: 0,
                recording: None,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
            version: SNAPSHOT_VERSION,
        };

        let json = serde_json::to_string_pretty(&snap).unwrap();
        let restored = parse_snapshot(&json).unwrap();

        assert_eq!(restored.workspaces.len(), 1);
        assert_eq!(restored.workspaces[0].id.as_deref(), Some("wproj"));
        assert_eq!(
            restored.workspaces[0].custom_name.as_deref(),
            Some("pi-mono")
        );
        assert_eq!(restored.workspaces[0].tabs.len(), 1);
        assert_eq!(restored.workspaces[0].tabs[0].panes.len(), 2);
        assert_eq!(
            restored.workspaces[0].tabs[0].panes[&0].cwd,
            PathBuf::from("/home/can/Projects/herdr")
        );
        assert_eq!(
            restored.workspaces[0].tabs[0].panes[&1].label.as_deref(),
            Some("website")
        );
        assert_eq!(restored.sidebar_width, Some(26));
        assert_eq!(restored.sidebar_section_split, Some(0.5));
    }

    fn pane_snapshot_with_container(container: Option<PaneContainerSnapshot>) -> PaneSnapshot {
        PaneSnapshot {
            cwd: PathBuf::from("/home/can/Projects/shop"),
            label: None,
            agent_name: None,
            managed_agent_kind: None,
            agent_session: None,
            agent_resume: None,
            launch_argv: None,
            container,
            ssh: None,
            remote_cwd: None,
            terminal_id: None,
            recording: None,
        }
    }

    #[test]
    fn ssh_snapshot_keeps_a_checked_host_without_a_remote_command() {
        let launch = crate::ssh_host::SshLaunch::new("prod".into(), None)
            .unwrap()
            .with_remote_command(false);

        let snapshot = PaneSshSnapshot::from(&launch);
        let encoded = serde_json::to_value(&snapshot).unwrap();
        let back: PaneSshSnapshot = serde_json::from_value(encoded).unwrap();

        assert!(!back.has_remote_command);
        assert!(!back.to_launch().unwrap().has_remote_command);
    }

    #[test]
    fn ssh_snapshot_without_the_field_counts_as_having_a_remote_command() {
        let snapshot: PaneSshSnapshot =
            serde_json::from_value(serde_json::json!({ "host": "prod" })).unwrap();

        assert!(snapshot.has_remote_command);
        assert!(snapshot.to_launch().unwrap().has_remote_command);
    }

    #[test]
    fn ssh_snapshot_with_a_remote_command_serializes_as_before() {
        let launch = crate::ssh_host::SshLaunch::new("prod".into(), None).unwrap();

        let encoded = serde_json::to_value(PaneSshSnapshot::from(&launch)).unwrap();

        assert_eq!(encoded, serde_json::json!({ "host": "prod" }));
    }

    #[test]
    fn ssh_snapshot_keeps_the_session_ssh_config_of_the_pane() {
        // Why under the temp dir: the path must be absolute on every platform.
        let config = std::env::temp_dir().join("prod-config");
        let launch = crate::ssh_host::SshLaunch::new("prod".into(), None)
            .unwrap()
            .with_config(Some(config.clone()));

        let encoded = serde_json::to_value(PaneSshSnapshot::from(&launch)).unwrap();
        let back: PaneSshSnapshot = serde_json::from_value(encoded.clone()).unwrap();

        assert_eq!(encoded["config"], config.to_str().unwrap());
        assert_eq!(back.to_launch().unwrap().config, launch.config);
    }

    #[test]
    fn ssh_snapshot_with_a_relative_config_is_not_reconnected() {
        let snapshot: PaneSshSnapshot =
            serde_json::from_value(serde_json::json!({ "host": "prod", "config": "prod-config" }))
                .unwrap();

        assert_eq!(snapshot.to_launch(), None);
    }

    #[test]
    fn round_trip_preserves_pane_ssh() {
        let multiplexed = PaneSshSnapshot {
            host: "deploy@prod".into(),
            control_path: Some(PathBuf::from("/tmp/hssh-1000/abc-%C")),
            has_remote_command: true,
            config: None,
        };
        let plain = PaneSshSnapshot {
            host: "lab".into(),
            control_path: None,
            has_remote_command: true,
            config: None,
        };
        let panes = HashMap::from([
            (
                0,
                PaneSnapshot {
                    ssh: Some(multiplexed.clone()),
                    ..pane_snapshot_with_container(None)
                },
            ),
            (
                1,
                PaneSnapshot {
                    ssh: Some(plain.clone()),
                    ..pane_snapshot_with_container(None)
                },
            ),
            (2, pane_snapshot_with_container(None)),
        ]);

        let wire = |id: u32| serde_json::to_value(&panes[&id]).unwrap();
        assert_eq!(
            wire(0)["ssh"],
            serde_json::json!({"host": "deploy@prod", "control_path": "/tmp/hssh-1000/abc-%C"})
        );
        assert_eq!(wire(1)["ssh"], serde_json::json!({"host": "lab"}));
        assert!(
            wire(2).get("ssh").is_none(),
            "host panes must not grow an ssh key"
        );

        let restored: HashMap<u32, PaneSnapshot> =
            serde_json::from_str(&serde_json::to_string(&panes).unwrap()).unwrap();
        assert_eq!(restored[&0].ssh, Some(multiplexed.clone()));
        assert_eq!(restored[&1].ssh, Some(plain));
        assert_eq!(restored[&2].ssh, None);

        let launch = multiplexed.to_launch().expect("valid stored host");
        assert_eq!(launch.canonical, "prod");
        assert_eq!(PaneSshSnapshot::from(&launch), multiplexed);
    }

    #[test]
    fn pane_ssh_snapshot_drops_hosts_ssh_would_misread() {
        for host in ["-oProxyCommand=sh", "prod;id", ""] {
            let snapshot = PaneSshSnapshot {
                host: host.into(),
                control_path: None,
                has_remote_command: true,
                config: None,
            };
            assert_eq!(snapshot.to_launch(), None, "{host:?}");
        }
    }

    #[test]
    fn round_trip_preserves_pane_container() {
        let compose = PaneContainerSnapshot {
            reference: PaneContainerRefSnapshot::Compose {
                project: "shop".into(),
                service: "db".into(),
            },
            id: "0123abcd".into(),
            workdir: Some(PathBuf::from("/work")),
            user: Some("dev".into()),
            shell: PaneContainerShellSnapshot::Explicit("/bin/zsh".into()),
            ssh: None,
        };
        let named = PaneContainerSnapshot {
            reference: PaneContainerRefSnapshot::Name("scratch".into()),
            id: "4567ef".into(),
            workdir: None,
            user: None,
            shell: PaneContainerShellSnapshot::BashOrSh,
            ssh: None,
        };
        let panes = HashMap::from([
            (0, pane_snapshot_with_container(Some(compose.clone()))),
            (1, pane_snapshot_with_container(Some(named.clone()))),
            (2, pane_snapshot_with_container(None)),
        ]);

        let wire = |id: u32| serde_json::to_value(&panes[&id]).unwrap();
        assert_eq!(
            wire(0)["container"],
            serde_json::json!({
                "reference": {"compose": {"project": "shop", "service": "db"}},
                "id": "0123abcd",
                "workdir": "/work",
                "user": "dev",
                "shell": {"explicit": "/bin/zsh"},
            })
        );
        assert_eq!(
            wire(1)["container"],
            serde_json::json!({
                "reference": {"name": "scratch"},
                "id": "4567ef",
                "shell": "bash_or_sh",
            })
        );
        assert!(
            wire(2).get("container").is_none(),
            "host panes must not grow a container key"
        );
        for id in [0, 1] {
            assert!(
                wire(id)["container"].get("ssh").is_none(),
                "local container panes must not grow an ssh key"
            );
        }

        let restored: HashMap<u32, PaneSnapshot> =
            serde_json::from_str(&serde_json::to_string(&panes).unwrap()).unwrap();
        assert_eq!(restored[&0].container, Some(compose.clone()));
        assert_eq!(restored[&1].container, Some(named));
        assert_eq!(restored[&2].container, None);

        let launch = compose.to_launch().expect("valid container snapshot");
        assert_eq!(launch.canonical, "shop/db");
        assert_eq!(PaneContainerSnapshot::from(&launch), compose);
    }

    #[test]
    fn round_trip_preserves_container_pane_on_an_ssh_host() {
        let remote = PaneContainerSnapshot {
            reference: PaneContainerRefSnapshot::Name("scratch".into()),
            id: "4567ef".into(),
            workdir: Some("/srv".into()),
            user: None,
            shell: PaneContainerShellSnapshot::BashOrSh,
            ssh: Some(PaneSshSnapshot {
                host: "deploy@prod".into(),
                control_path: Some("/tmp/hssh-1/abc-%C".into()),
                has_remote_command: true,
                config: None,
            }),
        };
        let panes = HashMap::from([(0, pane_snapshot_with_container(Some(remote.clone())))]);

        let wire = serde_json::to_value(&panes[&0]).unwrap();
        assert_eq!(
            wire["container"]["ssh"],
            serde_json::json!({"host": "deploy@prod", "control_path": "/tmp/hssh-1/abc-%C"})
        );
        assert!(
            wire.get("ssh").is_none(),
            "the pane itself runs no ssh login, so only the container carries the host"
        );

        let restored: HashMap<u32, PaneSnapshot> =
            serde_json::from_str(&serde_json::to_string(&panes).unwrap()).unwrap();
        assert_eq!(restored[&0].container, Some(remote.clone()));
        let launch = remote.to_launch().expect("valid remote container snapshot");
        assert_eq!(
            launch.ssh.as_ref().map(|ssh| ssh.canonical.as_str()),
            Some("prod")
        );
        assert_eq!(PaneContainerSnapshot::from(&launch), remote);
    }

    #[test]
    fn container_snapshot_with_an_invalid_ssh_host_has_no_launch() {
        for host in ["-oProxyCommand=sh", "prod;id", ""] {
            let snapshot = PaneContainerSnapshot {
                reference: PaneContainerRefSnapshot::Name("scratch".into()),
                id: "4567ef".into(),
                workdir: None,
                user: None,
                shell: PaneContainerShellSnapshot::BashOrSh,
                ssh: Some(PaneSshSnapshot {
                    host: host.into(),
                    control_path: None,
                    has_remote_command: true,
                    config: None,
                }),
            };
            assert_eq!(snapshot.to_launch(), None, "{host:?}");
        }
    }

    #[test]
    fn current_session_fixture_parses() {
        let snap = parse_snapshot(session_fixture("current-herdr")).unwrap();

        assert_eq!(snap.version, 3);
        assert_eq!(snap.workspaces.len(), 2);
        assert_eq!(snap.active, Some(0));
        assert_eq!(snap.selected, 0);
        assert_eq!(snap.sidebar_width, None);
        assert_eq!(snap.sidebar_section_split, None);
        assert_eq!(snap.workspaces[0].tabs.len(), 2);
        assert_eq!(
            snap.workspaces[1].identity_cwd,
            PathBuf::from("/home/test/projects/project-b")
        );
    }

    #[test]
    fn current_dev_session_fixture_parses_additive_fields() {
        let snap = parse_snapshot(session_fixture("current-herdr-dev")).unwrap();

        assert_eq!(snap.version, 3);
        assert_eq!(snap.workspaces.len(), 2);
        assert_eq!(snap.sidebar_section_split, Some(0.4));
        assert_eq!(snap.workspaces[0].active_tab, 1);
        assert_eq!(snap.workspaces[1].tabs[0].panes.len(), 2);
        assert_eq!(snap.workspaces[1].tabs[0].panes[&6].container, None);
        let container = snap.workspaces[1].tabs[0].panes[&7]
            .container
            .as_ref()
            .expect("container pane should parse");
        assert_eq!(
            container.reference,
            PaneContainerRefSnapshot::Compose {
                project: "project-a".into(),
                service: "app".into(),
            }
        );
        assert_eq!(container.workdir.as_deref(), Some("/work".as_ref()));
        assert_eq!(container.shell, PaneContainerShellSnapshot::BashOrSh);
        assert_eq!(snap.workspaces[0].tabs[0].panes[&1].ssh, None);
        assert_eq!(
            snap.workspaces[0].tabs[1].panes[&2].ssh,
            Some(PaneSshSnapshot {
                host: "deploy@prod".into(),
                control_path: Some("/tmp/hssh-1000/0123456789abcdef01234567-%C".into()),
                has_remote_command: true,
                config: None,
            })
        );
    }

    #[test]
    fn old_snapshot_defaults_sidebar_fields() {
        let json = serde_json::json!({
            "version": SNAPSHOT_VERSION,
            "workspaces": [],
            "active": null,
            "selected": 0
        })
        .to_string();

        let restored = parse_snapshot(&json).unwrap();

        assert_eq!(restored.sidebar_width, None);
        assert_eq!(restored.sidebar_section_split, None);
    }

    #[test]
    fn old_pane_snapshot_with_embedded_history_is_ignored() {
        let json = serde_json::json!({
            "version": SNAPSHOT_VERSION,
            "workspaces": [{
                "id": "wtest",
                "identity_cwd": "/tmp",
                "tabs": [{
                    "layout": { "Pane": 0 },
                    "panes": {
                        "0": {
                            "cwd": "/tmp",
                            "history": {
                                "ansi": "legacy-secret",
                                "lines": 1
                            }
                        }
                    },
                    "zoomed": false,
                    "focused": 0,
                    "root_pane": 0
                }],
                "active_tab": 0
            }],
            "active": 0,
            "selected": 0
        })
        .to_string();

        let restored = parse_snapshot(&json).unwrap();

        let encoded = serde_json::to_string(&restored).unwrap();
        assert!(!encoded.contains("legacy-secret"));
        assert!(!encoded.contains("\"history\""));
    }

    #[test]
    fn legacy_workspace_snapshot_migrates_to_single_tab() {
        let snap = parse_snapshot(session_fixture("legacy-pre-tabs-v2")).unwrap();
        let ws = &snap.workspaces[0];

        assert_eq!(snap.version, 2);
        assert_eq!(snap.workspaces.len(), 1);
        assert_eq!(ws.custom_name.as_deref(), Some("legacy"));
        assert_eq!(ws.identity_cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(ws.active_tab, 0);
        assert_eq!(ws.tabs.len(), 1);
        assert_eq!(ws.tabs[0].focused, Some(1));
        assert_eq!(ws.tabs[0].root_pane, Some(0));
        assert_eq!(ws.tabs[0].panes[&0].cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(ws.tabs[0].panes[&1].cwd, PathBuf::from("/tmp/herdr"));
    }

    #[test]
    fn capture_contract_tracks_workspace_order_active_and_selected() {
        let mut state = state_with_workspaces(&["a", "b", "c"]);
        state.active = Some(1);
        state.selected = 2;

        state.move_workspace(1, 0);

        let snapshot = capture_from_state(&state);
        let ids: Vec<_> = state.workspaces.iter().map(|ws| ws.id.clone()).collect();
        let captured_ids: Vec<_> = snapshot
            .workspaces
            .iter()
            .map(|ws| ws.id.clone().unwrap())
            .collect();
        assert_eq!(captured_ids, ids);
        assert_eq!(snapshot.active, state.active);
        assert_eq!(snapshot.selected, state.selected);
    }

    #[test]
    fn capture_contract_records_each_pane_terminal_id() {
        let state = state_with_workspaces(&["a"]);

        let snapshot = capture_from_state(&state);

        let tab = &state.workspaces[0].tabs[0];
        let expected = tab.terminal_id(tab.root_pane).cloned();
        let pane = snapshot.workspaces[0].tabs[0]
            .panes
            .values()
            .next()
            .unwrap();
        assert!(expected.is_some());
        assert_eq!(pane.terminal_id, expected);
    }

    #[test]
    fn capture_contract_tracks_workspace_and_tab_names_and_active_tab() {
        let mut state = state_with_workspaces(&["one"]);
        state.workspaces[0].set_custom_name("renamed-workspace".into());
        let second_tab = state.workspaces[0].test_add_tab(Some("logs"));
        state.workspaces[0].switch_tab(second_tab);
        state.workspaces[0].tabs[0].set_custom_name("main".into());

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        assert_eq!(workspace.custom_name.as_deref(), Some("renamed-workspace"));
        assert_eq!(workspace.active_tab, second_tab);
        assert_eq!(workspace.tabs[0].custom_name.as_deref(), Some("main"));
        assert_eq!(workspace.tabs[1].custom_name.as_deref(), Some("logs"));
    }

    #[test]
    fn capture_contract_tracks_workspace_closure() {
        let mut state = state_with_workspaces(&["one", "two"]);
        state.selected = 1;
        state.active = Some(1);

        state.close_selected_workspace();

        let snapshot = capture_from_state(&state);
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.workspaces[0].custom_name.as_deref(), Some("one"));
        assert_eq!(snapshot.active, Some(0));
        assert_eq!(snapshot.selected, 0);
    }

    #[test]
    fn capture_contract_omits_legacy_server_chrome_state() {
        let state = state_with_workspaces(&["one"]);

        let snapshot = capture_from_state(&state);
        assert_eq!(snapshot.sidebar_width, None);
        assert_eq!(snapshot.sidebar_section_split, None);
        assert!(snapshot.collapsed_space_keys.is_empty());
    }

    #[test]
    fn capture_contract_tracks_worktree_space_membership() {
        let mut state = state_with_workspaces(&["main"]);
        state.workspaces[0].worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo-key".into(),
            label: "herdr".into(),
            repo_root: PathBuf::from("/repo/herdr"),
            checkout_path: PathBuf::from("/repo/herdr/worktree-a"),
            is_linked_worktree: true,
        });

        let snapshot = capture_from_state(&state);

        assert_eq!(
            snapshot.workspaces[0].worktree_space,
            state.workspaces[0].worktree_space
        );
    }

    #[test]
    fn capture_contract_tracks_layout_focus_zoom_and_root_pane() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        state.workspaces[0].tabs[0].layout.focus_pane(second);
        state.toggle_zoom();

        let snapshot = capture_from_state(&state);
        let tab = &snapshot.workspaces[0].tabs[0];
        assert!(matches!(tab.layout, LayoutSnapshot::Split { .. }));
        assert_eq!(tab.focused, Some(second.raw()));
        assert_eq!(tab.root_pane, Some(root.raw()));
        assert!(tab.zoomed);
        assert_eq!(tab.panes.len(), 2);
    }

    fn capture_without(state: &AppState, excluded: &[crate::layout::PaneId]) -> SessionSnapshot {
        let terminals: HashSet<crate::terminal::TerminalId> = excluded
            .iter()
            .filter_map(|pane| state.terminal_id_for_pane(0, *pane))
            .collect();
        capture_excluding(
            &state.workspaces,
            &state.terminals,
            &TerminalRuntimeRegistry::new(),
            state.active,
            state.selected,
            &terminals,
        )
    }

    #[test]
    fn an_excluded_pane_is_left_out_with_its_split() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let assist = state.workspaces[0].test_split(Direction::Horizontal);
        state.workspaces[0].tabs[0].layout.focus_pane(assist);

        let snapshot = capture_without(&state, &[assist]);

        let workspace = &snapshot.workspaces[0];
        let tab = &workspace.tabs[0];
        assert!(matches!(tab.layout, LayoutSnapshot::Pane(id) if id == root.raw()));
        assert_eq!(tab.panes.keys().copied().collect::<Vec<_>>(), [root.raw()]);
        assert_eq!(tab.focused, Some(root.raw()));
        assert!(!workspace.public_pane_numbers.contains_key(&assist.raw()));
    }

    #[test]
    fn an_excluded_root_pane_hands_the_root_to_the_pane_that_stays() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let other = state.workspaces[0].test_split(Direction::Horizontal);

        let snapshot = capture_without(&state, &[root]);

        assert_eq!(snapshot.workspaces[0].tabs[0].root_pane, Some(other.raw()));
    }

    #[test]
    fn an_excluded_pane_alone_in_its_tab_stays_as_a_plain_shell() {
        let mut state = state_with_workspaces(&["one"]);
        let only = state.workspaces[0].tabs[0].root_pane;
        let terminal = state.terminal_id_for_pane(0, only).unwrap();
        state.terminals.get_mut(&terminal).unwrap().launch_argv =
            Some(vec!["claude".into(), "ask".into()]);

        let snapshot = capture_without(&state, &[only]);

        let pane = &snapshot.workspaces[0].tabs[0].panes[&only.raw()];
        assert_eq!(pane.launch_argv, None);
        assert!(pane.agent_resume.is_none());
    }

    #[test]
    fn capture_contract_tracks_focus_navigation() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        crate::ui::compute_view_with_runtime_registry(
            &mut state,
            &crate::terminal::TerminalRuntimeRegistry::new(),
            Rect::new(0, 0, 106, 20),
        );

        state.navigate_pane(NavDirection::Right);

        let snapshot = capture_from_state(&state);
        assert_eq!(snapshot.workspaces[0].tabs[0].focused, Some(second.raw()));
        assert_ne!(snapshot.workspaces[0].tabs[0].focused, Some(root.raw()));
    }

    #[test]
    fn capture_contract_tracks_resize_ratio_changes() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.workspaces[0].test_split(Direction::Horizontal);
        state.workspaces[0].layout.focus_pane(root);
        crate::ui::compute_view_with_runtime_registry(
            &mut state,
            &crate::terminal::TerminalRuntimeRegistry::new(),
            Rect::new(0, 0, 106, 20),
        );
        let before = capture_from_state(&state);

        state.resize_pane(NavDirection::Right);

        let after = capture_from_state(&state);
        let before_ratio = root_split_ratio(&before.workspaces[0].tabs[0]).unwrap();
        let after_ratio = root_split_ratio(&after.workspaces[0].tabs[0]).unwrap();
        assert_ne!(before_ratio, after_ratio);
    }

    #[test]
    fn capture_contract_tracks_tab_closure() {
        let mut state = state_with_workspaces(&["one"]);
        let second_tab = state.workspaces[0].test_add_tab(Some("logs"));
        state.switch_tab(second_tab);

        state.close_tab();

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        assert_eq!(workspace.tabs.len(), 1);
        assert_eq!(workspace.active_tab, 0);
        assert!(workspace.tabs[0].custom_name.is_none());
    }

    #[test]
    fn capture_contract_tracks_pane_closure() {
        let mut state = state_with_workspaces(&["one"]);
        state.workspaces[0].test_split(Direction::Horizontal);

        state.close_pane();

        let snapshot = capture_from_state(&state);
        let tab = &snapshot.workspaces[0].tabs[0];
        assert_eq!(tab.panes.len(), 1);
        assert!(matches!(tab.layout, LayoutSnapshot::Pane(_)));
        assert!(!tab.zoomed);
    }

    #[test]
    fn capture_contract_tracks_public_id_counters() {
        let mut state = state_with_workspaces(&["one"]);
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        let third = state.workspaces[0].test_split(Direction::Vertical);
        let second_tab = state.workspaces[0].test_add_tab(None);

        state.workspaces[0].close_pane(second);

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        assert_eq!(
            workspace.public_pane_numbers,
            HashMap::from([
                (state.workspaces[0].tabs[0].root_pane.raw(), 1),
                (third.raw(), 3),
                (state.workspaces[0].tabs[second_tab].root_pane.raw(), 4),
            ])
        );
        assert_eq!(workspace.next_public_pane_number, 5);
        assert_eq!(workspace.public_tab_numbers, vec![1, 2]);
        assert_eq!(workspace.next_public_tab_number, 3);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn capture_prefers_live_shell_cwd_and_keeps_it_after_exit() {
        let old = std::env::current_dir().unwrap();
        let new = std::env::temp_dir().join(format!(
            "herdr-persist-cwd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&new).unwrap();
        let new = std::fs::canonicalize(new).unwrap();
        let mut state = AppState::test_new();
        state.workspaces = vec![Workspace::test_new("cwd-source")];
        state.workspaces[0].identity_cwd = old.clone();
        state.active = Some(0);
        state.ensure_test_terminals();
        let pane_id = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].terminal_id(pane_id).unwrap().clone();
        let (events, _rx) = tokio::sync::mpsc::channel(32);
        let runtime = crate::terminal::TerminalRuntime::spawn(
            pane_id,
            24,
            80,
            old.clone(),
            0,
            Default::default(),
            None,
            crate::pane::PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::NonLogin),
            &crate::pane::PaneLaunchEnv::default(),
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        )
        .unwrap();
        let pid = runtime.child_pid().unwrap();
        runtime
            .try_send_bytes(bytes::Bytes::from(format!(
                "cd '{}'; printf '\\033]7;file://{}\\007'; exec sleep 30\n",
                new.display(),
                old.display()
            )))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while (crate::platform::process_cwd(pid).as_ref() != Some(&new)
            || runtime.cwd().as_ref() != Some(&old))
            && std::time::Instant::now() < deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(crate::platform::process_cwd(pid), Some(new.clone()));
        assert_eq!(
            runtime.cwd(),
            Some(old.clone()),
            "existing reported-cwd accessor is unchanged"
        );
        let mut runtimes = TerminalRuntimeRegistry::new();
        runtimes.insert(terminal_id, runtime);
        let before = capture_from_state_with_runtimes(&state, &runtimes);
        assert_eq!(
            before.workspaces[0].tabs[0]
                .panes
                .values()
                .next()
                .unwrap()
                .cwd,
            new
        );
        assert_eq!(before.workspaces[0].identity_cwd, new);
        assert_eq!(runtimes.values().next().unwrap().cwd(), Some(old.clone()));
        crate::platform::signal_processes(&[pid], crate::platform::Signal::Kill);
        let exit_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while crate::platform::process_cwd(pid).is_some()
            && std::time::Instant::now() < exit_deadline
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(crate::platform::process_cwd(pid).is_none());
        let after = capture_from_state_with_runtimes(&state, &runtimes);
        assert_eq!(
            after.workspaces[0].tabs[0]
                .panes
                .values()
                .next()
                .unwrap()
                .cwd,
            new
        );
        assert_eq!(after.workspaces[0].identity_cwd, new);
        assert_eq!(runtimes.values().next().unwrap().cwd(), Some(old));
        for (_, runtime) in runtimes.drain() {
            runtime.shutdown();
        }
        std::fs::remove_dir(new).unwrap();
    }

    #[test]
    fn capture_contract_tracks_workspace_identity_and_pane_cwds() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.workspaces[0].identity_cwd = PathBuf::from("/tmp/pion");
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        let root_terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state.terminals.get_mut(&root_terminal_id).unwrap().cwd = PathBuf::from("/tmp/pion");
        let second_terminal_id = state.workspaces[0].tabs[0].panes[&second]
            .attached_terminal_id
            .clone();
        state.terminals.get_mut(&second_terminal_id).unwrap().cwd = PathBuf::from("/tmp/herdr");

        let snapshot = capture_from_state(&state);
        let workspace = &snapshot.workspaces[0];
        let tab = &workspace.tabs[0];
        assert_eq!(workspace.identity_cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(tab.panes[&root.raw()].cwd, PathBuf::from("/tmp/pion"));
        assert_eq!(tab.panes[&second.raw()].cwd, PathBuf::from("/tmp/herdr"));
    }

    #[tokio::test]
    async fn capture_contract_tracks_pane_history_from_runtime() {
        let state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let mut terminal_runtimes = TerminalRuntimeRegistry::new();
        terminal_runtimes.insert(
            terminal_id,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                20,
                3,
                4096,
                b"alpha\r\nbeta\r\ngamma\r\n",
            ),
        );

        let snapshot = capture_from_state_with_runtimes(&state, &terminal_runtimes);
        let encoded = serde_json::to_string(&snapshot).unwrap();
        assert!(!encoded.contains("alpha"));
        assert!(!encoded.contains("\"history\""));

        let history_snapshot = capture_history_from_state_with_runtimes(&state, &terminal_runtimes);
        let history = &history_snapshot.workspaces[0].tabs[0].panes[&root.raw()];

        assert!(history.ansi.contains("alpha"));
        assert!(history.ansi.contains("gamma"));
        assert!(history.lines >= 3);
    }

    #[test]
    fn history_of_a_pane_waiting_for_its_connection_is_the_pending_history() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .pending_offhost_connect = Some(crate::terminal::PendingOffHostConnect {
            initial_history_ansi: Some("alpha\r\nbeta\r\n".into()),
            resolving: true,
        });

        let history_snapshot =
            capture_history_from_state_with_runtimes(&state, &TerminalRuntimeRegistry::new());
        let history = &history_snapshot.workspaces[0].tabs[0].panes[&root.raw()];

        assert_eq!(history.ansi, "alpha\r\nbeta\r\n");
        assert_eq!(history.lines, 2);
    }

    #[tokio::test]
    async fn capture_contract_tracks_history_for_each_pane() {
        let mut state = state_with_workspaces(&["one"]);
        let first = state.workspaces[0].tabs[0].root_pane;
        let second = state.workspaces[0].test_split(Direction::Horizontal);
        let first_terminal_id = state.workspaces[0].tabs[0].panes[&first]
            .attached_terminal_id
            .clone();
        let second_terminal_id = state.workspaces[0].tabs[0].panes[&second]
            .attached_terminal_id
            .clone();
        let mut terminal_runtimes = TerminalRuntimeRegistry::new();
        terminal_runtimes.insert(
            first_terminal_id,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                20,
                3,
                4096,
                b"first-pane-history\r\n",
            ),
        );
        terminal_runtimes.insert(
            second_terminal_id,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(
                20,
                3,
                4096,
                b"second-pane-history\r\n",
            ),
        );

        let snapshot = capture_from_state_with_runtimes(&state, &terminal_runtimes);
        let encoded = serde_json::to_string(&snapshot).unwrap();
        assert!(!encoded.contains("first-pane-history"));
        assert!(!encoded.contains("second-pane-history"));

        let history_snapshot = capture_history_from_state_with_runtimes(&state, &terminal_runtimes);
        let tab = &history_snapshot.workspaces[0].tabs[0];
        let first_history = &tab.panes[&first.raw()];
        let second_history = &tab.panes[&second.raw()];

        assert!(first_history.ansi.contains("first-pane-history"));
        assert!(second_history.ansi.contains("second-pane-history"));
    }

    #[test]
    fn capture_contract_tracks_hook_authority_agent_session() {
        let mut state = state_with_workspaces(&["one"]);
        let session_path = test_session_path("pi-session.jsonl");
        let root = state.workspaces[0].tabs[0].root_pane;
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_detected_state(
            Some(crate::detect::Agent::Pi),
            crate::detect::AgentState::Idle,
        );
        terminal.set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
            source: "herdr:pi".into(),
            agent: "pi".into(),
            session_ref: crate::agent_resume::AgentSessionRef::path(session_path.clone()).unwrap(),
        });
        terminal.set_hook_authority_with_session_ref(
            "herdr:pi".into(),
            "pi".into(),
            crate::detect::AgentState::Working,
            None,
            crate::agent_resume::AgentSessionRef::path(session_path.clone()),
            Some(20),
        );

        let snapshot = capture_from_state(&state);
        let agent_session = snapshot.workspaces[0].tabs[0].panes[&root.raw()]
            .agent_session
            .as_ref()
            .expect("agent session should be captured");

        assert_eq!(agent_session.source, "herdr:pi");
        assert_eq!(agent_session.agent, "pi");
        assert_eq!(
            agent_session.kind,
            crate::agent_resume::AgentSessionRefKind::Path
        );
        assert_eq!(agent_session.value, session_path);
    }

    #[test]
    fn capture_contract_includes_reported_agent_resume() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        let terminal = state.terminals.get_mut(&terminal_id).unwrap();
        terminal.set_hook_authority(
            "prime-agent".into(),
            "prime-agent".into(),
            crate::detect::AgentState::Idle,
            None,
            Some(1),
        );
        assert!(terminal.record_reported_resume(
            "prime-agent",
            "prime-agent",
            Some(1),
            vec!["prime-agent".into(), "--resume".into(), "a".into()],
        ));

        let snapshot = capture_from_state(&state);
        let resume = snapshot.workspaces[0].tabs[0].panes[&root.raw()]
            .agent_resume
            .as_ref()
            .expect("reported resume should be captured");

        assert_eq!(resume.source, "prime-agent");
        assert_eq!(resume.agent, "prime-agent");
        assert_eq!(resume.argv, vec!["prime-agent", "--resume", "a"]);
    }

    #[test]
    fn capture_contract_tracks_pane_container() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let host = state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        let launch = crate::container::ContainerLaunch {
            reference: crate::container::ContainerRef::Compose {
                project: "shop".into(),
                service: "db".into(),
            },
            canonical: "shop/db".into(),
            id: "0123abcd".into(),
            start_dir: None,
            workdir: Some(PathBuf::from("/work")),
            user: Some("dev".into()),
            shell: crate::container::ContainerShell::BashOrSh,
            ssh: None,
        };
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state.terminals.get_mut(&terminal_id).unwrap().container = Some(launch.clone());

        let snapshot = capture_from_state(&state);
        let panes = &snapshot.workspaces[0].tabs[0].panes;
        let captured = panes[&root.raw()]
            .container
            .as_ref()
            .expect("container launch should be captured");
        assert_eq!(captured.to_launch(), Some(launch.clone()));
        assert_eq!(panes[&host.raw()].container, None);
    }

    #[test]
    fn capture_contract_tracks_pane_ssh() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let host = state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        let launch = crate::ssh_host::SshLaunch::new(
            "deploy@prod".into(),
            Some(PathBuf::from("/tmp/hssh-1000/abc-%C")),
        )
        .expect("valid destination");
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state.terminals.get_mut(&terminal_id).unwrap().ssh = Some(launch.clone());

        let snapshot = capture_from_state(&state);
        let panes = &snapshot.workspaces[0].tabs[0].panes;
        let captured = panes[&root.raw()]
            .ssh
            .as_ref()
            .expect("ssh launch should be captured");
        assert_eq!(captured.to_launch(), Some(launch));
        assert_eq!(panes[&host.raw()].ssh, None);
        assert_eq!(panes[&root.raw()].container, None);
    }

    #[test]
    fn capture_keeps_the_remote_start_dir_of_an_off_host_pane_that_is_not_running() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        let host = state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        let launch = crate::ssh_host::SshLaunch::new("prod".into(), None)
            .expect("valid destination")
            .with_start_dir(Some("/srv/app".into()));
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state.terminals.get_mut(&terminal_id).unwrap().ssh = Some(launch);

        let snapshot = capture_from_state(&state);
        let panes = &snapshot.workspaces[0].tabs[0].panes;

        assert_eq!(
            panes[&root.raw()].remote_cwd,
            Some(PathBuf::from("/srv/app"))
        );
        assert_eq!(panes[&host.raw()].remote_cwd, None);
    }

    #[test]
    fn remote_cwd_prefers_the_shell_report_over_the_directory_it_opened_in() {
        let terminal = crate::terminal::TerminalState::new(
            crate::terminal::TerminalId::alloc(),
            "/host".into(),
        )
        .with_ssh(
            crate::ssh_host::SshLaunch::new("prod".into(), None)
                .unwrap()
                .with_start_dir(Some("/srv/app".into())),
        );

        assert_eq!(
            remote_cwd_for_persistence(Some("/srv/app/logs".into()), Some(&terminal)),
            Some(PathBuf::from("/srv/app/logs"))
        );
        assert_eq!(
            remote_cwd_for_persistence(None, Some(&terminal)),
            Some(PathBuf::from("/srv/app")),
            "a shell that has not reported yet keeps the directory it opened in"
        );
    }

    #[test]
    fn pane_snapshot_without_remote_cwd_reads_and_writes_as_before() {
        let decoded: PaneSnapshot =
            serde_json::from_value(serde_json::json!({ "cwd": "/host" })).unwrap();

        assert_eq!(decoded.remote_cwd, None);
        assert_eq!(
            serde_json::to_value(&decoded).unwrap(),
            serde_json::json!({ "cwd": "/host" })
        );
    }

    #[test]
    fn capture_contract_preserves_restored_agent_session() {
        let mut state = state_with_workspaces(&["one"]);
        let root = state.workspaces[0].tabs[0].root_pane;
        state.ensure_test_terminals();
        let terminal_id = state.workspaces[0].tabs[0].panes[&root]
            .attached_terminal_id
            .clone();
        state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .set_persisted_agent_session(crate::agent_resume::PersistedAgentSession {
                source: "herdr:opencode".into(),
                agent: "opencode".into(),
                session_ref: crate::agent_resume::AgentSessionRef::id("opencode-session").unwrap(),
            });

        let snapshot = capture_from_state(&state);
        let agent_session = snapshot.workspaces[0].tabs[0].panes[&root.raw()]
            .agent_session
            .as_ref()
            .expect("persisted agent session should be captured");

        assert_eq!(agent_session.source, "herdr:opencode");
        assert_eq!(agent_session.agent, "opencode");
        assert_eq!(
            agent_session.kind,
            crate::agent_resume::AgentSessionRefKind::Id
        );
        assert_eq!(agent_session.value, "opencode-session");
    }

    #[test]
    fn old_unversioned_snapshot_loads_as_version_0() {
        let json = r#"{"workspaces":[],"active":null,"selected":0}"#;
        let snap = parse_snapshot(json).unwrap();
        assert_eq!(snap.version, 0);
    }

    #[test]
    fn future_version_is_rejected() {
        let json = r#"{"version":999,"workspaces":[],"active":null,"selected":0}"#;
        assert!(parse_snapshot(json).is_err());
    }

    #[test]
    fn active_tab_default_is_zero() {
        let json = r#"{"custom_name":"test","identity_cwd":"/tmp","tabs":[]}"#;
        let ws: WorkspaceSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(ws.active_tab, 0);
    }

    #[test]
    fn snapshot_parsing_preserves_missing_cwd() {
        let mut panes = HashMap::new();
        panes.insert(
            0,
            PaneSnapshot {
                cwd: PathBuf::from("/tmp/this-directory-does-not-exist-for-herdr-test"),
                label: None,
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                launch_argv: None,
                container: None,
                ssh: None,
                remote_cwd: None,
                terminal_id: None,
                recording: None,
            },
        );
        panes.insert(
            1,
            PaneSnapshot {
                cwd: std::env::var("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| PathBuf::from("/tmp")),
                label: None,
                agent_name: None,
                managed_agent_kind: None,
                agent_session: None,
                agent_resume: None,
                launch_argv: None,
                container: None,
                ssh: None,
                remote_cwd: None,
                terminal_id: None,
                recording: None,
            },
        );

        let snap = SessionSnapshot {
            version: SNAPSHOT_VERSION,
            workspaces: vec![WorkspaceSnapshot {
                id: Some("test-ws".to_string()),
                custom_name: Some("fallback test".to_string()),
                identity_cwd: PathBuf::from("/tmp"),
                worktree_space: None,
                public_pane_numbers: HashMap::new(),
                next_public_pane_number: 0,
                public_tab_numbers: Vec::new(),
                next_public_tab_number: 0,
                tabs: vec![TabSnapshot {
                    custom_name: None,
                    layout: LayoutSnapshot::Split {
                        direction: DirectionSnapshot::Horizontal,
                        ratio: 0.5,
                        first: Box::new(LayoutSnapshot::Pane(0)),
                        second: Box::new(LayoutSnapshot::Pane(1)),
                    },
                    panes,
                    zoomed: false,
                    focused: Some(0),
                    root_pane: Some(0),
                }],
                active_tab: 0,
                recording: None,
            }],
            active: Some(0),
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
        };

        let json = serde_json::to_string(&snap).unwrap();
        let restored = parse_snapshot(&json).unwrap();
        assert_eq!(restored.workspaces.len(), 1);
        assert_eq!(
            restored.workspaces[0].tabs[0].panes[&0].cwd,
            PathBuf::from("/tmp/this-directory-does-not-exist-for-herdr-test")
        );
    }
}
