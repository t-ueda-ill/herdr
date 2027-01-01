//! Refuses public API requests that read or drive a pane on a protected ssh
//! host (see `crate::ssh_host::protected`).
//!
//! Only the public socket is checked: the user's own TUI reaches the server
//! through the client endpoint and keeps full access. Listings and metadata
//! (`*.list`, `*.get`, layout geometry) stay readable, so a script can still
//! see that the pane exists; its screen, input, files and lifecycle cannot be
//! reached.

use crate::api::schema::{
    ContainerOpenTarget, Method, PaneMoveDestination, PaneSplitParams, Request, SshOpenTarget,
    Subscription, TabCreateParams, WorkspaceCreateParams,
};
use crate::app::App;
use crate::terminal::TerminalState;

pub(crate) const ERROR_CODE: &str = "protected_host";

/// What a request names, before the app resolves it to panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApiRef<'a> {
    Pane(&'a str),
    /// A pane reporting its own agent. Why apart from `Pane`: an assist of a
    /// protected pane is protected, but its agent's hooks must still report.
    ReportingPane(&'a str),
    /// The pane a request without a pane id acts on: the focused pane of the
    /// active workspace.
    FocusedPane,
    /// The focused pane of a named workspace, as requests that name only a
    /// workspace resolve it.
    WorkspaceFocusedPane(&'a str),
    /// The active tab, for requests that act on a whole tab by default.
    ActiveTab,
    /// The active workspace, for requests that place something in it by default.
    ActiveWorkspace,
    /// The workspace that holds this pane, for requests that place something
    /// beside a named pane by default.
    WorkspaceOfPane(&'a str),
    /// Any open assist of a protected pane. A live handoff drops the links
    /// that make those assists protected, so it waits until none is open.
    ProtectedAssists,
    /// Every pane of the tab that holds this pane (the focused one when
    /// `None`): a directional request reaches a neighbour the guard cannot
    /// predict without the layout geometry.
    TabOfPane(Option<&'a str>),
    Tab(&'a str),
    Workspace(&'a str),
    /// The workspaces `workspace.close` removes: the named one, or its linked
    /// worktree group.
    WorkspaceClosure {
        workspace_id: &'a str,
        group: bool,
    },
    /// A pane or tab whose closing can close its workspace and that
    /// workspace's linked group when it is the last one.
    ClosingPane(&'a str),
    ClosingTab(&'a str),
    /// A terminal id, pane id or agent name, as agent targets accept.
    Terminal(&'a str),
    Task(&'a str),
    /// A pane id, or the assist that reads it.
    AssistPane(&'a str),
    SshHost(&'a str),
}

fn pane_or_focused(pane_id: Option<&str>) -> ApiRef<'_> {
    pane_id.map_or(ApiRef::FocusedPane, ApiRef::Pane)
}

fn workspace(workspace_id: Option<&str>) -> Option<ApiRef<'_>> {
    workspace_id.map(ApiRef::Workspace)
}

/// An explicit pane wins, then the focused pane of the named workspace, then
/// the globally focused pane, as the split, inherit and directory handlers
/// resolve it.
fn pane_in<'a>(pane_id: Option<&'a str>, workspace_id: Option<&'a str>) -> ApiRef<'a> {
    match (pane_id, workspace_id) {
        (Some(pane_id), _) => ApiRef::Pane(pane_id),
        (None, Some(workspace_id)) => ApiRef::WorkspaceFocusedPane(workspace_id),
        (None, None) => ApiRef::FocusedPane,
    }
}

fn changes_refs<'a>(task_id: Option<&'a str>, pane_id: Option<&'a str>) -> Vec<ApiRef<'a>> {
    task_id
        .map(ApiRef::Task)
        .into_iter()
        .chain(pane_id.map(ApiRef::Pane))
        .collect()
}

fn split_refs(params: &PaneSplitParams) -> Vec<ApiRef<'_>> {
    vec![pane_in(
        params.target_pane_id.as_deref(),
        params.workspace_id.as_deref(),
    )]
}

fn workspace_create_refs(params: &WorkspaceCreateParams) -> Vec<ApiRef<'_>> {
    workspace(params.source_workspace_id.as_deref())
        .into_iter()
        .collect()
}

/// `tab_create_location` falls back to the active workspace.
fn tab_create_refs(params: &TabCreateParams) -> Vec<ApiRef<'_>> {
    vec![workspace(params.workspace_id.as_deref()).unwrap_or(ApiRef::ActiveWorkspace)]
}

/// Where an `ssh.open` or `container.open` puts its new pane.
fn open_target_refs<'a>(
    workspace_params: Option<&'a WorkspaceCreateParams>,
    tab: Option<&'a TabCreateParams>,
    split: Option<&'a PaneSplitParams>,
) -> Vec<ApiRef<'a>> {
    workspace_params
        .map(workspace_create_refs)
        .or_else(|| tab.map(tab_create_refs))
        .or_else(|| split.map(split_refs))
        .unwrap_or_default()
}

fn ssh_open_target_refs(target: &SshOpenTarget) -> Vec<ApiRef<'_>> {
    match target {
        SshOpenTarget::Workspace(params) => open_target_refs(Some(params), None, None),
        SshOpenTarget::Tab(params) => open_target_refs(None, Some(params), None),
        SshOpenTarget::Split(params) => open_target_refs(None, None, Some(params)),
    }
}

fn container_open_target_refs(target: &ContainerOpenTarget) -> Vec<ApiRef<'_>> {
    match target {
        ContainerOpenTarget::Workspace(params) => open_target_refs(Some(params), None, None),
        ContainerOpenTarget::Tab(params) => open_target_refs(None, Some(params), None),
        ContainerOpenTarget::Split(params) => open_target_refs(None, None, Some(params)),
    }
}

fn directory_refs<'a>(workspace_id: Option<&'a str>, pane_id: Option<&'a str>) -> Vec<ApiRef<'a>> {
    vec![pane_in(pane_id, workspace_id)]
}

fn worktree_source_refs<'a>(workspace_id: Option<&'a str>, cwd: Option<&str>) -> Vec<ApiRef<'a>> {
    match (workspace_id, cwd) {
        (Some(workspace_id), _) => vec![ApiRef::Workspace(workspace_id)],
        (None, Some(_)) => Vec::new(),
        (None, None) => vec![ApiRef::ActiveWorkspace],
    }
}

/// The things `method` would reach. Why no wildcard arm: a new method must
/// be classified here before it compiles, or it would reach protected panes.
pub(crate) fn api_refs(method: &Method) -> Vec<ApiRef<'_>> {
    use ApiRef::*;
    match method {
        Method::ServerLiveHandoff(_) => vec![ProtectedAssists],
        Method::Ping(_)
        | Method::ServerStop(_)
        | Method::ServerReloadConfig(_)
        | Method::ServerSshAgentRegister(_)
        | Method::ServerAgentManifests(_)
        | Method::ServerReloadAgentManifests(_)
        | Method::NotificationShow(_)
        | Method::ProductAnnouncementDismiss(_)
        | Method::ReleaseNotesDismiss(_)
        | Method::ClientWindowTitleSet(_)
        | Method::ClientWindowTitleClear(_)
        | Method::ClientShellSurfaceSet(_)
        | Method::PopupClose(_)
        | Method::IntegrationList(_)
        | Method::IntegrationInstall(_)
        | Method::IntegrationUninstall(_)
        | Method::PluginLink(_)
        | Method::PluginList(_)
        | Method::PluginUnlink(_)
        | Method::PluginEnable(_)
        | Method::PluginDisable(_)
        | Method::PluginActionList(_)
        | Method::PluginLogList(_)
        | Method::AgentViewSet(_)
        | Method::AgentViewClear(_)
        | Method::AssistProducts(_)
        | Method::AssistList(_)
        | Method::PreviewList(_)
        | Method::PreviewStop(_)
        | Method::PluginViewRead(_)
        | Method::PluginLayoutList(_)
        | Method::PluginLayoutRead(_)
        | Method::ContainerList(_)
        | Method::SshHosts(_)
        | Method::WorktreeList(_)
        | Method::EventsWait(_) => Vec::new(),

        // Local filesystem only; a pane's files go through `pane.*` methods.
        Method::FileRead(_)
        | Method::FileStat(_)
        | Method::FilesGitStatus(_)
        | Method::FileDiff(_)
        | Method::FileReadBytes(_)
        | Method::FilesCancel(_)
        | Method::FilesSearch(_)
        | Method::FilesReplace(_)
        | Method::FilesPlan(_)
        | Method::FilesOperate(_) => Vec::new(),

        // Transfers are refused when they begin; these only continue one.
        Method::PaneUploadCancel(_)
        | Method::PaneUploadFinish(_)
        | Method::PaneUploadWrite(_)
        | Method::PaneDownloadCancel(_)
        | Method::PaneDownloadRead(_) => Vec::new(),

        // Listings and metadata stay readable.
        Method::SessionSnapshot(_)
        | Method::WorkspaceList(_)
        | Method::WorkspaceGet(_)
        | Method::TabList(_)
        | Method::TabGet(_)
        | Method::AgentList(_)
        | Method::AgentUsage(_)
        | Method::AgentGet(_)
        | Method::AgentWait(_)
        | Method::TaskList(_)
        | Method::AssumptionsList(_)
        // No run is ever on a protected host.
        | Method::VerifyGet(_)
        | Method::VerifyList(_)
        | Method::VerifyCancel(_)
        | Method::VerifyAllow(_)
        | Method::VerifyStandings(_)
        // Sessions of a protected host are never read, nor those of its
        // assists, and opening one stays out of its workspaces.
        | Method::AgentSessionsList(_)
        | Method::AgentSessionsMark(_)
        | Method::AgentSessionsOpen(_)
        | Method::PaneList(_)
        | Method::PaneCurrent(_)
        | Method::PaneGet(_)
        | Method::PaneLayout(_)
        | Method::PaneNeighbor(_)
        | Method::PaneEdges(_)
        | Method::PaneProcessInfo(_)
        | Method::LayoutExport(_) => Vec::new(),

        // The handler moves to the named pane, tab or workspace first; only a
        // request naming none of them runs at the global focus.
        Method::CommandInvoke(params) => {
            let named: Vec<_> = [
                params.pane_id.as_deref().map(Pane),
                params.tab_id.as_deref().map(Tab),
                workspace(params.workspace_id.as_deref()),
            ]
            .into_iter()
            .flatten()
            .collect();
            if named.is_empty() {
                vec![FocusedPane]
            } else {
                named
            }
        }
        // `merge_plugin_context` fills every missing id from the active
        // workspace and the focused pane.
        Method::PluginActionInvoke(params) => {
            let context = params.context.as_ref();
            vec![
                context
                    .and_then(|context| context.focused_pane_id.as_deref())
                    .map_or(FocusedPane, Pane),
                context
                    .and_then(|context| context.tab_id.as_deref())
                    .map_or(ActiveTab, Tab),
                context
                    .and_then(|context| context.workspace_id.as_deref())
                    .map_or(ActiveWorkspace, Workspace),
            ]
        }
        // The server's own board acts on the card's agent or task itself.
        Method::PluginViewSelect(params) if params.view == super::plugins::BOARD_VIEW => {
            vec![match super::plugins::card(&params.item_id) {
                super::plugins::Card::Task(task) => Task(task),
                super::plugins::Card::Pane(pane) => Pane(pane),
            }]
        }
        // The action runs with the context of the focused pane, as an
        // action invoked without a context does.
        Method::PluginViewSelect(_) => vec![FocusedPane, ActiveTab, ActiveWorkspace],
        // Without ids the placement resolves inside the active workspace.
        Method::PluginPaneOpen(params) => match (
            params.target_pane_id.as_deref(),
            params.workspace_id.as_deref(),
        ) {
            (None, None) => vec![ActiveWorkspace],
            (pane_id, workspace_id) => pane_id
                .map(Pane)
                .into_iter()
                .chain(workspace(workspace_id))
                .collect(),
        },
        Method::PluginPaneFocus(params) => vec![Pane(&params.pane_id)],
        Method::PluginPaneClose(params) => vec![Pane(&params.pane_id)],

        Method::WorkspaceCreate(params) => workspace_create_refs(params),
        Method::WorkspaceFocus(target) => vec![Workspace(&target.workspace_id)],
        Method::WorkspaceRename(params) => vec![Workspace(&params.workspace_id)],
        Method::WorkspaceMove(params) => vec![Workspace(&params.workspace_id)],
        Method::WorkspaceMoveBlock(params) => params
            .workspace_ids
            .iter()
            .map(|id| Workspace(id))
            .collect(),
        Method::WorkspaceReportMetadata(params) => vec![Workspace(&params.workspace_id)],
        Method::WorkspaceClose(params) => vec![WorkspaceClosure {
            workspace_id: &params.workspace_id,
            group: params.close_group,
        }],
        // `resolve_worktree_source` falls back to the active workspace when
        // neither a workspace nor a path names the repository.
        Method::WorktreeCreate(params) => {
            worktree_source_refs(params.workspace_id.as_deref(), params.cwd.as_deref())
        }
        Method::WorktreeOpen(params) => {
            worktree_source_refs(params.workspace_id.as_deref(), params.cwd.as_deref())
        }
        Method::WorktreeRemove(params) => vec![WorkspaceClosure {
            workspace_id: &params.workspace_id,
            group: false,
        }],

        Method::ContainerOpen(params) => container_open_target_refs(&params.target),
        Method::SshOpen(params) => std::iter::once(SshHost(&params.host))
            .chain(ssh_open_target_refs(&params.target))
            .collect(),
        Method::SshContainerOpen(params) => std::iter::once(SshHost(&params.host))
            .chain(container_open_target_refs(&params.target))
            .collect(),
        // Lists containers by running `docker` on the host.
        Method::SshContainerList(params) => vec![SshHost(&params.host)],

        Method::TabCreate(params) => tab_create_refs(params),
        // The tab opens in the named workspace, then the source pane's, then
        // the active one, as `tab_inherit_source` resolves it.
        Method::TabCreateInherit(params) => vec![
            pane_in(
                params.source_pane_id.as_deref(),
                params.create.workspace_id.as_deref(),
            ),
            match (
                params.create.workspace_id.as_deref(),
                params.source_pane_id.as_deref(),
            ) {
                (Some(workspace_id), _) => Workspace(workspace_id),
                (None, Some(pane_id)) => WorkspaceOfPane(pane_id),
                (None, None) => ActiveWorkspace,
            },
        ],
        Method::TabFocus(target) => vec![Tab(&target.tab_id)],
        Method::TabClose(target) => vec![Tab(&target.tab_id), ClosingTab(&target.tab_id)],
        Method::TabRename(params) => vec![Tab(&params.tab_id)],
        Method::TabMove(params) => vec![Tab(&params.tab_id)],

        Method::AgentRead(params) => vec![Terminal(&params.target)],
        // The explanation quotes the screen text detection matched.
        Method::AgentExplain(target) => vec![Terminal(&target.target)],
        Method::AgentSendKeys(params) => vec![Terminal(&params.target)],
        Method::AgentRename(params) => vec![Terminal(&params.target)],
        Method::AgentFocus(target) => vec![Terminal(&target.target)],
        Method::AgentStart(params) => vec![Pane(&params.pane_id)],
        Method::AgentPrompt(params) => vec![Terminal(&params.target)],

        Method::TaskSubmit(params) => vec![Terminal(&params.target)],
        Method::TaskGet(target) | Method::TaskCancel(target) | Method::TaskResult(target) => {
            vec![Task(&target.task_id)]
        }
        Method::AssumptionsAsk(params) => vec![Pane(&params.pane_id)],
        Method::AssumptionsGet(target) => vec![Task(&target.task_id)],
        Method::AssumptionsReply(params) => vec![Task(&params.task_id)],
        Method::VerifySendBack(params) => vec![Pane(&params.pane_id)],
        Method::TaskWait(params) => vec![Task(&params.task_id)],
        Method::ChangesList(params) => {
            changes_refs(params.task_id.as_deref(), params.pane_id.as_deref())
        }
        Method::VerifyRun(params) => {
            changes_refs(params.task_id.as_deref(), params.pane_id.as_deref())
        }
        Method::VerifyStatus(params) => {
            changes_refs(params.task_id.as_deref(), params.pane_id.as_deref())
        }
        Method::ChangesDiff(params) => {
            changes_refs(params.task_id.as_deref(), params.pane_id.as_deref())
        }

        Method::PaneSplit(params) | Method::PaneSplitInherit(params) => split_refs(params),
        Method::PaneSwap(params) if params.direction.is_some() => {
            vec![TabOfPane(params.pane_id.as_deref())]
        }
        Method::PaneSwap(params) => {
            let named: Vec<_> = [
                params.pane_id.as_deref(),
                params.source_pane_id.as_deref(),
                params.target_pane_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            .map(Pane)
            .collect();
            if named.is_empty() {
                vec![FocusedPane]
            } else {
                named
            }
        }
        Method::PaneMove(params) => {
            let destination = match &params.destination {
                PaneMoveDestination::Tab {
                    tab_id,
                    target_pane_id,
                    ..
                } => vec![Some(Tab(tab_id)), target_pane_id.as_deref().map(Pane)],
                // Without a workspace the new tab opens beside the pane.
                PaneMoveDestination::NewTab { workspace_id, .. } => {
                    vec![Some(
                        workspace(workspace_id.as_deref())
                            .unwrap_or(WorkspaceOfPane(&params.pane_id)),
                    )]
                }
                PaneMoveDestination::NewWorkspace { .. } => Vec::new(),
            };
            std::iter::once(Pane(&params.pane_id))
                .chain(destination.into_iter().flatten())
                .collect()
        }
        Method::PaneZoom(params) => vec![pane_or_focused(params.pane_id.as_deref())],
        Method::PaneFocusDirection(params) => vec![TabOfPane(params.pane_id.as_deref())],
        Method::PaneResize(params) => vec![TabOfPane(params.pane_id.as_deref())],
        Method::LayoutApply(params) => {
            let named: Vec<_> = [
                params.tab_id.as_deref().map(Tab),
                workspace(params.workspace_id.as_deref()),
            ]
            .into_iter()
            .flatten()
            .collect();
            // Without a target the layout opens as a new tab of the active
            // workspace.
            if named.is_empty() {
                vec![ActiveWorkspace]
            } else {
                named
            }
        }
        // The pane only picks its tab; the ratio applies to that tab's layout.
        Method::LayoutSetSplitRatio(params) => match (&params.pane_id, &params.tab_id) {
            (Some(pane_id), _) => vec![TabOfPane(Some(pane_id))],
            (None, Some(tab_id)) => vec![Tab(tab_id)],
            (None, None) => vec![ActiveTab],
        },

        Method::PaneScroll(params) => vec![Pane(&params.pane_id)],
        Method::PaneClear(target)
        | Method::PaneReconnect(target)
        | Method::PaneEditScrollback(target)
        | Method::PaneFocus(target) => vec![Pane(&target.pane_id)],
        Method::PaneClose(target) => vec![Pane(&target.pane_id), ClosingPane(&target.pane_id)],
        Method::PaneSelectionRead(params) => vec![Pane(&params.pane_id)],
        Method::PaneCopyMotion(params) => vec![Pane(&params.pane_id)],
        Method::PaneCopySearch(params) => vec![Pane(&params.pane_id)],
        Method::PanePromptMotion(params) => vec![Pane(&params.pane_id)],
        Method::PaneCommandOutputRange(params) => vec![Pane(&params.pane_id)],
        Method::PaneInputSet(params) => vec![Pane(&params.pane_id)],
        Method::PaneLinkActivate(params) | Method::PaneLinkResolve(params) => {
            vec![Pane(&params.pane_id)]
        }
        Method::PaneRename(params) => vec![Pane(&params.pane_id)],
        Method::PaneSendText(params) => vec![Pane(&params.pane_id)],
        Method::PaneSendKeys(params) => vec![Pane(&params.pane_id)],
        Method::PaneSendInput(params) => vec![Pane(&params.pane_id)],
        Method::PaneRead(params) => vec![Pane(&params.pane_id)],
        Method::PaneReportAgent(params) => vec![ReportingPane(&params.pane_id)],
        Method::PaneReportAgentSession(params) => vec![ReportingPane(&params.pane_id)],
        Method::PaneReportMetadata(params) => vec![ReportingPane(&params.pane_id)],
        Method::PaneClearAgentAuthority(params) => vec![ReportingPane(&params.pane_id)],
        Method::PaneReleaseAgent(params) => vec![ReportingPane(&params.pane_id)],
        Method::AgentReportUsage(params) => vec![ReportingPane(&params.pane_id)],
        Method::PaneDeclareAgent(params) => vec![Pane(&params.pane_id)],
        Method::RecordingStart(crate::api::schema::RecordingStartParams { target, .. })
        | Method::RecordingStop(crate::api::schema::RecordingStopParams { target }) => match target
        {
            crate::api::schema::RecordingTarget::Workspace { workspace_id } => {
                vec![Workspace(workspace_id)]
            }
            crate::api::schema::RecordingTarget::Pane { pane_id } => vec![Pane(pane_id)],
        },
        Method::PaneWaitForOutput(params) => vec![Pane(&params.pane_id)],
        Method::EventsSubscribe(params) => params
            .subscriptions
            .iter()
            .filter_map(|subscription| match subscription {
                Subscription::PaneOutputMatched { pane_id, .. }
                | Subscription::PaneAgentStatusChanged { pane_id, .. }
                | Subscription::PaneScrollChanged { pane_id } => Some(Pane(pane_id)),
                _ => None,
            })
            .collect(),

        Method::PaneOpenEditor(params) => {
            directory_refs(params.workspace_id.as_deref(), params.pane_id.as_deref())
        }
        Method::PaneOpenFile(params) => {
            directory_refs(params.workspace_id.as_deref(), params.pane_id.as_deref())
        }
        Method::PaneOpenFileWith(params) => {
            directory_refs(params.workspace_id.as_deref(), params.pane_id.as_deref())
        }
        // An explicit pane wins, then the focused pane of the named or the
        // focused workspace, as `directory_target` resolves it.
        Method::DirectoryList(params) => {
            directory_refs(params.workspace_id.as_deref(), params.pane_id.as_deref())
        }
        Method::DirectoryIndex(params) => {
            directory_refs(params.workspace_id.as_deref(), params.pane_id.as_deref())
        }
        Method::PaneDirectoryList(params) => vec![Pane(&params.pane_id)],
        Method::PaneDirectoryIndex(params) => vec![Pane(&params.pane_id)],
        Method::PaneDirectoryOpenEditor(params) => vec![Pane(&params.pane_id)],
        Method::PaneFileRead(params) => vec![Pane(&params.pane_id)],
        Method::PaneDirectoryOpenFile(params) => vec![Pane(&params.pane_id)],
        Method::PaneDirectoryOpenFileWith(params) => vec![Pane(&params.pane_id)],
        Method::PaneFileStat(params) => vec![Pane(&params.pane_id)],
        Method::PaneFileWrite(params) => vec![Pane(&params.pane_id)],
        // Without a pane or terminal the transfer stays on the server's disk.
        Method::PaneUploadBegin(params) => [
            params.pane_id.as_deref().map(Pane),
            params.terminal_id.as_deref().map(Terminal),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Method::PaneDownloadBegin(params) => {
            params.pane_id.as_deref().map(Pane).into_iter().collect()
        }
        Method::PreviewStart(params) => params.pane_id.as_deref().map(Pane).into_iter().collect(),

        Method::AssistStart(params) => vec![Pane(&params.pane_id)],
        Method::AssistRefresh(params) => vec![AssistPane(&params.pane_id)],
    }
}

pub(crate) fn terminal_is_protected(terminal: &TerminalState) -> bool {
    terminal.ssh.as_ref().is_some_and(|ssh| ssh.protected)
        || terminal
            .container
            .as_ref()
            .and_then(|container| container.ssh.as_ref())
            .is_some_and(|ssh| ssh.protected)
}

impl App {
    /// The error response for a public request that would reach a pane on a
    /// protected ssh host, or `None` when it may run.
    pub(crate) fn protected_host_denial(&self, request: &Request) -> Option<String> {
        let denied = api_refs(&request.method)
            .into_iter()
            .find(|reference| self.reaches_protected_host(reference))?;
        let what = match denied {
            ApiRef::SshHost(host) => format!("ssh host {host} is protected"),
            ApiRef::Pane(id) | ApiRef::ReportingPane(id) | ApiRef::AssistPane(id) => {
                format!("pane {id} is on a protected ssh host")
            }
            ApiRef::Terminal(id) => format!("target {id} is on a protected ssh host"),
            ApiRef::Task(id) => format!("task {id} is on a protected ssh host"),
            ApiRef::Tab(id) => format!("tab {id} holds a pane on a protected ssh host"),
            ApiRef::Workspace(id) => {
                format!("workspace {id} holds a pane on a protected ssh host")
            }
            ApiRef::FocusedPane => "the focused pane is on a protected ssh host".to_owned(),
            ApiRef::WorkspaceFocusedPane(id) => {
                format!("the focused pane of workspace {id} is on a protected ssh host")
            }
            ApiRef::ActiveTab => "the active tab holds a pane on a protected ssh host".to_owned(),
            ApiRef::ActiveWorkspace => {
                "the active workspace holds a pane on a protected ssh host".to_owned()
            }
            ApiRef::WorkspaceOfPane(id) => {
                format!("the workspace of pane {id} holds a pane on a protected ssh host")
            }
            ApiRef::ProtectedAssists => {
                return Some(super::responses::encode_error(
                    request.id.clone(),
                    ERROR_CODE,
                    "an Ask AI assist of a pane on a protected ssh host is open, and a live \
                     handoff would drop its protection; close the assist first",
                ));
            }
            ApiRef::TabOfPane(Some(id)) => {
                format!("the tab of pane {id} holds a pane on a protected ssh host")
            }
            ApiRef::TabOfPane(None) => {
                "the tab of the focused pane holds a pane on a protected ssh host".to_owned()
            }
            ApiRef::WorkspaceClosure { workspace_id, .. } => format!(
                "closing workspace {workspace_id} would close a pane on a protected ssh host"
            ),
            ApiRef::ClosingPane(id) => {
                format!("closing pane {id} would close a pane on a protected ssh host")
            }
            ApiRef::ClosingTab(id) => {
                format!("closing tab {id} would close a pane on a protected ssh host")
            }
        };
        Some(super::responses::encode_error(
            request.id.clone(),
            ERROR_CODE,
            format!("{what}; the herdr CLI and API cannot reach it. Use the herdr window instead."),
        ))
    }

    fn reaches_protected_host(&self, reference: &ApiRef<'_>) -> bool {
        match *reference {
            ApiRef::SshHost(host) => crate::ssh_host::protected::current().covers(host),
            // Why the terminal fallback: handlers read pane ids today, but an
            // id they may learn to accept must not pass unchecked.
            ApiRef::Pane(id) => match self.parse_pane_id(id) {
                Some((ws_idx, pane_id)) => self.pane_is_protected(ws_idx, pane_id),
                None => self.terminal_target_is_protected(id),
            },
            ApiRef::ReportingPane(id) => self.parse_pane_id(id).is_some_and(|(ws_idx, pane_id)| {
                self.state
                    .terminal_id_for_pane(ws_idx, pane_id)
                    .and_then(|terminal| self.state.terminals.get(&terminal))
                    .is_some_and(terminal_is_protected)
            }),
            ApiRef::FocusedPane => self.state.active.is_some_and(|ws_idx| {
                self.state
                    .workspaces
                    .get(ws_idx)
                    .and_then(|ws| ws.focused_pane_id())
                    .is_some_and(|pane_id| self.pane_is_protected(ws_idx, pane_id))
            }),
            ApiRef::WorkspaceFocusedPane(id) => self.parse_workspace_id(id).is_some_and(|ws_idx| {
                self.state.workspaces[ws_idx]
                    .focused_pane_id()
                    .is_some_and(|pane_id| self.pane_is_protected(ws_idx, pane_id))
            }),
            // Why the selected one without an active one: worktree and other
            // defaults fall back to it.
            ApiRef::ActiveWorkspace => {
                self.workspace_is_protected(self.state.active.unwrap_or(self.state.selected))
            }
            ApiRef::WorkspaceOfPane(id) => self
                .parse_pane_id(id)
                .is_some_and(|(ws_idx, _)| self.workspace_is_protected(ws_idx)),
            ApiRef::ProtectedAssists => self.state.assists.iter().any(|link| link.protected),
            ApiRef::TabOfPane(id) => {
                let pane = match id {
                    Some(id) => self.parse_pane_id(id),
                    None => self.state.active.and_then(|ws_idx| {
                        Some((
                            ws_idx,
                            self.state.workspaces.get(ws_idx)?.focused_pane_id()?,
                        ))
                    }),
                };
                pane.is_some_and(|(ws_idx, pane_id)| {
                    self.state.workspaces[ws_idx]
                        .find_tab_index_for_pane(pane_id)
                        .is_some_and(|tab_idx| self.tab_is_protected(ws_idx, tab_idx))
                })
            }
            ApiRef::WorkspaceClosure {
                workspace_id,
                group,
            } => self.parse_workspace_id(workspace_id).is_some_and(|ws_idx| {
                let closing = if group {
                    self.state.workspace_group_close_indices(ws_idx)
                } else {
                    self.state.workspace_close_indices(ws_idx)
                };
                std::iter::once(ws_idx)
                    .chain(closing)
                    .any(|index| self.workspace_is_protected(index))
            }),
            // Why the whole group whatever `confirm_close` says: closing the
            // last pane or tab closes the workspace, and the handler may take
            // its linked group with it.
            ApiRef::ClosingPane(id) => self.parse_pane_id(id).is_some_and(|(ws_idx, pane_id)| {
                self.state.close_pane_would_close_workspace(ws_idx, pane_id)
                    && self.group_is_protected(ws_idx)
            }),
            ApiRef::ClosingTab(id) => self.parse_tab_id(id).is_some_and(|(ws_idx, _)| {
                self.state.workspaces[ws_idx].tabs.len() == 1 && self.group_is_protected(ws_idx)
            }),
            ApiRef::ActiveTab => self.state.active.is_some_and(|ws_idx| {
                self.state
                    .workspaces
                    .get(ws_idx)
                    .is_some_and(|ws| self.tab_is_protected(ws_idx, ws.active_tab_index()))
            }),
            ApiRef::Tab(id) => self
                .parse_tab_id(id)
                .is_some_and(|(ws_idx, tab_idx)| self.tab_is_protected(ws_idx, tab_idx)),
            ApiRef::Workspace(id) => self
                .parse_workspace_id(id)
                .is_some_and(|ws_idx| self.workspace_is_protected(ws_idx)),
            ApiRef::Terminal(target) => self.terminal_target_is_protected(target),
            ApiRef::Task(id) => crate::tasks::TaskId::parse(id)
                .and_then(|task_id| self.state.tasks.get(task_id))
                .is_some_and(|task| {
                    if self.state.terminals.contains_key(&task.terminal) {
                        self.terminal_reaches_protected(task.terminal.as_str())
                    } else {
                        task.location
                            .ssh_host
                            .as_deref()
                            .is_some_and(|host| crate::ssh_host::protected::current().covers(host))
                    }
                }),
            ApiRef::AssistPane(id) => self.parse_pane_id(id).is_some_and(|(ws_idx, pane_id)| {
                self.pane_is_protected(ws_idx, pane_id)
                    || self
                        .state
                        .terminal_id_for_pane(ws_idx, pane_id)
                        .and_then(|terminal| self.state.assists.for_either(&terminal))
                        .is_some_and(|link| link.protected)
            }),
        }
    }

    /// The focused pane of the active workspace is on a protected host, or
    /// is the assist of one.
    pub(crate) fn focused_pane_is_protected(&self) -> bool {
        self.reaches_protected_host(&ApiRef::FocusedPane)
    }

    pub(super) fn workspace_is_protected(&self, ws_idx: usize) -> bool {
        self.state.workspaces.get(ws_idx).is_some_and(|ws| {
            (0..ws.tabs.len()).any(|tab_idx| self.tab_is_protected(ws_idx, tab_idx))
        })
    }

    fn group_is_protected(&self, ws_idx: usize) -> bool {
        std::iter::once(ws_idx)
            .chain(self.state.workspace_group_close_indices(ws_idx))
            .any(|index| self.workspace_is_protected(index))
    }

    /// A terminal on a protected host, or the assist of a pane that was.
    pub(crate) fn terminal_reaches_protected(&self, terminal_id: &str) -> bool {
        let Some((id, terminal)) = self.state.terminals.get_key_value(terminal_id) else {
            return false;
        };
        terminal_is_protected(terminal)
            || self
                .state
                .assists
                .for_helper(id)
                .is_some_and(|link| link.protected)
    }

    pub(super) fn pane_is_protected(&self, ws_idx: usize, pane_id: crate::layout::PaneId) -> bool {
        self.state
            .terminal_id_for_pane(ws_idx, pane_id)
            .is_some_and(|terminal| self.terminal_reaches_protected(terminal.as_str()))
    }

    fn tab_is_protected(&self, ws_idx: usize, tab_idx: usize) -> bool {
        self.state
            .workspaces
            .get(ws_idx)
            .and_then(|ws| ws.tabs.get(tab_idx))
            .is_some_and(|tab| {
                tab.panes
                    .values()
                    .any(|pane| self.terminal_reaches_protected(pane.attached_terminal_id.as_str()))
            })
    }

    /// Why both resolutions and every ambiguous candidate: the handler picks
    /// one rule per method, and a name shared with a protected pane must not
    /// slip through because this check chose another.
    fn terminal_target_is_protected(&self, target: &str) -> bool {
        use super::super::terminal_targets::TerminalTargetError;
        [
            self.resolve_terminal_target(target),
            self.resolve_agent_target(target),
        ]
        .into_iter()
        .any(|resolved| match resolved {
            Ok(resolved) => self.terminal_reaches_protected(&resolved.terminal_id),
            Err(TerminalTargetError::Ambiguous { candidates, .. }) => candidates
                .iter()
                .any(|candidate| self.terminal_reaches_protected(&candidate.terminal_id)),
            Err(TerminalTargetError::NotFound { .. }) => false,
        })
    }
}

#[cfg(test)]
mod tests;
