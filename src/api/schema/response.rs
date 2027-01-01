use serde::{Deserialize, Serialize};

use super::agents::AgentInfo;
use super::common::{ClientWindowTitleReason, NotificationShowReason};
use super::containers::ContainerInfoDto;
use super::directory::DirectoryEntry;
use super::events::EventEnvelope;
use super::integrations::{
    IntegrationInstallResult, IntegrationTarget, IntegrationUninstallResult,
};
use super::panes::{
    LayoutDescription, PaneEdgesResult, PaneFocusDirectionResult, PaneInfo, PaneLayoutSnapshot,
    PaneMoveResult, PaneNeighborResult, PaneProcessInfo, PaneReadResult, PaneResizeResult,
    PaneSwapResult, PaneTextPoint, PaneTextRange, PaneZoomResult,
};
use super::plugins::{
    InstalledPluginInfo, PluginActionInfo, PluginCommandLogInfo, PluginInvocationContext,
    PluginPaneInfo,
};
use super::server::ServerCapabilities;
use super::session::SessionSnapshot;
use super::ssh_hosts::SshHostInfoDto;
use super::tabs::TabInfo;
use super::workspaces::WorkspaceInfo;
use super::worktrees::{WorktreeInfo, WorktreeSourceInfo};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SuccessResponse {
    pub id: String,
    pub result: ResponseResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ErrorResponse {
    pub id: String,
    pub error: ErrorBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseResult {
    Pong {
        version: String,
        protocol: u32,
        #[serde(default)]
        capabilities: Option<ServerCapabilities>,
    },
    SessionSnapshot {
        snapshot: Box<SessionSnapshot>,
    },
    WorkspaceInfo {
        workspace: WorkspaceInfo,
    },
    WorkspaceCreated {
        workspace: WorkspaceInfo,
        tab: TabInfo,
        root_pane: PaneInfo,
    },
    WorkspaceList {
        workspaces: Vec<WorkspaceInfo>,
    },
    WorktreeList {
        source: WorktreeSourceInfo,
        worktrees: Vec<WorktreeInfo>,
    },
    WorktreeCreated {
        workspace: WorkspaceInfo,
        tab: TabInfo,
        root_pane: PaneInfo,
        worktree: WorktreeInfo,
    },
    WorktreeOpened {
        workspace: WorkspaceInfo,
        tab: TabInfo,
        root_pane: PaneInfo,
        worktree: WorktreeInfo,
        already_open: bool,
    },
    WorktreeRemoved {
        workspace_id: String,
        path: String,
        forced: bool,
    },
    ContainerList {
        containers: Vec<ContainerInfoDto>,
    },
    SshHosts {
        hosts: Vec<SshHostInfoDto>,
    },
    DirectoryList {
        /// Working directory of the target pane, as the pane reports it.
        root: String,
        /// The listed directory as requested, or `root` when no path was given.
        path: String,
        /// `path` with symlinks resolved; clients compare it with ancestors to stop link loops.
        canonical: String,
        /// Directories first, then by name. `.git` is never listed.
        entries: Vec<DirectoryEntry>,
        /// The directory held more entries than were returned.
        truncated: bool,
        /// Why Git could not classify ignored entries; the listing is still complete.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_error: Option<String>,
        /// Live pane whose working directory is `root`. Absent when no live pane
        /// was found and `root` fell back to the new-workspace directory.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane_id: Option<String>,
        /// How many entries `truncated` left out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        omitted: Option<u64>,
        /// Entries left out because their names are not valid UTF-8, so no
        /// path to them can be named over the API.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unlistable: Option<u64>,
    },
    DirectoryIndex {
        /// Top level of the Git work tree containing the path; absent outside Git.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo_root: Option<String>,
        /// Tracked and untracked, non-ignored files relative to `repo_root`, sorted.
        entries: Vec<String>,
        /// More files exist than were returned, or Git hit its deadline (then `git_error` is set too).
        truncated: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_error: Option<String>,
    },
    TabInfo {
        tab: TabInfo,
    },
    TabCreated {
        tab: TabInfo,
        root_pane: PaneInfo,
    },
    TabList {
        tabs: Vec<TabInfo>,
    },
    AgentInfo {
        agent: AgentInfo,
    },
    AgentStarted {
        agent: AgentInfo,
        argv: Vec<String>,
    },
    AgentPrompted {
        agent: AgentInfo,
    },
    AgentList {
        agents: Vec<AgentInfo>,
    },
    TaskInfo {
        task: super::tasks::TaskInfo,
    },
    TaskList {
        tasks: Vec<super::tasks::TaskInfo>,
    },
    TaskResult {
        result: super::tasks::TaskResult,
    },
    Assumptions {
        assumptions: super::assumptions::AssumptionsInfo,
    },
    AssumptionsList {
        assumptions: Vec<super::assumptions::AssumptionsInfo>,
    },
    Verify {
        verify: super::verify::VerifyInfo,
    },
    VerifyStatus {
        status: super::verify::VerifyStatus,
    },
    VerifyList {
        /// Oldest first, without what the checks wrote.
        verify: Vec<super::verify::VerifyInfo>,
    },
    AgentSessions {
        /// The last active first.
        sessions: Vec<super::agent_sessions::AgentSessionRow>,
        /// Places that could not be read.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failures: Vec<super::agent_sessions::AgentSessionFailure>,
        /// Some places did not answer yet; ask again.
        #[serde(default, skip_serializing_if = "super::is_false")]
        reading: bool,
    },
    AgentSessionOpened {
        tab_id: String,
        pane_id: String,
        /// False when a pane showed it already.
        started: bool,
    },
    VerifyStandings {
        standings: Vec<super::verify::PaneStanding>,
    },
    AssumptionsAnswer {
        answer: super::assumptions::AssumptionsAnswer,
    },
    AgentView {
        active: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    PaneInfo {
        pane: PaneInfo,
    },
    PaneList {
        panes: Vec<PaneInfo>,
    },
    PaneCurrent {
        pane: PaneInfo,
    },
    PaneSwap {
        swap: PaneSwapResult,
    },
    PaneMove {
        move_result: PaneMoveResult,
    },
    PaneZoom {
        zoom: PaneZoomResult,
    },
    PaneLayout {
        layout: PaneLayoutSnapshot,
    },
    PaneProcessInfo {
        process_info: PaneProcessInfo,
    },
    LayoutExport {
        layout: LayoutDescription,
    },
    LayoutApply {
        layout: LayoutDescription,
    },
    LayoutSplitRatioSet {
        layout: LayoutDescription,
    },
    PaneNeighbor {
        neighbor: PaneNeighborResult,
    },
    PaneEdges {
        edges: PaneEdgesResult,
    },
    PaneFocusDirection {
        focus: PaneFocusDirectionResult,
    },
    PaneResize {
        resize: PaneResizeResult,
    },
    PaneRead {
        read: PaneReadResult,
    },
    PaneSelection {
        pane_id: String,
        text: String,
    },
    PaneCopyMotion {
        pane_id: String,
        cursor: PaneTextPoint,
        content_revision: u64,
    },
    PaneCopySearch {
        pane_id: String,
        content_revision: u64,
        matches: Vec<PaneTextRange>,
        total: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_global: Option<u64>,
    },
    PanePromptMotion {
        pane_id: String,
        cursor: PaneTextPoint,
        content_revision: u64,
    },
    PaneCommandOutputRange {
        pane_id: String,
        range: PaneTextRange,
        content_revision: u64,
    },
    AgentExplain {
        explain: serde_json::Value,
    },
    SubscriptionStarted {},
    WaitMatched {
        event: EventEnvelope,
    },
    OutputMatched {
        pane_id: String,
        revision: u64,
        matched_line: Option<String>,
        read: PaneReadResult,
    },
    NotificationShow {
        shown: bool,
        reason: NotificationShowReason,
    },
    ClientWindowTitle {
        changed: bool,
        reason: ClientWindowTitleReason,
    },
    IntegrationList {
        integrations: Vec<super::integrations::IntegrationInfo>,
    },
    IntegrationInstall {
        target: IntegrationTarget,
        details: IntegrationInstallResult,
    },
    IntegrationUninstall {
        target: IntegrationTarget,
        details: IntegrationUninstallResult,
    },
    AgentManifestReload {
        manifests: Vec<AgentManifestInfo>,
    },
    AgentManifestStatus {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_check_unix: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_result: Option<String>,
        manifests: Vec<AgentManifestInfo>,
    },
    PluginLinked {
        plugin: InstalledPluginInfo,
    },
    PluginList {
        plugins: Vec<InstalledPluginInfo>,
    },
    PluginUnlinked {
        plugin_id: String,
        removed: bool,
    },
    PluginEnabled {
        plugin: InstalledPluginInfo,
    },
    PluginDisabled {
        plugin: InstalledPluginInfo,
    },
    PluginActionList {
        actions: Vec<PluginActionInfo>,
    },
    PluginActionInvoked {
        action: PluginActionInfo,
        context: PluginInvocationContext,
        log: PluginCommandLogInfo,
    },
    PaneLinkResolved {
        regions: Vec<super::panes::PaneLinkRegion>,
    },
    PaneLinkActivated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        handled: bool,
    },
    PluginLogList {
        logs: Vec<PluginCommandLogInfo>,
    },
    PluginPaneOpened {
        plugin_pane: PluginPaneInfo,
    },
    PluginPaneFocused {
        plugin_pane: PluginPaneInfo,
    },
    PluginPaneClosed {
        pane_id: String,
    },
    ConfigReload {
        status: crate::config::ConfigReloadStatus,
        diagnostics: Vec<String>,
    },
    /// Acknowledgement for the client-shell surface interest lease. This method is new on the
    /// endpoint protocol, so its revision-bearing result can establish an activation floor.
    ClientShellSurfaceSet {
        active: bool,
        projection_revision: u64,
    },
    Ok {},
    FileDocument {
        document: super::files::FileDocument,
    },
    PaneDirectoryList(super::pane_directory::PaneDirectoryListing),
    PaneDirectoryIndex(super::pane_directory::PaneDirectoryIndexing),
    PaneFileDocument(super::pane_directory::PaneFileContent),
    FileStat {
        stat: super::files::FileStat,
    },
    FilesGitStatus {
        /// The work tree's top directory.
        top: String,
        entries: Vec<super::files::GitFileStatus>,
    },
    FileDiff {
        path: String,
        /// Unified diff against `HEAD`; a file Git does not track is shown as added.
        diff: String,
        /// The diff was cut at the size limit.
        truncated: bool,
    },
    FileBytes {
        path: String,
        size: u64,
        /// The bytes, base64-encoded.
        data: String,
    },
    PaneFileWritten(super::pane_directory::PaneFileWritten),
    PaneFileStat(super::pane_directory::PaneFileStatus),
    FileSearch {
        matches: Vec<super::files::FileMatch>,
        truncated: bool,
        cancelled: bool,
        warnings: Vec<String>,
    },
    FilesPlanned {
        outcomes: Vec<super::files::FileOutcome>,
    },
    FilesChanged {
        outcomes: Vec<super::files::FileOutcome>,
    },
    PaneUploadStarted(super::pane_upload::PaneUploadStarted),
    PaneUploadProgress(super::pane_upload::PaneUploadProgress),
    PaneUploadFinished(super::pane_upload::PaneUploadFinished),
    PaneDownloadStarted(super::pane_download::PaneDownloadStarted),
    PaneDownloadChunk(super::pane_download::PaneDownloadChunk),
    PreviewStarted {
        preview: super::preview::PreviewInfo,
    },
    PreviewList {
        previews: Vec<super::preview::PreviewInfo>,
    },
    PreviewStopped {
        preview_id: String,
    },
    PluginView {
        view: super::plugin_views::PluginViewSnapshot,
    },
    PluginViewSelected {
        log: PluginCommandLogInfo,
    },
    PluginLayoutList {
        layouts: Vec<super::plugin_views::PluginLayoutInfo>,
    },
    PluginLayout {
        layout: super::plugin_views::PluginLayoutInfo,
        text: String,
    },
    AssistProducts {
        products: Vec<super::assist::AssistProductInfo>,
    },
    AssistList {
        assists: Vec<super::assist::AssistInfo>,
    },
    /// `created` is false when the pane already had an assist, which is focused instead.
    AssistStarted {
        assist: super::assist::AssistInfo,
        created: bool,
    },
    AssistRefreshed {
        assist: super::assist::AssistInfo,
    },
    AgentUsage {
        accounts: Vec<super::agent_usage::AgentUsageInfo>,
    },
    ChangesList {
        changes: super::changes::ChangeSet,
    },
    ChangesDiff {
        path: String,
        /// Unified diff from `base` to `now`; empty when the file is the same.
        diff: String,
        /// The diff was cut at the size limit.
        truncated: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentManifestInfo {
    pub agent: String,
    pub source: String,
    pub source_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_remote_version: Option<String>,
    pub local_override_shadowing_remote: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_update_result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_update_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_last_checked_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}
