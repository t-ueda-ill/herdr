use serde::{Deserialize, Serialize};

pub mod agent_sessions;
pub mod agent_usage;
pub mod agents;
pub mod assist;
pub mod assumptions;
pub mod changes;
pub mod commands;
pub mod common;
pub mod containers;
pub mod directory;
pub mod events;
pub mod files;
pub mod integrations;
pub mod location;
pub(crate) mod operations;
pub mod pane_directory;
pub mod pane_download;
pub mod pane_upload;
pub mod panes;
pub mod plugin_views;
pub mod plugins;
pub mod preview;
pub mod recording;
pub mod response;
pub mod server;
pub mod session;
pub mod ssh_hosts;
pub mod tabs;
pub mod tasks;
pub mod verify;
pub mod workspaces;
pub mod worktrees;

pub use agent_sessions::*;
pub use agent_usage::*;
pub use agents::*;
pub use assist::*;
pub use assumptions::*;
pub use changes::*;
pub use commands::*;
pub use common::*;
pub use containers::*;
pub use directory::*;
pub use events::*;
pub use files::*;
pub use integrations::*;
pub use location::*;
pub use pane_directory::*;
pub use pane_download::*;
pub use pane_upload::*;
pub use panes::*;
pub use plugin_views::*;
pub use plugins::*;
pub use preview::*;
pub use recording::*;
pub use response::*;
pub use server::*;
pub use session::*;
pub use ssh_hosts::*;
pub use tabs::*;
pub use tasks::*;
pub use verify::*;
pub use workspaces::*;
pub use worktrees::*;

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Request {
    pub id: String,
    #[serde(flatten)]
    pub method: Method,
}

// Variant order and parameter types preserve the existing wire contract.
// The two flags are independent: presentation impact, then client-shell admission.
operations::define_operations! {
    Ping(PingParams) => "ping", false, false;
    ServerStop(EmptyParams) => "server.stop", false, false;
    ServerLiveHandoff(ServerLiveHandoffParams) => "server.live_handoff", false, false;
    ServerReloadConfig(EmptyParams) => "server.reload_config", true, true;
    ServerSshAgentRegister(ServerSshAgentRegisterParams) => "server.ssh_agent.register", false, false;
    ServerAgentManifests(EmptyParams) => "server.agent_manifests", false, false;
    ServerReloadAgentManifests(EmptyParams) => "server.reload_agent_manifests", true, false;
    NotificationShow(NotificationShowParams) => "notification.show", true, false;
    ProductAnnouncementDismiss(ProductAnnouncementDismissParams) => "product_announcement.dismiss", true, true;
    ReleaseNotesDismiss(ReleaseNotesDismissParams) => "release_notes.dismiss", true, true;
    CommandInvoke(CommandInvokeParams) => "command.invoke", true, true;
    ClientWindowTitleSet(ClientWindowTitleSetParams) => "client.window_title.set", false, false;
    ClientWindowTitleClear(EmptyParams) => "client.window_title.clear", false, false;
    ClientShellSurfaceSet(ClientShellSurfaceSetParams) => "client_shell.surface.set", false, true;
    SessionSnapshot(EmptyParams) => "session.snapshot", false, false;
    WorkspaceCreate(WorkspaceCreateParams) => "workspace.create", true, true;
    WorkspaceList(EmptyParams) => "workspace.list", false, false;
    WorkspaceGet(WorkspaceTarget) => "workspace.get", false, false;
    WorkspaceFocus(WorkspaceTarget) => "workspace.focus", true, true;
    WorkspaceRename(WorkspaceRenameParams) => "workspace.rename", true, true;
    WorkspaceMove(WorkspaceMoveParams) => "workspace.move", true, true;
    WorkspaceMoveBlock(WorkspaceMoveBlockParams) => "workspace.move_block", true, true;
    WorkspaceReportMetadata(WorkspaceReportMetadataParams) => "workspace.report_metadata", true, false;
    WorkspaceClose(WorkspaceCloseParams) => "workspace.close", true, true;
    WorktreeList(WorktreeListParams) => "worktree.list", false, true;
    WorktreeCreate(WorktreeCreateParams) => "worktree.create", true, true;
    WorktreeOpen(WorktreeOpenParams) => "worktree.open", true, true;
    WorktreeRemove(WorktreeRemoveParams) => "worktree.remove", true, true;
    ContainerOpen(ContainerOpenParams) => "container.open", true, true;
    ContainerList(ContainerListParams) => "container.list", false, true;
    SshOpen(SshOpenParams) => "ssh.open", true, true;
    SshHosts(SshHostsParams) => "ssh.hosts", false, true;
    SshContainerOpen(SshContainerOpenParams) => "ssh.container.open", true, true;
    SshContainerList(SshContainerListParams) => "ssh.container.list", false, true;
    TabCreate(TabCreateParams) => "tab.create", true, true;
    TabCreateInherit(TabCreateInheritParams) => "tab.create_inherit", true, true;
    TabList(TabListParams) => "tab.list", false, false;
    TabGet(TabTarget) => "tab.get", false, false;
    TabFocus(TabTarget) => "tab.focus", true, true;
    TabRename(TabRenameParams) => "tab.rename", true, true;
    TabMove(TabMoveParams) => "tab.move", true, true;
    TabClose(TabTarget) => "tab.close", true, true;
    AgentList(EmptyParams) => "agent.list", false, false;
    AgentGet(AgentTarget) => "agent.get", false, false;
    AgentRead(AgentReadParams) => "agent.read", false, false;
    AgentExplain(AgentTarget) => "agent.explain", false, false;
    AgentSendKeys(AgentSendKeysParams) => "agent.send_keys", true, false;
    AgentRename(AgentRenameParams) => "agent.rename", true, false;
    AgentViewSet(AgentViewSetParams) => "agent.view.set", true, false;
    AgentViewClear(AgentViewClearParams) => "agent.view.clear", true, false;
    AgentFocus(AgentTarget) => "agent.focus", true, false;
    AgentStart(AgentStartParams) => "agent.start", true, false;
    AgentPrompt(AgentPromptParams) => "agent.prompt", true, false;
    AgentWait(AgentWaitParams) => "agent.wait", false, false;
    TaskSubmit(TaskSubmitParams) => "task.submit", true, false;
    TaskGet(TaskTarget) => "task.get", false, false;
    TaskList(TaskListParams) => "task.list", false, true;
    TaskCancel(TaskTarget) => "task.cancel", true, false;
    TaskWait(TaskWaitParams) => "task.wait", false, false;
    TaskResult(TaskTarget) => "task.result", false, true;
    PaneSplit(PaneSplitParams) => "pane.split", true, true;
    PaneSplitInherit(PaneSplitParams) => "pane.split_inherit", true, true;
    PaneSwap(PaneSwapParams) => "pane.swap", true, true;
    PaneMove(PaneMoveParams) => "pane.move", true, false;
    PaneZoom(PaneZoomParams) => "pane.zoom", true, true;
    PaneLayout(PaneLayoutParams) => "pane.layout", false, false;
    PaneProcessInfo(PaneProcessInfoParams) => "pane.process_info", false, false;
    LayoutExport(LayoutExportParams) => "layout.export", false, false;
    LayoutApply(LayoutApplyParams) => "layout.apply", true, false;
    LayoutSetSplitRatio(LayoutSetSplitRatioParams) => "layout.set_split_ratio", true, true;
    PaneNeighbor(PaneNeighborParams) => "pane.neighbor", false, false;
    PaneEdges(PaneEdgesParams) => "pane.edges", false, false;
    PaneFocusDirection(PaneFocusDirectionParams) => "pane.focus_direction", true, true;
    PaneResize(PaneResizeParams) => "pane.resize", true, true;
    PaneScroll(PaneScrollParams) => "pane.scroll", true, true;
    PaneClear(PaneTarget) => "pane.clear", true, true;
    PaneReconnect(PaneTarget) => "pane.reconnect", true, false;
    PaneEditScrollback(PaneTarget) => "pane.edit_scrollback", true, true;
    PaneSelectionRead(PaneSelectionReadParams) => "pane.selection.read", false, true;
    PaneCopyMotion(PaneCopyMotionParams) => "pane.copy_motion", false, true;
    PaneCopySearch(PaneCopySearchParams) => "pane.copy_search", false, true;
    PanePromptMotion(PanePromptMotionParams) => "pane.prompt_motion", false, true;
    PaneCommandOutputRange(PaneCommandOutputRangeParams) => "pane.command_output_range", false, true;
    PaneList(PaneListParams) => "pane.list", false, false;
    PaneCurrent(PaneCurrentParams) => "pane.current", false, false;
    PaneGet(PaneTarget) => "pane.get", false, true;
    PaneFocus(PaneTarget) => "pane.focus", true, true;
    PaneInputSet(PaneInputSetParams) => "pane.input.set", true, true;
    PaneLinkActivate(PaneLinkActivateParams) => "pane.link.activate", false, true;
    PaneLinkResolve(PaneLinkActivateParams) => "pane.link.resolve", false, true;
    PaneRename(PaneRenameParams) => "pane.rename", true, true;
    PaneSendText(PaneSendTextParams) => "pane.send_text", false, false;
    PaneSendKeys(PaneSendKeysParams) => "pane.send_keys", false, false;
    PaneSendInput(PaneSendInputParams) => "pane.send_input", false, false;
    PaneRead(PaneReadParams) => "pane.read", false, true;
    PaneReportAgent(PaneReportAgentParams) => "pane.report_agent", true, false;
    PaneReportAgentSession(PaneReportAgentSessionParams) => "pane.report_agent_session", true, false;
    PaneReportMetadata(PaneReportMetadataParams) => "pane.report_metadata", true, false;
    PaneClearAgentAuthority(PaneClearAgentAuthorityParams) => "pane.clear_agent_authority", true, false;
    PaneReleaseAgent(PaneReleaseAgentParams) => "pane.release_agent", true, false;
    PaneClose(PaneTarget) => "pane.close", true, true;
    PopupClose(EmptyParams) => "popup.close", true, false;
    EventsSubscribe(EventsSubscribeParams) => "events.subscribe", false, false;
    EventsWait(EventsWaitParams) => "events.wait", false, false;
    PaneWaitForOutput(PaneWaitForOutputParams) => "pane.wait_for_output", false, false;
    IntegrationList(EmptyParams) => "integration.list", false, true;
    IntegrationInstall(IntegrationInstallParams) => "integration.install", false, true;
    IntegrationUninstall(IntegrationUninstallParams) => "integration.uninstall", false, false;
    PluginLink(PluginLinkParams) => "plugin.link", false, false;
    PluginList(PluginListParams) => "plugin.list", false, false;
    PluginUnlink(PluginUnlinkParams) => "plugin.unlink", true, false;
    PluginEnable(PluginSetEnabledParams) => "plugin.enable", false, false;
    PluginDisable(PluginSetEnabledParams) => "plugin.disable", true, false;
    PluginActionList(PluginActionListParams) => "plugin.action.list", false, false;
    PluginActionInvoke(PluginActionInvokeParams) => "plugin.action.invoke", true, false;
    PluginLogList(PluginLogListParams) => "plugin.log.list", false, false;
    PluginPaneOpen(PluginPaneOpenParams) => "plugin.pane.open", true, false;
    PluginPaneFocus(PluginPaneFocusParams) => "plugin.pane.focus", true, false;
    PluginPaneClose(PluginPaneCloseParams) => "plugin.pane.close", true, false;
    DirectoryList(DirectoryListParams) => "directory.list", false, true;
    DirectoryIndex(DirectoryIndexParams) => "directory.index", false, true;
    PaneOpenEditor(PaneOpenEditorParams) => "pane.open_editor", true, true;
    PaneOpenFile(PaneOpenFileParams) => "pane.open_file", true, true;
    PaneOpenFileWith(PaneOpenFileWithParams) => "pane.open_file_with", true, true;
    FileRead(FileReadParams) => "file.read", false, true;
    PaneDirectoryList(PaneDirectoryListParams) => "pane.directory.list", false, true;
    PaneDirectoryIndex(PaneDirectoryIndexParams) => "pane.directory.index", false, true;
    PaneDirectoryOpenEditor(PaneDirectoryOpenEditorParams) => "pane.directory.open_editor", false, true;
    PaneFileRead(PaneFileReadParams) => "pane.file.read", false, true;
    PaneDirectoryOpenFile(PaneDirectoryOpenFileParams) => "pane.directory.open_file", false, true;
    PaneDirectoryOpenFileWith(PaneDirectoryOpenFileWithParams) => "pane.directory.open_file_with", false, true;
    PaneFileStat(PaneFileStatParams) => "pane.file.stat", false, true;
    FileStat(FileStatParams) => "files.stat", false, true;
    FilesGitStatus(FilesGitStatusParams) => "files.git_status", false, true;
    FileDiff(FileDiffParams) => "file.diff", false, true;
    FileReadBytes(FileReadBytesParams) => "file.read_bytes", false, true;
    PaneFileWrite(PaneFileWriteParams) => "pane.file.write", false, true;
    FilesCancel(FilesCancelParams) => "files.cancel", false, true;
    FilesSearch(FilesSearchParams) => "files.search", false, true;
    FilesReplace(FilesReplaceParams) => "files.replace", false, true;
    FilesPlan(FilesOperateParams) => "files.plan", false, true;
    FilesOperate(FilesOperateParams) => "files.operate", false, true;
    PaneUploadBegin(PaneUploadBeginParams) => "pane.upload.begin", false, true;
    PaneUploadCancel(PaneUploadCancelParams) => "pane.upload.cancel", false, true;
    PaneUploadFinish(PaneUploadFinishParams) => "pane.upload.finish", false, true;
    PaneUploadWrite(PaneUploadWriteParams) => "pane.upload.write", false, true;
    PaneDownloadBegin(PaneDownloadBeginParams) => "pane.download.begin", false, true;
    PaneDownloadCancel(PaneDownloadCancelParams) => "pane.download.cancel", false, true;
    PaneDownloadRead(PaneDownloadReadParams) => "pane.download.read", false, true;
    PaneDeclareAgent(PaneDeclareAgentParams) => "pane.declare_agent", true, false;
    PreviewStart(PreviewStartParams) => "preview.start", false, true;
    PreviewList(EmptyParams) => "preview.list", false, true;
    PreviewStop(PreviewStopParams) => "preview.stop", false, true;
    PluginViewRead(PluginViewReadParams) => "plugin.view.read", false, true;
    PluginViewSelect(PluginViewSelectParams) => "plugin.view.select", true, true;
    PluginLayoutList(EmptyParams) => "plugin.layout.list", false, true;
    PluginLayoutRead(PluginLayoutReadParams) => "plugin.layout.read", false, true;
    AssistProducts(EmptyParams) => "assist.products", false, true;
    AssistList(EmptyParams) => "assist.list", false, true;
    AssistStart(AssistStartParams) => "assist.start", true, true;
    AssistRefresh(AssistRefreshParams) => "assist.refresh", true, true;
    AgentUsage(EmptyParams) => "agent.usage", false, false;
    AgentReportUsage(AgentReportUsageParams) => "agent.report_usage", false, false;
    RecordingStart(RecordingStartParams) => "recording.start", true, true;
    RecordingStop(RecordingStopParams) => "recording.stop", true, true;
    ChangesList(ChangesListParams) => "changes.list", false, false;
    ChangesDiff(ChangesDiffParams) => "changes.diff", false, false;
    AssumptionsAsk(AssumptionsAskParams) => "agent.assumptions.ask", true, true;
    AssumptionsList(EmptyParams) => "agent.assumptions.list", false, true;
    AssumptionsGet(AssumptionsTarget) => "agent.assumptions.get", false, true;
    AssumptionsReply(AssumptionsReplyParams) => "agent.assumptions.reply", true, true;
    VerifyRun(VerifyRunParams) => "verify.run", false, true;
    VerifyStatus(VerifyStatusParams) => "verify.status", false, true;
    VerifyGet(VerifyTarget) => "verify.get", false, true;
    VerifyList(EmptyParams) => "verify.list", false, true;
    VerifyCancel(VerifyTarget) => "verify.cancel", false, true;
    VerifyAllow(VerifyAllowParams) => "verify.allow", false, true;
    VerifyStandings(EmptyParams) => "verify.standings", false, true;
    VerifySendBack(VerifySendBackParams) => "verify.send_back", true, true;
    AgentSessionsList(AgentSessionListParams) => "agent.sessions.list", false, true;
    AgentSessionsMark(AgentSessionMarkParams) => "agent.sessions.mark", false, true;
    AgentSessionsOpen(AgentSessionOpenParams) => "agent.sessions.open", true, true;
}

#[cfg(test)]
mod tests;

impl Method {
    /// Filesystem facts/operations do not require terminal presentation or geometry.
    pub(crate) fn independent_of_surface(&self) -> bool {
        matches!(
            self,
            Self::FilesCancel(_)
                | Self::DirectoryList(_)
                | Self::DirectoryIndex(_)
                | Self::FileRead(_)
                | Self::PaneDirectoryList(_)
                | Self::PaneDirectoryIndex(_)
                | Self::PaneFileRead(_)
                | Self::PaneFileStat(_)
                | Self::FileStat(_)
                | Self::FilesGitStatus(_)
                | Self::FileDiff(_)
                | Self::FileReadBytes(_)
                | Self::PaneFileWrite(_)
                | Self::FilesSearch(_)
                | Self::FilesPlan(_)
                | Self::FilesReplace(_)
                | Self::FilesOperate(_)
                | Self::PaneGet(_)
                | Self::PaneUploadBegin(_)
                | Self::PaneUploadCancel(_)
                | Self::PaneUploadFinish(_)
                | Self::PaneUploadWrite(_)
                | Self::PaneDownloadBegin(_)
                | Self::PaneDownloadCancel(_)
                | Self::PaneDownloadRead(_)
                | Self::PreviewStart(_)
                | Self::PreviewList(_)
                | Self::PreviewStop(_)
                // Why: a view or layout read is a fact about the plugins,
                // not about the terminal surface.
                | Self::PluginViewRead(_)
                | Self::PluginLayoutList(_)
                | Self::PluginLayoutRead(_)
                | Self::AssistProducts(_)
                | Self::AssistList(_)
                // Why: the Go to preview reads servers whose surface is
                // elsewhere, and a read must not take the foreground.
                | Self::TaskList(_)
                | Self::TaskResult(_)
                | Self::PaneRead(_)
                | Self::AssumptionsList(_)
                | Self::AssumptionsGet(_)
                | Self::VerifyRun(_)
                | Self::VerifyStatus(_)
                | Self::VerifyGet(_)
                | Self::VerifyList(_)
                | Self::VerifyCancel(_)
                | Self::VerifyAllow(_)
                | Self::VerifyStandings(_)
                | Self::AgentSessionsList(_)
                | Self::AgentSessionsMark(_)
        )
    }
}
