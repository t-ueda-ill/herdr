//! Internal app events delivered via channel.
//!
//! Background tasks (PTY child watchers, future hook listeners, etc.) send
//! events to the main loop through this channel. No polling needed.

use std::time::Instant;

use crate::detect::{Agent, AgentState, ProgramStatus};
use crate::layout::PaneId;
use crate::workspace::{GitStatusCacheEntry, WorkspaceGitStatus};

#[derive(Debug)]
pub struct ApiWorktreeAddRequest {
    pub id: String,
    pub operation_id: u64,
    pub checkout_key: std::path::PathBuf,
    pub source_workspace_id: Option<String>,
    pub source_existing_membership: Option<crate::workspace::WorktreeSpaceMembership>,
    pub source_checkout_path: std::path::PathBuf,
    pub source_repo_root: std::path::PathBuf,
    pub repo_key: String,
    pub repo_name: String,
    pub label: Option<String>,
    pub focus: bool,
    pub respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug)]
pub struct WorktreeAddResult {
    pub path: std::path::PathBuf,
    pub api_request: Option<ApiWorktreeAddRequest>,
    pub result: Result<(), String>,
}

#[derive(Debug)]
pub struct ApiWorktreeRemoveRequest {
    pub id: String,
    pub operation_id: u64,
    pub checkout_key: std::path::PathBuf,
    pub shutdown_panes: Vec<crate::layout::PaneId>,
    pub respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug)]
pub struct WorktreeRemoveResult {
    pub workspace_id: String,
    pub path: std::path::PathBuf,
    pub workspace: Option<Box<crate::api::schema::WorkspaceInfo>>,
    pub worktree: Option<Box<crate::api::schema::WorktreeInfo>>,
    pub forced: bool,
    pub api_request: Option<ApiWorktreeRemoveRequest>,
    pub result: Result<(), String>,
}

#[derive(Debug)]
pub struct WorktreeReadResult {
    // Keep the slot until completion is consumed, including time queued on the app loop.
    pub(crate) _permit: tokio::sync::OwnedSemaphorePermit,
    pub(crate) client_local: bool,
    pub(crate) request: crate::api::schema::Request,
    pub(crate) source_workspace_id: Option<String>,
    pub(crate) source_cwd: Option<std::path::PathBuf>,
    pub(crate) result: Result<WorktreeReadData, (String, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug)]
pub(crate) struct WorktreeReadData {
    pub source_checkout_path: std::path::PathBuf,
    pub source_repo_root: std::path::PathBuf,
    pub repo_key: String,
    pub repo_name: String,
    pub entries: Vec<crate::worktree::ExistingWorktree>,
}

/// Container lookup for a `container.open` request, resolved off the app thread.
#[derive(Debug)]
pub struct ContainerOpenResult {
    pub(crate) id: String,
    /// Target params with the host cwd and target ids pinned at request time.
    pub(crate) target: crate::api::schema::ContainerOpenTarget,
    pub(crate) client_local: bool,
    pub(crate) result: Result<crate::container::ContainerLaunch, (String, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRepoRoot {
    pub(crate) workspace_id: String,
    pub(crate) repo_root: Option<std::path::PathBuf>,
}

/// What `pane.directory.open_editor` or `pane.directory.open_file` learned
/// about its path off the app thread.
/// The overlay is spawned only after the pane is looked up again: it may have
/// lost focus or died while the probe ran.
#[derive(Debug)]
pub struct PaneEditorProbeResult {
    pub(crate) id: String,
    pub(crate) pane_id: String,
    pub(crate) path: String,
    pub(crate) line: Option<std::num::NonZeroU32>,
    pub(crate) mode: crate::api::schema::OpenFileMode,
    /// For `pane.directory.open_file_with`: the program to run instead of
    /// the editor or pager.
    pub(crate) run: Option<Vec<String>>,
    /// The environment the probe ran in; a pane that moved elsewhere is stale.
    pub(crate) environment: crate::offhost::PaneEnvironment,
    pub(crate) cwd: Option<String>,
    pub(crate) probe: Result<(), (&'static str, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

/// The binary check of a host file for `pane.open_file` in the pager, made
/// off the app thread.
#[derive(Debug)]
pub struct HostPagerProbeResult {
    pub(crate) id: String,
    pub(crate) params: crate::api::schema::PaneOpenFileParams,
    pub(crate) binary: bool,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

/// Running containers for a `container.list` request, listed off the app thread.
#[derive(Debug)]
pub struct ContainerListResult {
    pub(crate) id: String,
    pub(crate) filter_workspace_id: Option<String>,
    pub(crate) workspaces: Vec<WorkspaceRepoRoot>,
    /// The ssh `Host` alias whose docker was listed; `None` for the local docker.
    pub(crate) ssh_host: Option<String>,
    pub(crate) result: Result<Vec<crate::container::ContainerInfo>, (String, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

/// A client clipboard image copied into a container or ssh pane's
/// environment off the app thread. The paste happens only after the target is
/// re-validated.
#[derive(Debug)]
pub struct ClipboardImageStagedResult {
    pub(crate) client_id: u64,
    pub(crate) target: crate::protocol::ClientClipboardImageTarget,
    /// Where the image was staged, compared against the pane's current shell
    /// so a respawned or re-pointed pane never receives a stale path.
    pub(crate) stage_target: crate::server::clipboard_image::OffHostTarget,
    pub(crate) result: Result<crate::server::clipboard_image::StagedClipboardImage, String>,
}

/// ssh config lookup for an `ssh.open` request, resolved off the app thread.
#[derive(Debug)]
pub struct SshOpenResult {
    pub(crate) id: String,
    /// Target params with the host cwd and target ids pinned at request time.
    pub(crate) params: crate::api::schema::SshOpenParams,
    pub(crate) client_local: bool,
    pub(crate) result: Result<crate::ssh_host::SshLaunch, (String, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

/// Configured ssh hosts for an `ssh.hosts` request, read off the app thread.
#[derive(Debug)]
pub struct SshHostsResult {
    pub(crate) id: String,
    pub(crate) result: Result<Vec<crate::ssh_host::SshHostInfo>, (String, String)>,
    pub(crate) respond_to: std::sync::mpsc::Sender<String>,
}

/// An event from a background task to the main loop.
#[derive(Debug)]
pub enum AppEvent {
    /// A pane's child process exited.
    PaneDied {
        pane_id: PaneId,
        exit_reason: crate::platform::ChildExitReason,
        /// The child's exit code; `None` when a signal ended it or it is unknown.
        exit_code: Option<u32>,
    },
    /// A worktree-removal runtime could not be restored normally.
    WorktreeRuntimeRestoreFailed { pane_id: PaneId, operation_id: u64 },
    /// The PTY write of a task's prompt failed after it was queued.
    TaskSubmitFailed {
        task: crate::tasks::TaskId,
        reason: String,
    },
    /// The result file of a finished task was read, so its text can be kept.
    TaskResultRead {
        task: crate::tasks::TaskId,
        /// The first bytes of the file, one past the copy limit at most.
        result: Result<Vec<u8>, String>,
    },
    /// The snapshot of the work tree taken when a task was sent.
    TaskBaseCaptured {
        task: crate::tasks::TaskId,
        /// Why there is none, on failure.
        result: Result<crate::changes::Snapshot, String>,
    },
    /// A worker of `agent.sessions.*` is done.
    AgentSessions(Box<crate::app::api::agent_sessions::AgentSessionsEvent>),
    /// A worker of `verify.*` got further.
    Verify(Box<crate::app::api::verify::VerifyEvent>),
    /// Process detection identified an agent before its screen state was confirmed.
    AgentProcessDetected {
        pane_id: PaneId,
        agent: Agent,
        observed_at: Instant,
    },
    /// The current Codex input screen is visible during managed startup.
    CodexPromptObserved { pane_id: PaneId, ready: bool },
    /// Fallback detector state changed in a pane.
    StateChanged {
        pane_id: PaneId,
        agent: Option<Agent>,
        state: AgentState,
        visible_blocker: bool,
        visible_working: bool,
        process_exited: bool,
        observed_at: Instant,
    },
    /// The pane program reported a root status or relinquished status authority.
    ProgramStatusChanged {
        pane_id: PaneId,
        status: Option<ProgramStatus>,
        observed_at: Instant,
    },
    /// Hook-authoritative agent state was reported for a pane.
    HookStateReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        state: AgentState,
        message: Option<String>,
        seq: Option<u64>,
        session_ref: Option<crate::agent_resume::AgentSessionRef>,
    },
    /// Agent session identity was reported without state authority.
    AgentSessionReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        seq: Option<u64>,
        session_ref: Option<crate::agent_resume::AgentSessionRef>,
        session_start_source: Option<String>,
    },
    /// A reporter supplied the command that resumes its own session.
    AgentResumeReported {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        seq: Option<u64>,
        argv: Vec<String>,
    },
    /// A pane held by a self-reported agent is back at its idle shell.
    ReportedAgentShellReturned {
        pane_id: PaneId,
        observed_at: std::time::Instant,
    },
    /// Display-only agent metadata was reported for a pane.
    HookMetadataReported {
        pane_id: PaneId,
        source: String,
        agent_label: Option<String>,
        applies_to_source: Option<String>,
        title: Option<String>,
        display_agent: Option<String>,
        state_labels: std::collections::HashMap<String, String>,
        clear_title: bool,
        clear_display_agent: bool,
        clear_state_labels: bool,
        seq: Option<u64>,
        ttl: Option<std::time::Duration>,
    },
    /// Hook authority was explicitly cleared for a pane.
    HookAuthorityCleared {
        pane_id: PaneId,
        source: Option<String>,
        seq: Option<u64>,
    },
    /// The current detected agent gracefully released this pane back to the shell.
    HookAgentReleased {
        pane_id: PaneId,
        source: String,
        agent_label: String,
        known_agent: Option<Agent>,
        seq: Option<u64>,
    },
    /// A new version is available through the active installation manager.
    UpdateReady {
        version: String,
        install_command: String,
    },
    /// Remote agent detection manifest update check finished.
    AgentDetectionManifestsUpdated {
        updated: Vec<crate::detect::manifest_update::ManifestUpdateCommit>,
        activated: Vec<crate::detect::Agent>,
        status: crate::detect::manifest_update::ManifestUpdateStatus,
    },
    /// A pane child emitted one or more executable BEL characters.
    /// The host-facing process forwards them to its outer terminal.
    TerminalBell { pane_id: PaneId, count: u16 },
    /// A pane child emitted a valid OSC 52 clipboard write. The main loop
    /// re-emits it through herdr's own clipboard writer.
    ClipboardWrite { content: Vec<u8> },
    /// A pane child reported its shell current directory through terminal
    /// metadata such as OSC 7.
    /// A container or ssh shell reported a different branch; the runtime
    /// holds it. Why apart from the git refresh: that refresh runs only
    /// while the sidebar shows git tokens, and other views show the branch.
    TerminalBranchReported { pane_id: PaneId },
    TerminalCwdReported {
        pane_id: PaneId,
        cwd: std::path::PathBuf,
        /// The shell runs in a container or over ssh, so `cwd` is a path there.
        off_host: bool,
    },
    /// Background git status refresh completed for workspaces.
    GitStatusRefreshed {
        results: Vec<WorkspaceGitStatus>,
        terminal_results: Vec<crate::workspace::TerminalGitStatus>,
        cache_updates: Vec<(std::path::PathBuf, GitStatusCacheEntry)>,
    },
    /// Background validation of a saved membership after session restore.
    RestoredWorktreeSpaceChecked {
        workspace_id: String,
        expected: crate::workspace::WorktreeSpaceMembership,
        valid: bool,
    },
    /// A configured tab bar status command finished.
    TabBarCommandFinished {
        generation: u64,
        segment_index: usize,
        result: Result<Option<String>, String>,
    },
    /// A read of the agents' accounts and usage at one place finished.
    AgentUsageRead {
        place: crate::agent_usage::UsagePlace,
        read: crate::agent_usage::read::PlaceRead,
    },
    /// A plugin action or event command finished.
    PluginCommandFinished {
        log_id: String,
        finished_unix_ms: u64,
        exit_code: Option<i32>,
        stdout: String,
        stderr: String,
        error: Option<String>,
    },
    /// A plugin view's command finished: its stdout, or why it failed.
    PluginViewFinished {
        view: String,
        generation: u64,
        result: Result<String, String>,
    },
    /// Background `git worktree add` completed.
    WorktreeAddFinished(Box<WorktreeAddResult>),
    /// Background `git worktree remove` completed.
    WorktreeRemoveFinished(Box<WorktreeRemoveResult>),
    /// Background worktree discovery completed for an API list/open request.
    WorktreeReadFinished(Box<WorktreeReadResult>),
    /// Background container lookup completed for an API `container.open` request.
    ContainerOpenFinished(Box<ContainerOpenResult>),
    /// Background container listing completed for an API `container.list` request.
    ContainerListFinished(Box<ContainerListResult>),
    /// Background lookup of a cold-restored container pane's running container
    /// finished; `None` when it found none or docker could not answer.
    OffHostReconnectResolved {
        terminal_id: crate::terminal::TerminalId,
        container_id: Option<String>,
    },
    /// Background path probe completed for an API `pane.directory.open_editor` request.
    PaneEditorProbed(Box<PaneEditorProbeResult>),
    /// Background binary check completed for a host `pane.open_file` pager request.
    HostPagerProbed(Box<HostPagerProbeResult>),
    /// Background copy of a client clipboard image into a container pane finished.
    ClipboardImageStaged(Box<ClipboardImageStagedResult>),
    /// Background ssh config lookup completed for an API `ssh.open` request.
    SshOpenFinished(Box<SshOpenResult>),
    /// Background ssh config listing completed for an API `ssh.hosts` request.
    SshHostsFinished(Box<SshHostsResult>),
}
