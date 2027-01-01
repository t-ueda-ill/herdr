use super::*;

pub(super) const MIN_TAB_WIDTH: u16 = 8;
pub(super) const NEW_TAB_WIDTH: u16 = 3;
pub(super) const WORKSPACE_HEADER_ROWS: u16 = 2;
const ENDPOINT_ERROR_TIMEOUT_SECS: u64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientShellKeybindingSource {
    Local,
    RemoteLocal,
    Endpoint,
}

pub(crate) struct ClientShellConfig {
    pub(super) sidebar_width: u16,
    pub(super) sidebar_min_width: u16,
    pub(super) sidebar_max_width: u16,
    pub(super) sidebar_start_collapsed: bool,
    pub(super) sidebar_collapsed_mode: SidebarCollapsedModeConfig,
    pub(super) mobile_width_threshold: u16,
    pub(super) tab_bar_position: TabBarPositionConfig,
    pub(super) hide_tab_bar_when_single_tab: bool,
    /// `[ui] layout`: the screen layout to draw, if any.
    pub(super) layout: Option<String>,
    pub(super) spaces: SpacesSidebarConfig,
    pub(super) agents: crate::config::AgentsSidebarConfig,
    pub(super) agent_panel_sort: crate::config::AgentPanelSortConfig,
    pub(super) agent_usage_style: crate::protocol::UsageStyle,
    pub(super) status_indicators: crate::config::StatusIndicatorStyle,
    pub(super) sound_enabled: bool,
    pub(super) toast_delivery: crate::config::ToastDelivery,
    pub(super) toast_delay_seconds: u64,
    pub(super) toast_position: crate::config::ToastHerdrPosition,
    pub(super) copy_on_select: bool,
    pub(super) clipboard_toast_enabled: bool,
    pub(super) clipboard_toast_position: crate::config::ToastClipboardPosition,
    pub(super) theme_name: String,
    pub(super) theme_runtime: crate::app::state::ThemeRuntimeConfig,
    pub(super) palette: Palette,
    pub(super) keybinds: LiveKeybindConfig,
    pub(super) local_keys: crate::config::KeysConfig,
    pub(super) keybinding_source: ClientShellKeybindingSource,
    pub(super) prompt_new_tab_name: bool,
    pub(super) prompt_new_workspace_name: bool,
    pub(super) confirm_close: bool,
    /// The product the Ask AI picker selects first.
    pub(super) assist_product: Option<crate::api::schema::AssistProduct>,
    pub(super) file_viewer_show_hidden: bool,
    pub(super) file_viewer_show_ignored: bool,
    pub(super) file_workbench_keys: std::collections::BTreeMap<String, String>,
    pub(super) files_details: crate::config::DetailsTemplates,
    pub(super) mouse_capture: bool,
    pub(super) mouse_scroll_lines: usize,
    pub(super) right_click_passthrough_modifiers: Option<crossterm::event::KeyModifiers>,
    pub(super) redraw_on_focus_gained: bool,
    pub(super) switch_ascii_input_source_in_prefix: bool,
    pub(super) local_config_path: std::path::PathBuf,
    pub(super) preferences_path: Option<std::path::PathBuf>,
    pub(super) preferences: preferences::ClientChromePreferences,
    pub(super) startup_config_diagnostic: Option<String>,
    pub(super) startup_onboarding: bool,
}

/// Rows above the files in the sidebar: the layer switch and the space row.
pub(super) const SIDEBAR_FILES_TOP: u16 = 2;
/// Smallest files region the sidebar dock uses; narrower falls back left.
pub(super) const SIDEBAR_FILES_MIN_COLS: u16 = 16;
const SIDEBAR_FILES_MIN_ROWS: u16 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ClientShellLayout {
    pub sidebar: Rect,
    pub tab_bar: Rect,
    pub mobile_header: Rect,
    /// The terminals' share of the surface; the whole surface unless the
    /// files workbench is docked beside it.
    pub pane_surface: Rect,
    /// The docked files workbench, only while it is shown in split.
    pub files_region: Option<Rect>,
    /// The draggable line between `files_region` and `pane_surface`.
    pub files_divider: Rect,
}

impl ClientShellLayout {
    /// Whether the terminals sit left of the sidebar, as a layout can place
    /// them, so the sidebar's edge and divider face left.
    pub(super) fn sidebar_divider_on_left(&self) -> bool {
        self.sidebar.width > 0
            && self.pane_surface.width > 0
            && self.pane_surface.right() <= self.sidebar.x
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ClientMobileTarget {
    Machine(ClientEndpointId),
    NewWorkspace,
    Workspace {
        endpoint_id: ClientEndpointId,
        workspace_id: String,
    },
    NewTab,
    Tab {
        endpoint_id: ClientEndpointId,
        tab_id: String,
    },
    Agent {
        endpoint_id: ClientEndpointId,
        pane_id: String,
    },
    Menu(usize),
}

#[derive(Default)]
pub(super) struct ShellHitMap {
    pub(super) machines: Vec<MachineHit>,
    pub(super) workspaces: Vec<WorkspaceHit>,
    pub(super) workspace_body: Rect,
    pub(super) workspace_scrollbar: Rect,
    pub(super) workspace_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) workspace_max_scroll: usize,
    pub(super) tabs: Vec<(Rect, String)>,
    pub(super) panes: Vec<PaneHit>,
    pub(super) popup: Option<PaneHit>,
    pub(super) pane_splits: Vec<PaneSplitHit>,
    pub(super) agents: Vec<(Rect, String)>,
    pub(super) endpoint_agents: Vec<(Rect, ClientEndpointId, String)>,
    pub(super) agent_body: Rect,
    pub(super) agent_scrollbar: Rect,
    pub(super) agent_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) agent_max_scroll: usize,
    pub(super) agent_sort_toggle: Rect,
    /// The usage rows, headings and accounts; a click steps the style.
    pub(super) usage_rows: Vec<Rect>,
    pub(super) sidebar_divider: Rect,
    /// The line between the docked files region and the terminals.
    pub(super) files_divider: Rect,
    pub(super) sidebar_section_divider: Rect,
    pub(super) sidebar_toggle: Rect,
    /// The `spaces` switch of the files layer's header.
    pub(super) sidebar_spaces_layer: Rect,
    /// The `files` switch of the space list's header.
    pub(super) sidebar_files_layer: Rect,
    /// The files layer's row naming the space the files belong to.
    pub(super) files_space_row: Rect,
    pub(super) new_workspace: Rect,
    pub(super) new_tab: Rect,
    pub(super) tab_scroll_left: Rect,
    pub(super) tab_scroll_right: Rect,
    pub(super) mobile_switch: Rect,
    pub(super) mobile_close: Rect,
    pub(super) mobile_targets: Vec<(Rect, ClientMobileTarget)>,
    pub(super) mobile_max_scroll: usize,
    pub(super) global_launcher: Rect,
    pub(super) notification_toast: Rect,
    pub(super) upload_progress: Rect,
    pub(super) global_menu_rows: Vec<(Rect, usize)>,
    pub(super) context_menu_rows: Vec<(Rect, usize)>,
    pub(super) new_workspace_menu_rows: Vec<(Rect, usize)>,
    pub(super) overlay_primary: Rect,
    pub(super) overlay_clear: Rect,
    pub(super) overlay_cancel: Rect,
    pub(super) navigator_popup: Rect,
    pub(super) navigator_search: Rect,
    pub(super) navigator_rows: Vec<(Rect, ClientNavigatorTarget)>,
    pub(super) navigator_scrollbar: Rect,
    pub(super) navigator_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) navigator_open_result: Rect,
    pub(super) goto_result_max_scroll: usize,
    pub(super) goto_result_viewport: usize,
    pub(super) goto_result_back: Rect,
    pub(super) worktree_search: Rect,
    pub(super) worktree_rows: Vec<(Rect, usize)>,
    pub(super) file_viewer_popup: Rect,
    pub(super) file_viewer_filter: Rect,
    pub(super) file_viewer_rows: Vec<(Rect, usize)>,
    pub(super) file_viewer_buttons: Vec<(Rect, FileViewerButton)>,
    pub(super) file_viewer_scroll: usize,
    pub(super) memo_popup: Rect,
    pub(super) memo_body: Rect,
    pub(super) memo_buttons: Vec<(Rect, MemoButton)>,
    pub(super) assumptions_buttons: Vec<(Rect, super::assumptions::AssumptionsButton)>,
    pub(super) assumptions_max_scroll: usize,
    pub(super) verify_buttons: Vec<(Rect, super::verify::VerifyButton)>,
    /// None until the screen was drawn.
    pub(super) verify_scroll: Option<super::verify::VerifyScroll>,
    pub(super) check_results_buttons: Vec<(Rect, super::check_results::CheckResultsButton)>,
    pub(super) check_results_max_scroll: usize,
    pub(super) agent_sessions_buttons: Vec<(Rect, super::agent_sessions::AgentSessionsButton)>,
    pub(super) memo_scroll: usize,
    pub(super) overlay_favorite: Rect,
    /// A list picker's extra action button, such as stopping a preview.
    pub(super) overlay_secondary: Rect,
    pub(super) open_picker_favorites: Vec<(Rect, usize)>,
    pub(super) help_popup: Rect,
    pub(super) help_filter: Rect,
    pub(super) help_scrollbar: Rect,
    pub(super) help_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) help_max_scroll: usize,
    pub(super) settings_popup: Rect,
    pub(super) settings_tabs: Vec<(Rect, ClientSettingsSection)>,
    pub(super) settings_choices: Vec<(Rect, usize)>,
    pub(super) product_announcement_scrollbar: Rect,
    pub(super) product_announcement_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) product_announcement_max_scroll: usize,
    pub(super) release_notes_scrollbar: Rect,
    pub(super) release_notes_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(super) release_notes_max_scroll: usize,
}

#[derive(Clone)]
pub(super) struct PaneHit {
    pub(super) rect: Rect,
    pub(super) inner_rect: Rect,
    pub(super) scrollbar_rect: Option<Rect>,
    pub(super) scroll: Option<crate::pane::ScrollMetrics>,
    pub(super) pane_id: String,
    pub(super) popup: bool,
    pub(super) mouse_reporting: bool,
    pub(super) sgr_pixel_mouse: bool,
    pub(super) pixel_width: u32,
    pub(super) pixel_height: u32,
}

#[derive(Clone)]
pub(super) struct PaneSplitHit {
    pub(super) direction: crate::protocol::PaneSurfaceSplitDirection,
    pub(super) pos: u16,
    pub(super) area: Rect,
    pub(super) hit_rect: Rect,
    pub(super) path: Vec<bool>,
    pub(super) topology_signature: u64,
}

pub(super) struct ClientPaneMouseGesture {
    pub(super) hit: PaneHit,
    pub(super) button: crossterm::event::MouseButton,
    pub(super) stripped_modifiers: crossterm::event::KeyModifiers,
    pub(super) last_event: crossterm::event::MouseEvent,
    pub(super) last_position: crate::protocol::ClientMousePosition,
}

pub(super) struct ClientWorkspacePress {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) workspace_id: String,
    pub(super) start_column: u16,
    pub(super) start_row: u16,
}

pub(super) struct ClientTabPress {
    pub(super) tab_id: String,
    pub(super) workspace_id: String,
    pub(super) start_column: u16,
    pub(super) start_row: u16,
}

/// A retired surface's cells and the tab they show.
pub(super) struct StalePaneFrame {
    pub(super) frame: FrameData,
    /// Why kept: a tab or space change while the resize is pending must not
    /// draw one tab's terminals under another tab.
    pub(super) tab_id: Option<String>,
}

pub(super) enum ClientChromeDrag {
    /// Moving a boundary of a layout's resizable row or column.
    LayoutDivider(crate::screen_layout::resolve::DividerRegion),
    /// Holding a plugin item that can be dropped onto another.
    LayoutItem {
        view: String,
        item_id: String,
        /// The view's revision at the press; a newer one may reuse the id
        /// for another item.
        revision: u64,
    },
    SidebarWidth,
    SidebarSection,
    /// Moving the line between the docked files region and the terminals.
    FilesDivider,
    WorkspaceScrollbar {
        grab_row_offset: u16,
    },
    AgentScrollbar {
        grab_row_offset: u16,
    },
    HelpScrollbar {
        grab_row_offset: u16,
    },
    NavigatorScrollbar {
        grab_row_offset: u16,
    },
    ProductAnnouncementScrollbar {
        grab_row_offset: u16,
    },
    ReleaseNotesScrollbar {
        grab_row_offset: u16,
    },
    Tab {
        tab_id: String,
        workspace_id: String,
        insert_index: Option<usize>,
    },
    Workspace {
        source_workspace_id: String,
        target: Option<(Option<String>, u16)>,
    },
    PaneSplit {
        hit: PaneSplitHit,
        tab_id: String,
        grab_offset: i32,
        last_sent_ratio: Option<f32>,
        last_sent_at: Option<std::time::Instant>,
    },
    PaneScrollbar {
        hit: PaneHit,
        grab_row_offset: u16,
        last_sent_offset: Option<usize>,
        last_sent_at: Option<std::time::Instant>,
    },
}

pub(super) struct WorkspaceHit {
    pub(super) rect: Rect,
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) workspace_id: String,
    pub(super) indented: bool,
    pub(super) group_toggle: Option<(Rect, String)>,
}

#[derive(Debug)]
pub(crate) enum ClientShellAction {
    Endpoint {
        endpoint_id: ClientEndpointId,
        boot_id: String,
        request: Box<crate::api::schema::Request>,
    },
    /// A read-only request to any connected server, active or not.
    EndpointQuery {
        endpoint_id: ClientEndpointId,
        boot_id: String,
        request: Box<crate::api::schema::Request>,
    },
    ClipboardWrite(Vec<u8>),
    OpenSafeWebUrl(String),
    /// A preview's URL, opened with `[preview] open_command` when set.
    /// `tab` is the files tab that started it, whose notice a failure may
    /// update; `None` from the previews picker.
    OpenPreviewUrl {
        url: String,
        tab: Option<u64>,
    },
    ActivateEndpoint {
        endpoint_id: ClientEndpointId,
        target: Option<ClientEndpointFocusTarget>,
    },
    FileSearchCancel {
        boot_id: String,
        params: crate::api::schema::FilesCancelParams,
    },
    FileSurfacePaused,
    ReplayMouse(Vec<crossterm::event::MouseEvent>),
    Keybind(crate::input::KeybindAction),
}

#[derive(Default)]
pub(crate) struct ClientShellInput {
    pub detach: bool,
    pub repaint: bool,
    pub resize: bool,
    pub query_host_appearance: bool,
    pub query_host_theme: bool,
    pub requests: Vec<ClientMessage>,
    pub actions: Vec<ClientShellAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientShellMode {
    Terminal,
    Prefix,
    Navigate,
    Resize,
    Copy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientShellOverlayKind {
    Onboarding,
    ProductAnnouncement,
    ReleaseNotes,
    Rename,
    ConfirmClose,
    Help,
    Navigator,
    GotoResult,
    WorktreeCreate,
    WorktreeOpen,
    WorktreeRemove,
    Previews,
    CommandPalette,
    Assist,
    Assumptions,
    Verify,
    CheckResults,
    AgentSessions,
    OpenPicker,
    FileViewer,
    ContextMenu,
    GlobalMenu,
    NewWorkspaceMenu,
    Settings,
    UploadConfirm,
    Memo,
    RecordingStart,
    RecordingStop,
}

#[derive(Debug)]
pub(super) enum ClientRenameTarget {
    NewWorkspace {
        source_workspace_id: Option<String>,
        cwd: Option<String>,
        suggested_name: String,
    },
    Workspace {
        workspace_id: String,
    },
    NewTab {
        workspace_id: String,
        default_name: String,
        /// Opens a host shell even when the focused pane runs off host.
        host: bool,
    },
    Tab {
        tab_id: String,
        auto_name: bool,
        original_name: String,
    },
    Pane {
        pane_id: String,
    },
}

#[derive(Debug)]
pub(super) struct ClientRenameOverlay {
    pub(super) title: &'static str,
    pub(super) input: TextEditor,
    pub(super) target: ClientRenameTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientNavigatorFilter {
    Blocked,
    Working,
    Idle,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientNavigatorTarget {
    Machine {
        endpoint_id: ClientEndpointId,
    },
    Workspace {
        endpoint_id: ClientEndpointId,
        workspace_id: String,
    },
    Pane {
        endpoint_id: ClientEndpointId,
        pane_id: String,
    },
}

#[derive(Clone, Debug)]
pub(super) struct ClientNavigatorRow {
    pub(super) depth: u8,
    pub(super) label: String,
    pub(super) meta: String,
    pub(super) detail: String,
    pub(super) agent: Option<String>,
    pub(super) status: Option<crate::api::schema::AgentStatus>,
    pub(super) stale: bool,
    pub(super) current: bool,
    pub(super) target: ClientNavigatorTarget,
}

#[derive(Debug)]
pub(super) struct ClientNavigatorOverlay {
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) selected: Option<ClientNavigatorTarget>,
    pub(super) scroll: usize,
    pub(super) filter: Option<ClientNavigatorFilter>,
    /// What the preview read while the picker is open.
    pub(super) tasks: super::goto_preview::GotoTasks,
}

#[derive(Debug, Default)]
pub(super) struct ClientHelpOverlay {
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) scroll: usize,
    /// The files keys as configured when it opened.
    pub(super) files: Vec<(String, String)>,
    /// Opened from the files list, so its keys come first.
    pub(super) files_first: bool,
}

#[derive(Debug)]
pub(super) struct ClientGlobalMenuOverlay {
    pub(super) highlighted: usize,
    /// First visible item. Not kept in the hit map: `render_shell` replaces
    /// that every frame, which would reset the window under the pointer.
    pub(super) scroll: usize,
}

#[derive(Debug)]
pub(super) struct ClientNewWorkspaceMenuOverlay {
    /// `None` until a key or the pointer picks a row: no choice is the
    /// default, so Enter right after opening creates nothing.
    pub(super) highlighted: Option<usize>,
    /// First visible item. Not kept in the hit map: `render_shell` replaces
    /// that every frame, which would reset the window under the pointer.
    pub(super) scroll: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientSettingsSection {
    Theme,
    Indicators,
    Sound,
    Toast,
    Sidebar,
    Usage,
    Integrations,
}

impl ClientSettingsSection {
    pub(super) const ALL: &[Self] = &[
        Self::Theme,
        Self::Indicators,
        Self::Sound,
        Self::Toast,
        Self::Sidebar,
        Self::Usage,
        Self::Integrations,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Indicators => "indicators",
            Self::Sound => "sound",
            Self::Toast => "toasts",
            Self::Sidebar => "sidebar",
            Self::Usage => "usage",
            Self::Integrations => "integrations",
        }
    }
}

#[derive(Debug)]
pub(super) struct ClientSettingsOverlay {
    pub(super) section: ClientSettingsSection,
    pub(super) selected: usize,
    pub(super) original_theme_name: String,
    pub(super) original_palette: Palette,
    pub(super) theme_preview: Option<String>,
    pub(super) integrations: Vec<crate::api::schema::IntegrationInfo>,
    pub(super) integration_messages: Vec<String>,
    pub(super) loading_integrations: bool,
    pub(super) installing_integrations: bool,
}

#[derive(Debug)]
pub(super) struct ClientWorktreeCreateOverlay {
    pub(super) source_workspace_id: String,
    pub(super) repo_name: String,
    pub(super) branch: TextEditor,
    pub(super) checkout_path: String,
    pub(super) error: Option<String>,
    pub(super) creating: bool,
}

#[derive(Debug, Clone)]
pub(super) struct ClientWorktreeOpenEntry {
    pub(super) path: String,
    pub(super) branch: Option<String>,
    pub(super) is_linked_worktree: bool,
    pub(super) is_detached: bool,
    pub(super) open_workspace_id: Option<String>,
    pub(super) label: String,
}

impl ClientWorktreeOpenEntry {
    pub(super) fn status_label(&self) -> &'static str {
        if self.open_workspace_id.is_some() {
            "open"
        } else if self.branch.is_some() {
            ""
        } else if self.is_detached && self.is_linked_worktree {
            "detached"
        } else {
            "root"
        }
    }

    pub(super) fn matches_query(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || format!(
                "{} {} {} {}",
                self.label,
                self.branch.as_deref().unwrap_or_default(),
                self.path,
                self.status_label()
            )
            .to_lowercase()
            .contains(&query)
    }
}

/// The Ask AI picker: which product to open, and where.
#[derive(Debug)]
pub(super) struct ClientAssistOverlay {
    /// The pane the assist will read.
    pub(super) pane_id: String,
    pub(super) products: Vec<crate::api::schema::AssistProductInfo>,
    pub(super) selected: usize,
    pub(super) placement: crate::api::schema::AssistPlacement,
    /// Why kept: the list picker draws a search line, which this short list
    /// never uses.
    pub(super) query: TextEditor,
    /// A start waits for its answer.
    pub(super) starting: bool,
    pub(super) error: Option<String>,
}

/// The running previews of the active server, from `preview.list`.
#[derive(Debug)]
pub(super) struct ClientPreviewsOverlay {
    pub(super) entries: Vec<crate::api::schema::PreviewInfo>,
    pub(super) selected: usize,
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    /// A stop is waiting for its answer.
    pub(super) stopping: bool,
    pub(super) error: Option<String>,
}

impl ClientPreviewsOverlay {
    pub(super) fn new(entries: Vec<crate::api::schema::PreviewInfo>) -> Self {
        Self {
            entries,
            selected: 0,
            query: TextEditor::default(),
            search_focused: false,
            stopping: false,
            error: None,
        }
    }

    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                query.is_empty()
                    || format!("{} {} {}", entry.root, preview_place(entry), entry.port)
                        .to_lowercase()
                        .contains(&query)
            })
            .map(|(index, _)| index)
            .collect()
    }

    pub(super) fn selected_entry_index(&self) -> Option<usize> {
        let filtered = self.filtered_indices();
        filtered
            .contains(&self.selected)
            .then_some(self.selected)
            .or_else(|| filtered.first().copied())
    }
}

/// Where a preview's folder lives, as the picker names it.
pub(super) fn preview_place(preview: &crate::api::schema::PreviewInfo) -> String {
    let Some(location) = &preview.location else {
        return "this host".into();
    };
    match (&location.container, &location.ssh_host) {
        (Some(container), Some(host)) => format!("{container} on {host}"),
        (Some(container), None) => container.clone(),
        (None, Some(host)) => host.clone(),
        (None, None) => String::new(),
    }
}

#[derive(Debug)]
pub(super) struct ClientWorktreeOpenOverlay {
    pub(super) source_workspace_id: String,
    pub(super) entries: Vec<ClientWorktreeOpenEntry>,
    pub(super) selected: usize,
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) error: Option<String>,
    pub(super) opening: bool,
}

impl ClientWorktreeOpenOverlay {
    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.matches_query(&self.query).then_some(index))
            .collect()
    }

    pub(super) fn selected_entry_index(&self) -> Option<usize> {
        let filtered = self.filtered_indices();
        filtered
            .contains(&self.selected)
            .then_some(self.selected)
            .or_else(|| filtered.first().copied())
    }
}

/// What the shared open picker lists and which endpoint method opens a choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenPickerSource {
    SshHost,
    /// First stage of "open container": where docker runs.
    ContainerHost,
    Container,
}

/// Where a container picker's docker daemon runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OpenPickerHost {
    Local,
    Ssh(String),
}

impl OpenPickerHost {
    pub(super) fn ssh_alias(&self) -> Option<String> {
        match self {
            Self::Local => None,
            Self::Ssh(alias) => Some(alias.clone()),
        }
    }

    pub(super) fn display_name(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::Ssh(alias) => alias,
        }
    }

    /// Key of this host's row in the container host picker.
    pub(super) fn history_key(&self) -> String {
        format!("host:{}", self.display_name())
    }
}

/// Host-stage rows kept while the container stage is shown, so Esc returns
/// without asking the server again.
#[derive(Debug)]
pub(super) struct OpenPickerHostStage {
    pub(super) entries: Vec<ClientOpenPickerEntry>,
    pub(super) selected: usize,
}

impl OpenPickerSource {
    pub(super) fn for_action(action: crate::input::KeybindAction) -> Option<Self> {
        match action {
            crate::input::KeybindAction::OpenSshWorkspace => Some(Self::SshHost),
            crate::input::KeybindAction::OpenContainerWorkspace => Some(Self::Container),
            _ => None,
        }
    }
}

/// Stage 1 mixes two kinds of row, so selection cannot follow `open.source`
/// alone. Why not a kind on the overlay: stage 1 rows differ one by one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OpenPickerRowKind {
    /// Rows of the ssh host picker and of the container stage.
    Plain,
    /// Docker host row; selecting it lists that host's containers.
    Host(OpenPickerHost),
    /// Favorited container; selecting it opens it without a listing.
    FavoriteContainer(OpenPickerHost),
}

#[derive(Debug, Clone)]
pub(super) struct ClientOpenPickerEntry {
    /// What the open method expects: an ssh alias or a container reference.
    pub(super) id: String,
    pub(super) title: String,
    pub(super) status: &'static str,
    pub(super) detail: String,
    /// What selecting the row does; see `OpenPickerRowKind`.
    pub(super) kind: OpenPickerRowKind,
    /// Favorites and history identity; see `ClientOpenPickerPreferences`.
    pub(super) key: String,
    pub(super) is_default: bool,
    /// Copied from the favorites at reorder time so drawing needs no lookup.
    pub(super) favorite: bool,
    /// Position in the server's listing. Why not rely on a stable sort:
    /// `entries` is sorted in place, so a later reorder would otherwise keep
    /// the previous order instead of the server's.
    pub(super) listing_order: usize,
}

impl ClientOpenPickerEntry {
    pub(super) fn container_host(host: OpenPickerHost, detail: String) -> Self {
        Self {
            id: host.display_name().to_owned(),
            title: host.display_name().to_owned(),
            status: "",
            detail,
            key: host.history_key(),
            kind: OpenPickerRowKind::Host(host),
            is_default: false,
            favorite: false,
            listing_order: 0,
        }
    }

    /// A favorited container shown on the host stage. `id` is the saved name:
    /// the server resolves it with `docker inspect`, so no listing is needed.
    pub(super) fn favorite_container(host: OpenPickerHost, name: String) -> Self {
        let (title, detail) = match &host {
            OpenPickerHost::Local => (name.clone(), "local docker".to_owned()),
            OpenPickerHost::Ssh(alias) => (format!("{name}@{alias}"), format!("docker on {alias}")),
        };
        Self {
            key: format!("container:{}:{name}", host.display_name()),
            id: name,
            title,
            status: "",
            detail,
            kind: OpenPickerRowKind::FavoriteContainer(host),
            is_default: false,
            favorite: false,
            listing_order: 0,
        }
    }

    pub(super) fn ssh_host(alias: String, hostname: Option<String>, user: Option<String>) -> Self {
        // ssh connects to the alias itself when the block names no HostName.
        let detail = match (user, hostname) {
            (Some(user), hostname) => format!("{user}@{}", hostname.as_deref().unwrap_or(&alias)),
            (None, Some(hostname)) => hostname,
            (None, None) => String::new(),
        };
        Self {
            id: alias.clone(),
            key: format!("ssh:{alias}"),
            title: alias,
            status: "",
            detail,
            kind: OpenPickerRowKind::Plain,
            is_default: false,
            favorite: false,
            listing_order: 0,
        }
    }

    /// `host` is the docker host the listing came from; it scopes the key so
    /// equally named containers on two hosts are remembered apart.
    pub(super) fn container(
        info: crate::api::schema::ContainerInfoDto,
        host: &OpenPickerHost,
    ) -> Self {
        let detail = match (info.project, info.service, info.working_dir) {
            (Some(project), Some(service), _) => format!("{project}/{service}"),
            (_, _, Some(working_dir)) => working_dir,
            _ => info.id.chars().take(12).collect(),
        };
        Self {
            // Why not the Compose reference: replicas of one service share it,
            // and resolving it opens the first replica by name for every row.
            id: info.id,
            // Why not the docker id: a recreated container keeps its name but
            // not its id, and the favorite should survive that.
            key: format!("container:{}:{}", host.display_name(), info.name),
            title: info.name,
            status: if info.is_default { "default" } else { "" },
            detail,
            kind: OpenPickerRowKind::Plain,
            is_default: info.is_default,
            favorite: false,
            listing_order: 0,
        }
    }

    pub(super) fn matches_query(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || format!("{} {}", self.title, self.detail)
                .to_lowercase()
                .contains(&query)
    }
}

#[derive(Debug)]
pub(super) struct ClientOpenPickerOverlay {
    pub(super) source: OpenPickerSource,
    pub(super) entries: Vec<ClientOpenPickerEntry>,
    pub(super) selected: usize,
    pub(super) query: TextEditor,
    pub(super) search_focused: bool,
    pub(super) error: Option<String>,
    pub(super) opening: bool,
    /// Docker host of the container stage; unused by the other stages.
    pub(super) host: OpenPickerHost,
    /// Present when the container stage was reached through the host stage.
    pub(super) host_stage: Option<OpenPickerHostStage>,
}

impl ClientOpenPickerOverlay {
    /// Opens with the filter focused so typing narrows the list at once.
    pub(super) fn new(
        source: OpenPickerSource,
        mut entries: Vec<ClientOpenPickerEntry>,
        memory: &preferences::ClientOpenPickerPreferences,
    ) -> Self {
        for (listing_order, entry) in entries.iter_mut().enumerate() {
            entry.listing_order = listing_order;
        }
        let mut overlay = Self {
            source,
            entries,
            selected: 0,
            query: TextEditor::default(),
            search_focused: true,
            error: None,
            opening: false,
            host: OpenPickerHost::Local,
            host_stage: None,
        };
        overlay.reorder(memory);
        overlay.selected = 0;
        overlay
    }

    /// Sorts `entries` in place, so filtering and row hits keep the order
    /// without a separate index map. The selection follows its entry.
    pub(super) fn reorder(&mut self, memory: &preferences::ClientOpenPickerPreferences) {
        let ranking = memory.ranking();
        let mut ranked = std::mem::take(&mut self.entries)
            .into_iter()
            .enumerate()
            .map(|(position, mut entry)| {
                entry.favorite = ranking.is_favorite(&entry.key);
                (position, entry)
            })
            .collect::<Vec<_>>();
        ranked.sort_by_cached_key(|(_, entry)| {
            let (tier, recent) = ranking.rank(&entry.key, entry.is_default);
            match entry.kind {
                // Always above the host rows, and tier 0 even once unstarred:
                // a row that dropped below the hosts on `*` would be easy to
                // lose and could not be restored where it was.
                OpenPickerRowKind::FavoriteContainer(_) => (0u8, 0u8, recent, entry.listing_order),
                _ => (1, tier, recent, entry.listing_order),
            }
        });
        if let Some(selected) = ranked
            .iter()
            .position(|(position, _)| *position == self.selected)
        {
            self.selected = selected;
        }
        self.entries = ranked.into_iter().map(|(_, entry)| entry).collect();
    }

    pub(super) fn filtered_indices(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| entry.matches_query(&self.query).then_some(index))
            .collect()
    }

    pub(super) fn selected_entry_index(&self) -> Option<usize> {
        let filtered = self.filtered_indices();
        filtered
            .contains(&self.selected)
            .then_some(self.selected)
            .or_else(|| filtered.first().copied())
    }
}

#[derive(Debug)]
pub(super) struct ClientWorktreeRemoveOverlay {
    pub(super) workspace_id: String,
    pub(super) path: String,
    pub(super) error: Option<String>,
    pub(super) removing: bool,
    pub(super) force_confirmation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientContextMenuAction {
    Rename,
    Close,
    NewWorktree,
    OpenWorktree,
    RemoveWorktree,
    ToggleGroup,
    BrowseFiles,
    StartRecording,
    StopRecording,
    NewTab,
    NewHostTab,
    RenamePane,
    ClearPaneName,
    SwapWithFocusedPane,
    SplitRight,
    SplitDown,
    Zoom,
    ToggleRightClickPassthrough,
    AskAi,
    SendLatestToAssist,
    CheckAssumptions,
    RunChecks,
    CheckResults,
    ClosePane,
}

#[derive(Debug)]
pub(super) enum ClientContextMenuTarget {
    Workspace {
        workspace_id: String,
        is_git: bool,
        is_linked_worktree: bool,
        has_worktree_children: bool,
        close_group: bool,
        collapsed: bool,
        /// `None` while the session records every pane (`herdr --log`);
        /// otherwise whether the space records now.
        recording: Option<bool>,
    },
    Tab {
        tab_id: String,
        workspace_id: String,
        /// The focused pane runs off host, so a plain host tab is a choice.
        offers_host_tab: bool,
    },
    Pane {
        pane_id: String,
        workspace_id: String,
        source_pane_id: Option<String>,
        has_manual_label: bool,
        right_click_passthrough: bool,
        /// The server opens assists and this pane is not one.
        offers_ask_ai: bool,
        offers_assumptions: bool,
        offers_checks: bool,
        offers_check_results: bool,
        /// The pane is an assist or has one.
        offers_send_latest: bool,
    },
}

#[derive(Debug)]
pub(super) struct ClientContextMenuOverlay {
    pub(super) target: ClientContextMenuTarget,
    pub(super) x: u16,
    pub(super) y: u16,
    pub(super) highlighted: usize,
    /// First visible item. Not kept in the hit map: `render_shell` replaces
    /// that every frame, which would reset the window under the pointer.
    pub(super) scroll: usize,
}

pub(super) struct ClientContextMenuItem {
    pub(super) label: &'static str,
    pub(super) action: ClientContextMenuAction,
}

#[derive(Debug)]
pub(super) struct ClientTabCloseConfirmation {
    pub(super) pane_id: Option<String>,
    pub(super) tab_id: String,
    pub(super) workspace: WorkspaceNavigationTarget,
}

/// Asks before an upload past a `ui.upload_confirm_*` threshold (spec Q16).
#[derive(Debug)]
pub(super) struct ClientUploadConfirmOverlay {
    pub(super) job: u64,
    pub(super) title: String,
    pub(super) detail: String,
}

#[derive(Debug)]
pub(super) struct ClientConfirmCloseOverlay {
    pub(super) workspace_id: String,
    pub(super) close_group: bool,
    pub(super) tab_target: Option<ClientTabCloseConfirmation>,
    pub(super) title: String,
    pub(super) detail: String,
}

#[derive(Debug)]
pub(super) enum ClientShellOverlay {
    Onboarding,
    ProductAnnouncement(crate::app::state::ProductAnnouncementState),
    ReleaseNotes(crate::app::state::ReleaseNotesState),
    Rename(ClientRenameOverlay),
    ConfirmClose(ClientConfirmCloseOverlay),
    Help(ClientHelpOverlay),
    Navigator(ClientNavigatorOverlay),
    GotoResult(Box<super::goto_result::ClientGotoResultOverlay>),
    WorktreeCreate(ClientWorktreeCreateOverlay),
    WorktreeOpen(ClientWorktreeOpenOverlay),
    WorktreeRemove(ClientWorktreeRemoveOverlay),
    Previews(ClientPreviewsOverlay),
    CommandPalette(super::command_palette::ClientCommandPaletteOverlay),
    Assist(ClientAssistOverlay),
    Assumptions(super::assumptions::ClientAssumptionsOverlay),
    Verify(super::verify::ClientVerifyOverlay),
    CheckResults(super::check_results::ClientCheckResultsOverlay),
    AgentSessions(Box<super::agent_sessions::ClientAgentSessionsOverlay>),
    OpenPicker(ClientOpenPickerOverlay),
    FileViewer(Box<ClientFileViewerOverlay>),
    ContextMenu(ClientContextMenuOverlay),
    GlobalMenu(ClientGlobalMenuOverlay),
    NewWorkspaceMenu(ClientNewWorkspaceMenuOverlay),
    Settings(ClientSettingsOverlay),
    UploadConfirm(ClientUploadConfirmOverlay),
    Memo(ClientMemoOverlay),
    RecordingStart(super::recording::ClientRecordingOverlay),
    RecordingStop(super::recording::ClientRecordingStopOverlay),
}

impl ClientShellOverlay {
    pub(super) fn kind(&self) -> ClientShellOverlayKind {
        match self {
            Self::Onboarding => ClientShellOverlayKind::Onboarding,
            Self::ProductAnnouncement(_) => ClientShellOverlayKind::ProductAnnouncement,
            Self::ReleaseNotes(_) => ClientShellOverlayKind::ReleaseNotes,
            Self::Rename(_) => ClientShellOverlayKind::Rename,
            Self::ConfirmClose(_) => ClientShellOverlayKind::ConfirmClose,
            Self::Help(_) => ClientShellOverlayKind::Help,
            Self::Navigator(_) => ClientShellOverlayKind::Navigator,
            Self::GotoResult(_) => ClientShellOverlayKind::GotoResult,
            Self::WorktreeCreate(_) => ClientShellOverlayKind::WorktreeCreate,
            Self::WorktreeOpen(_) => ClientShellOverlayKind::WorktreeOpen,
            Self::WorktreeRemove(_) => ClientShellOverlayKind::WorktreeRemove,
            Self::Previews(_) => ClientShellOverlayKind::Previews,
            Self::CommandPalette(_) => ClientShellOverlayKind::CommandPalette,
            Self::Assist(_) => ClientShellOverlayKind::Assist,
            Self::Assumptions(_) => ClientShellOverlayKind::Assumptions,
            Self::Verify(_) => ClientShellOverlayKind::Verify,
            Self::CheckResults(_) => ClientShellOverlayKind::CheckResults,
            Self::AgentSessions(_) => ClientShellOverlayKind::AgentSessions,
            Self::OpenPicker(_) => ClientShellOverlayKind::OpenPicker,
            Self::FileViewer(_) => ClientShellOverlayKind::FileViewer,
            Self::ContextMenu(_) => ClientShellOverlayKind::ContextMenu,
            Self::GlobalMenu(_) => ClientShellOverlayKind::GlobalMenu,
            Self::NewWorkspaceMenu(_) => ClientShellOverlayKind::NewWorkspaceMenu,
            Self::Settings(_) => ClientShellOverlayKind::Settings,
            Self::UploadConfirm(_) => ClientShellOverlayKind::UploadConfirm,
            Self::Memo(_) => ClientShellOverlayKind::Memo,
            Self::RecordingStart(_) => ClientShellOverlayKind::RecordingStart,
            Self::RecordingStop(_) => ClientShellOverlayKind::RecordingStop,
        }
    }
}

#[derive(Debug)]
pub(super) enum PendingEndpointKind {
    Generic,
    ProductAnnouncementDismiss {
        version: String,
        id: String,
    },
    ReleaseNotesDismiss,
    PopupCommand,
    ReloadConfig,
    IntegrationList,
    IntegrationInstall,
    PrepareWorktreeCreate {
        workspace_id: String,
    },
    PrepareWorktreeOpen {
        workspace_id: String,
    },
    PrepareWorktreeRemove {
        workspace_id: String,
    },
    WorktreeCreate,
    WorktreeOpen,
    WorktreeRemove {
        forced: bool,
    },
    /// `remember` is the folder and input choice to keep once it starts;
    /// `quick` says the shortcut started it without the dialog.
    RecordingStart {
        remember: super::recording::RecordingChoice,
        quick: bool,
    },
    /// Opens the previews picker with the answer.
    PreviewList,
    PreviewStop {
        preview_id: String,
    },
    /// Ask AI… on `pane_id` waits for the products the server has.
    AssistProducts {
        pane_id: String,
    },
    AssistStart,
    AssistRefresh,
    AssistList,
    AssumptionsAsk {
        pane_id: String,
    },
    AssumptionsGet,
    /// Keeps the replies: allowing an off-host agent sends them again.
    AssumptionsReply {
        pane_id: String,
        task_id: String,
        replies: Vec<crate::api::schema::AssumptionReply>,
    },
    VerifyRun,
    VerifyAllow {
        verify_id: String,
    },
    /// `screen` is the results screen that asked.
    VerifyStatus {
        screen: u64,
    },
    /// Reads what the checks wrote; `status` is what the files said before.
    VerifyOutput {
        screen: u64,
        status: Option<Box<crate::api::schema::VerifyStatus>>,
    },
    VerifySendBack {
        screen: u64,
    },
    AgentSessionMark {
        screen: u64,
    },
    AgentSessionOpen {
        screen: u64,
    },
    PrepareOpenPicker(OpenPickerSource),
    /// Lists one docker host's containers for the second picker stage.
    ListContainers(OpenPickerHost),
    FileViewer(FileViewerRequest),
    Investigation(investigation::FileRequest),
    FileSurfacePause,
    /// `history_keys` are recorded only once the workspace exists.
    OpenPicker {
        history_keys: Vec<String>,
    },
    SelectionCopy,
    PaneScroll {
        pane_id: String,
        serial: u64,
    },
    WordSelection {
        pane_id: String,
        absolute_row: u32,
        generation: u64,
    },
    PaneLinkResolve {
        target: super::link_hover::LinkHoverTarget,
    },
    PaneLinkActivate {
        pane_id: String,
        inner_rect: Rect,
        fallback_events: Vec<crossterm::event::MouseEvent>,
    },
    CopyMotion {
        pane_id: String,
        origin: crate::api::schema::PaneTextPoint,
        session_generation: u64,
    },
    CopySearch {
        pane_id: String,
        origin: crate::api::schema::PaneTextPoint,
        query: String,
        direction: crate::api::schema::PaneCopySearchDirection,
        repeat: bool,
        generation: u64,
        session_generation: u64,
    },
    CopyCommandOutput {
        pane_id: String,
        origin: crate::api::schema::PaneTextPoint,
        session_generation: u64,
    },
}

pub(super) struct PendingEndpointRequest {
    pub(super) boot_id: String,
    pub(super) method_name: String,
    pub(super) confirmation_workspace_id: Option<String>,
    pub(super) kind: PendingEndpointKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ClientEndpointNoticeKind {
    Unsupported,
    Rejected,
    Timeout,
    Unavailable,
    /// An upload published its files.
    Uploaded,
    /// An upload failed, was refused, or was cancelled.
    UploadFailed,
    /// A pane started recording from the shortcut.
    Recording,
    /// A file the client wrote for the user, such as a layout copy.
    Written,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ClientEndpointNoticeKey {
    pub(super) boot_id: String,
    pub(super) kind: ClientEndpointNoticeKind,
    pub(super) code: String,
}

pub(super) struct ClientVisibleEndpointNotice {
    pub(super) key: ClientEndpointNoticeKey,
    pub(super) title: String,
    pub(super) body: String,
    pub(super) deadline: std::time::Instant,
}

pub(crate) struct ClientShellEndpointError {
    pub code: Option<String>,
    pub message: String,
}

pub(crate) enum ClientShellNotificationEffect {
    Sound {
        sound: crate::sound::Sound,
        agent: Option<String>,
    },
    Terminal {
        title: String,
        body: Option<String>,
    },
    System {
        title: String,
        body: Option<String>,
        #[cfg(windows)]
        target: Option<ClientSystemNotificationTarget>,
    },
}

#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClientSystemNotificationTarget {
    pub(crate) endpoint_id: ClientEndpointId,
    pub(crate) boot_id: String,
    pub(crate) pane_id: String,
}

pub(super) struct ClientPendingNotification {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) event: SemanticNotification,
    pub(super) deadline: std::time::Instant,
    pub(super) expires_at: std::time::Instant,
    pub(super) validate_state: bool,
}

pub(super) struct ClientVisibleNotification {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) event: SemanticNotification,
    pub(super) deadline: std::time::Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientInputTarget {
    Pane(String),
    Popup(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClientInputContext {
    pub(super) investigation: Option<(u64, investigation::Focus, bool)>,
    pub(super) mode: ClientShellMode,
    pub(super) overlay: Option<ClientShellOverlayKind>,
    pub(super) popup_terminal_id: Option<String>,
    pub(super) popup_pending: bool,
    pub(super) retained_selection: bool,
}

type ClientInputLeases = crate::input::InputLeaseTable<u8, ClientInputContext, ClientInputTarget>;

#[derive(Clone, Debug)]
pub(super) struct ClientPaneClick {
    pub(super) pane_id: String,
    pub(super) viewport_row: u16,
    pub(super) col: u16,
    pub(super) at: std::time::Instant,
}

impl ClientPaneClick {
    pub(super) fn is_double_click_for(&self, next: &Self) -> bool {
        self.pane_id == next.pane_id
            && next.at.duration_since(self.at) <= std::time::Duration::from_millis(350)
            && self.viewport_row.abs_diff(next.viewport_row) <= 1
            && self.col.abs_diff(next.col) <= 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientSelectionAutoscrollDirection {
    Up,
    Down,
}

#[derive(Clone, Debug)]
pub(super) struct ClientSelectionAutoscroll {
    pub(super) pane_id: String,
    pub(super) direction: ClientSelectionAutoscrollDirection,
    pub(super) last_mouse_column: u16,
    pub(super) last_mouse_row: u16,
    pub(super) inner_rect: Rect,
    pub(super) offset_from_bottom: usize,
    pub(super) max_offset_from_bottom: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClientCopySelection {
    Character {
        anchor: crate::api::schema::PaneTextPoint,
    },
    Linewise {
        anchor_row: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClientCopySearchPrompt {
    pub(super) direction: crate::api::schema::PaneCopySearchDirection,
    pub(super) query: TextEditor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClientCopyOperation {
    Motion(crate::api::schema::PaneCopyMotion),
    PromptMotion(crate::api::schema::PanePromptDirection),
    CommandOutput,
    Search {
        query: String,
        direction: crate::api::schema::PaneCopySearchDirection,
        repeat: bool,
    },
}

pub(super) struct ClientCopySearchResult {
    pub(super) content_revision: u64,
    pub(super) matches: Vec<crate::api::schema::PaneTextRange>,
    pub(super) total: u64,
    pub(super) current: Option<usize>,
    pub(super) current_global: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ClientCopyModeState {
    pub(super) pane_id: String,
    pub(super) content_revision: u64,
    pub(super) geometry: (u16, u16),
    pub(super) alternate_screen_active: bool,
    pub(super) cursor: crate::api::schema::PaneTextPoint,
    pub(super) offset_from_bottom: usize,
    pub(super) max_offset_from_bottom: usize,
    pub(super) entry_offset_from_bottom: usize,
    pub(super) selection: Option<ClientCopySelection>,
    pub(super) search_prompt: Option<ClientCopySearchPrompt>,
    pub(super) search_query: String,
    pub(super) search_direction: Option<crate::api::schema::PaneCopySearchDirection>,
    pub(super) search_matches: Vec<crate::api::schema::PaneTextRange>,
    pub(super) search_total: u64,
    pub(super) search_current: Option<usize>,
    pub(super) search_current_global: Option<u64>,
    pub(super) search_generation: u64,
    pub(super) copy_after_search: bool,
}

pub(crate) struct ClientShellState {
    pub(super) machine_diagnostics: super::machine_diagnostics::MachineDiagnostics,
    pub(super) config: ClientShellConfig,
    pub(super) snapshot: Option<Box<ClientShellSnapshot>>,
    pub(super) active_snapshot_generation: Option<u64>,
    pub(super) pane_surface_generation: Option<u64>,
    pub(super) pane_surface: Option<PaneSurfaceFrame>,
    /// A future projection surface waits here until its matching snapshot arrives. The visible
    /// pane surface always remains an exact snapshot pair.
    pub(super) pending_pane_surface: Option<PaneSurfaceFrame>,
    /// The cells of the surface a resize retired, drawn in its place until
    /// the resized one arrives. Why not a blank pane area: every step of a
    /// divider drag retires the surface, and blanks between steps flash.
    pub(super) stale_pane_frame: Option<StalePaneFrame>,
    pub(super) graphics: crate::kitty_graphics::surface::ClientState,
    pub(super) graphics_cell_size: crate::kitty_graphics::HostCellSize,
    pub(super) popup_terminal_id: Option<String>,
    pub(super) sidebar_collapsed: bool,
    pub(super) sidebar_collapsed_manual: bool,
    pub(super) sidebar_width: u16,
    pub(super) sidebar_width_manual: bool,
    /// The sidebar width while it shows the files, dragged apart from the
    /// space list's; `None` until dragged, so the two start equal.
    pub(super) files_sidebar_width: Option<u16>,
    /// The chosen screen layout; `None` keeps the shell's own arrangement.
    pub(super) screen_layout: Option<super::shell_layout::ShellScreenLayout>,
    /// The layouts to choose from: the files in `layouts/` and the active
    /// server's plugin layouts.
    pub(super) layout_store: crate::screen_layout::store::LayoutStore,
    pub(super) layout_plugins: super::layout_runtime::LayoutPlugins,
    pub(super) layouts_scanned_at: Option<std::time::Instant>,
    /// A layout a command chose, over `[ui] layout`, kept across attaches.
    pub(super) layout_override: Option<String>,
    /// Cells each layout's boundaries were dragged to, kept across attaches.
    pub(super) layout_sizes: super::preferences::LayoutSizes,
    /// The layout overlay open, by id.
    pub(super) layout_overlay: Option<String>,
    /// The open overlay's cut the last frame drew.
    pub(super) layout_overlay_hits: Option<std::sync::Arc<crate::screen_layout::resolve::Resolved>>,
    /// The theme's palette while a layout's colours replace some of it.
    pub(super) layout_base_palette: Option<crate::app::state::Palette>,
    /// What the user changed in each plugin view: scroll, folds, highlight.
    pub(super) layout_view_uis: super::layout_views::ViewUis,
    /// Presses in the plugin views the last frame drew.
    pub(super) layout_view_hits: Vec<super::layout_views::ViewHit>,
    /// A plugin item's menu, open over everything else.
    pub(super) layout_menu: Option<super::layout_mouse::LayoutMenu>,
    /// When the shell started, to turn picture frames.
    pub(super) layout_clock: std::time::Instant,
    /// Milliseconds on `layout_clock` at the last tick.
    pub(super) layout_frame_clock: u128,
    pub(super) sidebar_section_split: f32,
    pub(super) sidebar_section_split_manual: bool,
    pub(super) agent_panel_sort_manual: bool,
    /// Set once the usage heading is clicked, so a config reload keeps it.
    pub(super) agent_usage_style_manual: bool,
    pub(super) last_sidebar_divider_click: Option<std::time::Instant>,
    /// The divider under the pointer when it last moved, to repaint only
    /// when the pointer crosses onto or off a divider.
    pub(super) hovered_divider: Option<super::divider_highlight::ChromeDivider>,
    /// Where the pointer last was. Why the point rather than the divider:
    /// each frame resolves it against its own hit map, so a divider that
    /// moves away from a still pointer loses its highlight.
    pub(super) divider_pointer: Option<(u16, u16)>,
    pub(super) chrome_drag: Option<ClientChromeDrag>,
    pub(super) workspace_press: Option<ClientWorkspacePress>,
    pub(super) tab_press: Option<ClientTabPress>,
    pub(super) collapsed_groups: HashSet<String>,
    pub(super) remote_collapsed_groups: HashMap<ClientEndpointId, HashSet<String>>,
    pub(super) open_picker_memory: preferences::ClientOpenPickerPreferences,
    pub(super) search_memory: crate::api::search::SearchMemory,
    pub(super) workspace_scroll: usize,
    pub(super) agent_scroll: usize,
    pub(super) pending_agent_reveal: Option<(ClientEndpointId, String)>,
    pub(super) tab_scroll: usize,
    pub(super) mobile_switcher_scroll: usize,
    pub(super) reveal_focused_workspace: bool,
    pub(super) reveal_mobile_workspace: bool,
    pub(super) mobile_switcher_suspended: bool,
    pub(super) reveal_focused_tab: bool,
    pub(super) last_tab_bar_width: Option<u16>,
    pub(super) last_composed_size: Option<(u16, u16)>,
    pub(super) last_composed_at: Option<std::time::Instant>,
    pub(super) selection_repaint_deadline: Option<std::time::Instant>,
    /// Epoch seconds up to which passed usage resets were redrawn.
    pub(super) usage_resets_drawn_until: i64,
    pub(super) hits: ShellHitMap,
    /// The chosen layout's cut the last frame drew, for presses on its
    /// tabs, boundaries and views.
    pub(super) layout_hits: Option<std::sync::Arc<crate::screen_layout::resolve::Resolved>>,
    /// The shown layout's edit, while its edit mode is on.
    pub(super) layout_edit: Option<super::layout_edit::LayoutEdit>,
    pub(super) endpoints: Vec<ClientShellEndpoint>,
    pub(super) active_endpoint_id: ClientEndpointId,
    pub(super) collapsed_endpoints: HashSet<ClientEndpointId>,
    pub(super) mode: ClientShellMode,
    pub(super) navigate_workspace_id: Option<WorkspaceNavigationTarget>,
    pub(super) pending_workspace_highlight: Option<PendingWorkspaceHighlight>,
    pub(super) reveal_navigation_workspace: bool,
    /// The space whose nested agent rows the next frame scrolls into view.
    /// A space to scroll into view, and the agent under it when known.
    pub(super) reveal_agent_space: Option<(ClientEndpointId, String, Option<String>)>,
    pub(super) overlay: Option<ClientShellOverlay>,
    pub(super) previous_pane_id: Option<String>,
    pub(super) pane_mouse_gesture: Option<ClientPaneMouseGesture>,
    pub(super) link_hover: Option<super::link_hover::LinkHover>,
    pub(super) url_click_consumes_until_up: bool,
    /// The host terminal reports key releases (Kitty event types), so text
    /// presses can be tracked until their release arrives.
    pub(super) host_reports_key_releases: bool,
    /// The host tty's erase character is `^H`: a raw 0x08 is Backspace, not
    /// Ctrl+H (MobaXterm, PuTTY-style terminals; tmux reads VERASE the same way).
    pub(super) host_erase_is_ctrl_h: bool,
    /// The focused pane asks for every key as an escape code, so Herdr pushed
    /// report-all to the host; plain text input then reaches it as text.
    pub(super) host_reports_all_keys: bool,
    pub(super) replaying_url_click: bool,
    pub(super) selection: Option<crate::selection::Selection<String>>,
    pub(super) last_pane_click: Option<ClientPaneClick>,
    pub(super) selection_autoscroll: Option<ClientSelectionAutoscroll>,
    pub(super) selection_autoscroll_deadline: Option<std::time::Instant>,
    pub(super) selection_highlight_clear_deadline: Option<std::time::Instant>,
    pub(super) word_selection_gesture: Option<ClientWordSelection>,
    pub(super) word_selection_generation: u64,
    pub(super) copy_mode: Option<ClientCopyModeState>,
    pub(super) copy_session_generation: u64,
    pub(super) copy_operation_in_flight: bool,
    pub(super) copy_operation_queue: VecDeque<ClientCopyOperation>,
    pub(super) copy_input_queue: VecDeque<crate::input::TerminalKey>,
    pub(super) next_scroll_serial: u64,
    pub(super) pane_scroll_in_flight: HashMap<String, u64>,
    pub(super) pane_scroll_queued: HashMap<String, usize>,
    pub(super) pane_scroll_targets: HashMap<String, usize>,
    /// The clipboard memo. Why here, not in its overlay: closing the popup
    /// keeps the text until this client exits.
    pub(super) memo: super::memo_editor::MemoEditor,
    /// The last folder and input choice that started a recording, for each
    /// server: the folder is a path on that server's machine.
    pub(super) recording_choices: HashMap<ClientEndpointId, super::recording::RecordingChoice>,
    pub(super) copy_feedback: Option<crate::app::state::CopyFeedback>,
    pub(super) copy_feedback_deadline: Option<std::time::Instant>,
    pub(super) host_mouse_pixels: Option<crate::input::mouse::HostPixels>,
    pub(super) input_leases: ClientInputLeases,
    pub(super) popup_pending: bool,
    pub(super) popup_pending_deadline: Option<std::time::Instant>,
    pub(super) next_request_id: u64,
    /// Tags file viewer requests so answers for a replaced root are dropped.
    pub(super) file_viewer_generation: u64,
    pub(super) workbench: investigation::Workbench,
    pub(super) investigation_hits: investigation::Hits,
    pub(super) pending_requests: HashMap<String, PendingEndpointRequest>,
    pub(super) endpoint_queries: HashMap<String, super::endpoint_queries::PendingEndpointQuery>,
    /// A selection waiting for a Go to read on its server to finish.
    pub(crate) deferred_query_activation: Option<crate::client::endpoint::EndpointActivationIntent>,
    /// Assists of the active server, from `assist.list` and `assist.start`.
    pub(super) assist_links: Vec<crate::api::schema::AssistInfo>,
    /// Ask AI waits for `assist.products` or `assist.start`; a second ask
    /// sends nothing until the answer arrives.
    pub(super) assist_pending: bool,
    pub(super) assumptions: super::assumptions::AssumptionMarks,
    pub(super) check_marks: super::check_results::CheckMarks,
    /// When that wait ends. Why apart from the intent: the retried
    /// activation keeps the first deadline.
    pub(crate) query_activation_deadline: Option<(ClientEndpointId, std::time::Instant)>,
    pub(super) pending_integration_installs: usize,
    pub(super) pending_notifications: Vec<ClientPendingNotification>,
    pub(super) visible_notification: Option<ClientVisibleNotification>,
    pub(super) queued_notifications: VecDeque<ClientVisibleNotification>,
    pub(super) endpoint_notice_seen: HashSet<ClientEndpointNoticeKey>,
    pub(super) visible_endpoint_notice: Option<ClientVisibleEndpointNotice>,
    pub(super) upload_progress: Option<super::super::upload::transfer::UploadProgressView>,
    pub(super) upload_decisions: Vec<ClientUploadDecision>,
    pub(super) download_requests: Vec<ClientDownloadRequest>,
    /// The download dialog's starting folder; empty when it is unknown.
    pub(super) download_dir: String,
    /// The job whose confirm dialog was opened and not yet answered.
    pub(super) confirming_upload: Option<super::super::upload::transfer::JobId>,
    pub(super) outer_focused: Option<bool>,
    pub(super) ascii_input_source_active: bool,
    pub(super) pending_input_source_changes: Vec<bool>,
    pub(super) host_appearance: Option<crate::terminal_theme::HostAppearance>,
    pub(super) host_appearance_explicit: bool,
    pub(super) host_theme: crate::terminal_theme::TerminalTheme,
    pub(super) local_config_diagnostic: Option<String>,
    pub(super) config_diagnostic: Option<String>,
    pub(super) endpoint_error: Option<String>,
    pub(super) endpoint_error_deadline: Option<std::time::Instant>,
    pub(super) dismissed_product_announcement: Option<(String, String)>,
}

pub(super) fn product_announcement_state(
    announcement: &crate::protocol::ClientShellProductAnnouncement,
) -> crate::app::state::ProductAnnouncementState {
    crate::app::state::ProductAnnouncementState {
        version: announcement.version.clone(),
        id: announcement.id.clone(),
        title: announcement.title.clone(),
        body: announcement.body.clone(),
        scroll: 0,
        preview: announcement.preview,
    }
}

pub(super) fn release_notes_state(
    notes: &crate::protocol::ClientShellReleaseNotes,
) -> crate::app::state::ReleaseNotesState {
    crate::app::state::ReleaseNotesState {
        version: notes.version.clone(),
        body: notes.body.clone(),
        scroll: 0,
        preview: notes.preview,
    }
}

#[derive(Clone, Copy)]
pub(super) struct WorkspaceEntry {
    pub(super) index: usize,
    pub(super) indented: bool,
    pub(super) last_child: bool,
}

impl ClientShellState {
    pub(crate) fn new(mut config: ClientShellConfig) -> Self {
        let tab_bar_position = config.tab_bar_position;
        let preferences = config.preferences.clone();
        let saved_investigations = preferences.investigations.clone();
        let layout_override = preferences
            .layout
            .as_ref()
            .map(|choice| choice.name.clone());
        let local_config_diagnostic = config.startup_config_diagnostic.take();
        let overlay = config
            .startup_onboarding
            .then_some(ClientShellOverlay::Onboarding);
        let sidebar_collapsed = preferences
            .sidebar_collapsed
            .unwrap_or(config.sidebar_start_collapsed);
        let (min_width, max_width) = crate::config::validated_sidebar_bounds(
            config.sidebar_min_width,
            config.sidebar_max_width,
        )
        .unwrap_or((18, 36));
        let sidebar_width = preferences
            .sidebar_width
            .unwrap_or(config.sidebar_width)
            .clamp(min_width, max_width);
        let sidebar_section_split = preferences
            .sidebar_section_split
            .filter(|split| split.is_finite())
            .map(|split| split.clamp(0.1, 0.9))
            .unwrap_or(0.5);
        if let Some(sort) = preferences.agent_panel_sort {
            config.agent_panel_sort = sort;
        }
        if let Some(style) = preferences.agent_usage_style {
            config.agent_usage_style = style;
        }
        let mut remote_collapsed_groups = HashMap::<ClientEndpointId, HashSet<String>>::new();
        for saved in preferences.remote_collapsed_groups {
            let Ok(profile_id) = crate::client::endpoint::ProfileId::parse(saved.profile_id) else {
                continue;
            };
            remote_collapsed_groups
                .entry(ClientEndpointId::Ssh(profile_id))
                .or_default()
                .extend(saved.collapsed_groups);
        }
        let recording_choices = super::recording::load_choices(preferences.recording);
        let mut state = Self {
            machine_diagnostics: Default::default(),
            config,
            snapshot: None,
            active_snapshot_generation: None,
            pane_surface_generation: None,
            pane_surface: None,
            pending_pane_surface: None,
            stale_pane_frame: None,
            graphics: crate::kitty_graphics::surface::ClientState::new(),
            graphics_cell_size: crate::kitty_graphics::HostCellSize {
                width_px: 1,
                height_px: 1,
            },
            popup_terminal_id: None,
            sidebar_collapsed,
            sidebar_collapsed_manual: preferences.sidebar_collapsed.is_some(),
            sidebar_width,
            sidebar_width_manual: preferences.sidebar_width.is_some(),
            files_sidebar_width: preferences
                .files_sidebar_width
                .map(|width| width.max(min_width)),
            screen_layout: None,
            // Why by the tab bar's side: the built-in text is where a copy
            // starts, and it should match the screen it copies.
            layout_store: crate::screen_layout::store::LayoutStore::new(
                match tab_bar_position {
                    TabBarPositionConfig::Top => super::shell_layout::DEFAULT_TOP,
                    TabBarPositionConfig::Bottom => super::shell_layout::DEFAULT_BOTTOM,
                },
                crate::screen_layout::model::Client::Terminal,
                &[],
            )
            .with_presets(super::shell_layout::PRESETS),
            layout_plugins: Default::default(),
            layouts_scanned_at: None,
            layout_override,
            layout_sizes: preferences.layout_sizes.clone(),
            layout_overlay: None,
            layout_overlay_hits: None,
            layout_base_palette: None,
            layout_view_uis: Default::default(),
            layout_view_hits: Vec::new(),
            layout_menu: None,
            layout_clock: std::time::Instant::now(),
            layout_frame_clock: 0,
            sidebar_section_split,
            sidebar_section_split_manual: preferences.sidebar_section_split.is_some(),
            agent_panel_sort_manual: preferences.agent_panel_sort.is_some(),
            agent_usage_style_manual: preferences.agent_usage_style.is_some(),
            last_sidebar_divider_click: None,
            hovered_divider: None,
            divider_pointer: None,
            chrome_drag: None,
            workspace_press: None,
            tab_press: None,
            collapsed_groups: preferences.collapsed_groups.into_iter().collect(),
            remote_collapsed_groups,
            open_picker_memory: preferences.open_picker.unwrap_or_default(),
            search_memory: preferences.search_memory.clone(),
            workspace_scroll: 0,
            agent_scroll: 0,
            pending_agent_reveal: None,
            tab_scroll: 0,
            mobile_switcher_scroll: 0,
            reveal_focused_workspace: true,
            reveal_mobile_workspace: false,
            mobile_switcher_suspended: false,
            reveal_focused_tab: true,
            last_tab_bar_width: None,
            last_composed_size: None,
            last_composed_at: None,
            selection_repaint_deadline: None,
            usage_resets_drawn_until: 0,
            hits: ShellHitMap::default(),
            layout_hits: None,
            layout_edit: None,
            endpoints: vec![local_endpoint()],
            active_endpoint_id: ClientEndpointId::Local,
            collapsed_endpoints: HashSet::new(),
            mode: ClientShellMode::Terminal,
            navigate_workspace_id: None,
            pending_workspace_highlight: None,
            reveal_navigation_workspace: false,
            reveal_agent_space: None,
            overlay,
            previous_pane_id: None,
            pane_mouse_gesture: None,
            link_hover: None,
            url_click_consumes_until_up: false,
            host_reports_key_releases: false,
            host_erase_is_ctrl_h: false,
            host_reports_all_keys: false,
            replaying_url_click: false,
            selection: None,
            last_pane_click: None,
            selection_autoscroll: None,
            selection_autoscroll_deadline: None,
            selection_highlight_clear_deadline: None,
            word_selection_gesture: None,
            word_selection_generation: 0,
            copy_mode: None,
            copy_session_generation: 0,
            copy_operation_in_flight: false,
            copy_operation_queue: VecDeque::new(),
            copy_input_queue: VecDeque::new(),
            next_scroll_serial: 0,
            pane_scroll_in_flight: HashMap::new(),
            pane_scroll_queued: HashMap::new(),
            pane_scroll_targets: HashMap::new(),
            memo: super::memo_editor::MemoEditor::default(),
            recording_choices,
            copy_feedback: None,
            copy_feedback_deadline: None,
            host_mouse_pixels: None,
            input_leases: ClientInputLeases::default(),
            popup_pending: false,
            popup_pending_deadline: None,
            next_request_id: 1,
            file_viewer_generation: 0,
            workbench: investigation::Workbench {
                saved: saved_investigations,
                placement: preferences
                    .files_placement
                    .map(investigation::FilesPlacement::restore)
                    .unwrap_or_default(),
                hide_details: preferences.hide_files_details.unwrap_or(false),
                ..Default::default()
            },
            investigation_hits: investigation::Hits::default(),
            pending_requests: HashMap::new(),
            endpoint_queries: HashMap::new(),
            deferred_query_activation: None,
            assist_links: Vec::new(),
            assist_pending: false,
            assumptions: Default::default(),
            check_marks: Default::default(),
            query_activation_deadline: None,
            pending_integration_installs: 0,
            pending_notifications: Vec::new(),
            visible_notification: None,
            queued_notifications: VecDeque::new(),
            endpoint_notice_seen: HashSet::new(),
            visible_endpoint_notice: None,
            upload_progress: None,
            upload_decisions: Vec::new(),
            download_requests: Vec::new(),
            download_dir: String::new(),
            confirming_upload: None,
            outer_focused: None,
            ascii_input_source_active: false,
            pending_input_source_changes: Vec::new(),
            host_appearance: None,
            host_appearance_explicit: false,
            host_theme: crate::terminal_theme::TerminalTheme::default(),
            config_diagnostic: local_config_diagnostic.clone(),
            local_config_diagnostic,
            endpoint_error: None,
            endpoint_error_deadline: None,
            dismissed_product_announcement: None,
        };
        // Why now: a built-in layout is no file, so no scan of the folder
        // reports it, and the first frame must already draw it.
        if crate::screen_layout::store::is_builtin_name(state.chosen_layout_name()) {
            state.apply_layout(&mut ClientShellInput::default());
        }
        state
    }

    pub(super) fn resume_mobile_switcher_if_ready(&mut self) -> bool {
        if !self.mobile_switcher_suspended || self.overlay.is_some() {
            return false;
        }
        self.mobile_switcher_suspended = false;
        if self
            .snapshot
            .as_deref()
            .and_then(|snapshot| snapshot.focused_workspace_id.as_ref())
            .is_some()
        {
            self.mode = self.copy_or_terminal_mode();
            self.navigate_workspace_id = None;
        } else {
            self.mode = ClientShellMode::Navigate;
        }
        true
    }

    pub(super) fn mobile_layout_active(&self) -> bool {
        self.last_composed_size
            .is_some_and(|(cols, rows)| !self.layout(cols, rows).mobile_header.is_empty())
    }

    pub(super) fn collapsed_groups_for_endpoint(
        &self,
        endpoint_id: &ClientEndpointId,
    ) -> Option<&HashSet<String>> {
        if endpoint_id.is_local() {
            Some(&self.collapsed_groups)
        } else {
            self.remote_collapsed_groups.get(endpoint_id)
        }
    }

    pub(super) fn group_is_collapsed(&self, endpoint_id: &ClientEndpointId, key: &str) -> bool {
        self.collapsed_groups_for_endpoint(endpoint_id)
            .is_some_and(|groups| groups.contains(key))
    }

    pub(super) fn toggle_collapsed_group(&mut self, endpoint_id: &ClientEndpointId, key: String) {
        let groups = if endpoint_id.is_local() {
            &mut self.collapsed_groups
        } else {
            self.remote_collapsed_groups
                .entry(endpoint_id.clone())
                .or_default()
        };
        if !groups.remove(&key) {
            groups.insert(key);
        }
    }

    pub(super) fn navigation_workspace_entries(
        &self,
        snapshot: &ClientShellSnapshot,
    ) -> Vec<WorkspaceEntry> {
        let empty_collapsed_groups = HashSet::new();
        if self.mobile_layout_active() {
            render::workspace_entries(snapshot, &empty_collapsed_groups)
        } else {
            render::workspace_entries(
                snapshot,
                self.collapsed_groups_for_endpoint(&self.active_endpoint_id)
                    .unwrap_or(&empty_collapsed_groups),
            )
        }
    }

    pub(super) fn reveal_workspace(&mut self, workspace_id: &str) {
        if self
            .hits
            .workspaces
            .iter()
            .any(|hit| hit.workspace_id == workspace_id)
        {
            return;
        }
        // Why left to the next render: the scroll counts rows a tall space
        // splits into, which only the render lays out.
        self.reveal_agent_space = Some((
            self.active_endpoint_id.clone(),
            workspace_id.to_owned(),
            None,
        ));
    }

    /// The sidebar shows, or is about to show, the files layer: the split
    /// workbench docked in the expanded sidebar. Why content search counts:
    /// it covers the terminals for a short time, and they keep their size.
    /// Why from state rather than a layout: the sidebar's width depends on it.
    pub(super) fn files_layer_wanted(&self) -> bool {
        self.workbench.placement.presentation == investigation::FilesPresentation::Split
            && self.workbench.placement.dock == investigation::FilesDock::Sidebar
            && !self.sidebar_collapsed
            && self.investigation_active()
    }

    /// The sidebar width the next frame uses, and its upper bound when it is
    /// not the configured one.
    fn sidebar_width_for_frame(&self, cols: u16, files_layer: bool) -> (u16, Option<u16>) {
        if files_layer {
            (
                self.files_sidebar_width.unwrap_or(self.sidebar_width),
                Some(self.config.files_sidebar_max(cols, self.sidebar_width)),
            )
        } else {
            (self.sidebar_width, None)
        }
    }

    /// The sidebar takes the files layer's width: the files are wanted
    /// there and fit at that width. Why both: in a short window the files
    /// fall back beside the panes, and the visible space list keeps its own.
    pub(super) fn files_width_drives_sidebar(&self, cols: u16, rows: u16) -> bool {
        self.files_layer_wanted()
            && self
                .sidebar_files_region(&self.undocked_layout_for(cols, rows, true))
                .is_some()
    }

    /// The layout with the pane surface whole, before any files region.
    fn undocked_layout(&self, cols: u16, rows: u16) -> ClientShellLayout {
        self.undocked_layout_for(cols, rows, self.files_width_drives_sidebar(cols, rows))
    }

    fn undocked_layout_for(&self, cols: u16, rows: u16, files_layer: bool) -> ClientShellLayout {
        if let Some(resolved) = self.layout_cut(cols, rows) {
            return super::shell_layout::shell_regions(&resolved);
        }
        let (sidebar_width, sidebar_max) = self.sidebar_width_for_frame(cols, files_layer);
        self.config.layout(
            cols,
            rows,
            self.sidebar_collapsed,
            self.shown_tab_count(),
            sidebar_width,
            sidebar_max,
        )
    }

    /// The tabs the tab bar lists: the focused space's and its files tabs.
    fn shown_tab_count(&self) -> usize {
        // Why `as_deref` rather than cloning the id: this runs for every
        // surface-size query and frame, and must not allocate.
        let focused_workspace = self
            .snapshot
            .as_deref()
            .and_then(|s| s.focused_workspace_id.as_deref());
        self.focused_tab_count()
            + self
                .workbench
                .tabs
                .iter()
                .filter(|t| {
                    t.endpoint == self.active_endpoint_id
                        && t.browser.workspace_id.as_deref() == focused_workspace
                })
                .count()
    }

    /// Whether the files take the place of the spaces in a chosen layout.
    /// Why not `files_layer_wanted`: a folded sidebar does not hide a
    /// layout's own files part.
    pub(super) fn layout_files_layer(&self) -> bool {
        self.workbench.placement.presentation == investigation::FilesPresentation::Split
            && self.workbench.placement.dock == investigation::FilesDock::Sidebar
            && self.investigation_active()
    }

    /// The chosen layout cut for a `cols` × `rows` window, or `None` for the
    /// shell's own arrangement and for the phone layout.
    pub(super) fn layout_cut(
        &self,
        cols: u16,
        rows: u16,
    ) -> Option<std::sync::Arc<crate::screen_layout::resolve::Resolved>> {
        let chosen = self.screen_layout.as_ref()?;
        if cols <= self.config.mobile_width_threshold {
            return None;
        }
        let (sidebar_width, sidebar_max) =
            self.sidebar_width_for_frame(cols, self.files_layer_wanted());
        let usage = self.snapshot.as_deref().map_or(0, |snapshot| {
            super::agent_usage_rows::line_count(&snapshot.agent_usage)
        });
        // Why a row less while editing: the edit's bar takes the last row,
        // and would cover a part placed there.
        let rows = rows.saturating_sub(u16::from(self.layout_edit.is_some()));
        Some(chosen.cut(
            Rect::new(0, 0, cols, rows),
            super::shell_layout::Parts {
                sidebar: self.config.sidebar_cells(
                    cols,
                    self.sidebar_collapsed,
                    sidebar_width,
                    sidebar_max,
                ),
                tab_bar: self.config.tab_bar_height(rows, self.shown_tab_count()),
                usage,
                files_layer: self.layout_files_layer(),
            },
        ))
    }

    /// Records, for the frame about to be composed, whether its pane surface
    /// has room for the docked files region. Why per frame and visible or
    /// not: `layout()` only reads the decision, so surface-size queries for
    /// other sizes cannot flip it, and a window widened while the workbench
    /// was hidden is judged afresh.
    pub(super) fn refresh_files_fallback(&mut self, cols: u16, rows: u16) {
        let surface = self.undocked_layout(cols, rows).pane_surface;
        self.workbench.placement.refresh_narrow(surface);
    }

    pub(super) fn layout(&self, cols: u16, rows: u16) -> ClientShellLayout {
        let mut layout = self.undocked_layout(cols, rows);
        // Why not on the phone layout: it has no tab strip to switch back to
        // the files tab, so the workbench keeps the whole surface there.
        if self.workbench.placement.presentation == investigation::FilesPresentation::Split
            && layout.mobile_header.is_empty()
            && self.investigation_active()
        {
            // Why the whole surface for content search from the sidebar: the
            // query, filters and match lines do not fit the sidebar's width.
            // Why not the split instead: it would resize the panes the
            // sidebar dock exists to leave alone, for a short-lived view.
            // Why the layout's own files part first: it is where the
            // layout asked for the files.
            let own_files = self
                .layout_cut(cols, rows)
                .and_then(|resolved| {
                    resolved.builtin(crate::screen_layout::model::BuiltinView::Files)
                })
                .filter(|region| {
                    self.workbench.placement.dock == investigation::FilesDock::Sidebar
                        && !region.is_empty()
                });
            if let Some(region) = own_files.or_else(|| self.sidebar_files_region(&layout)) {
                if self.investigation().is_some_and(|tab| tab.content_search) {
                    return layout;
                }
                layout.files_region = Some(region);
                return layout;
            }
            if let Some(carve) = self.workbench.placement.carve(layout.pane_surface) {
                layout.pane_surface = carve.terminal;
                layout.files_region = Some(carve.files);
                layout.files_divider = carve.divider;
            }
        }
        layout
    }

    /// The files region inside the expanded sidebar for the sidebar dock:
    /// below the layer switch and the current space row, above the collapse
    /// toggle, short of the sidebar's divider column. `None` while the
    /// sidebar is collapsed or too small, where the dock falls back to the
    /// left of the panes.
    fn sidebar_files_region(&self, layout: &ClientShellLayout) -> Option<Rect> {
        if self.workbench.placement.dock != investigation::FilesDock::Sidebar
            || self.sidebar_collapsed
        {
            return None;
        }
        let sidebar = layout.sidebar;
        let width = sidebar.width.saturating_sub(1);
        let height = sidebar.height.saturating_sub(SIDEBAR_FILES_TOP + 1);
        // Why one column in when the terminals are on the left: the
        // sidebar's divider is its left edge then.
        let x = if layout.sidebar_divider_on_left() {
            sidebar.x.saturating_add(1)
        } else {
            sidebar.x
        };
        (width >= SIDEBAR_FILES_MIN_COLS && height >= SIDEBAR_FILES_MIN_ROWS)
            .then(|| Rect::new(x, sidebar.y + SIDEBAR_FILES_TOP, width, height))
    }

    /// Whether `layout` draws the files in the sidebar, in place of the
    /// space list.
    pub(super) fn files_in_sidebar(&self, layout: &ClientShellLayout) -> bool {
        // Why both axes: a layout can put its files part below the space
        // list in the same column, beside it rather than over it.
        layout.files_region.is_some_and(|region| {
            region.x >= layout.sidebar.x
                && region.right() <= layout.sidebar.right()
                && region.y >= layout.sidebar.y
                && region.bottom() <= layout.sidebar.bottom()
        }) && layout.sidebar.width > 0
    }

    /// The workbench covers the whole pane surface: chosen, or fallen back to
    /// because the surface is too small for both sides.
    pub(crate) fn investigation_full_screen(&self) -> bool {
        if !self.investigation_active() {
            return false;
        }
        match self.last_composed_size {
            Some((cols, rows)) => self.layout(cols, rows).files_region.is_none(),
            None => self.workbench.placement.presentation == investigation::FilesPresentation::Full,
        }
    }

    /// The surface size of the last composed frame. Input that shows, hides or
    /// moves the files region compares it before and after to resize PTYs.
    pub(crate) fn composed_surface_size(&self) -> Option<ClientSurfaceSize> {
        self.last_composed_size
            .map(|(cols, rows)| self.surface_size(cols, rows))
    }

    /// Asks for a resize when the terminals' share of the surface changed
    /// since `before`, as showing or docking the files region does.
    pub(crate) fn request_resize_if_surface_changed(
        &self,
        before: Option<ClientSurfaceSize>,
        outcome: &mut ClientShellInput,
    ) {
        if before.is_some() && self.composed_surface_size() != before {
            outcome.resize = true;
            outcome.repaint = true;
        }
    }

    pub(crate) fn surface_size(&self, cols: u16, rows: u16) -> ClientSurfaceSize {
        let surface = self.layout(cols, rows).pane_surface;
        ClientSurfaceSize {
            cols: surface.width.max(1),
            rows: surface.height.max(1),
        }
    }

    pub(super) fn reset_endpoint_projection(&mut self) {
        self.hits = ShellHitMap::default();
        // Why: pane ids repeat across servers and boots.
        self.assist_links.clear();
        self.assist_pending = false;
        self.reset_assumptions();
        self.reset_check_marks();
        self.pane_surface = None;
        self.pending_pane_surface = None;
        self.stale_pane_frame = None;
        self.input_leases = ClientInputLeases::default();
        self.popup_terminal_id = None;
        self.chrome_drag = None;
        self.workspace_press = None;
        self.tab_press = None;
        self.workspace_scroll = 0;
        self.agent_scroll = 0;
        self.tab_scroll = 0;
        self.mobile_switcher_scroll = 0;
        self.reveal_focused_workspace = true;
        self.reveal_mobile_workspace = false;
        self.mobile_switcher_suspended = false;
        self.reveal_focused_tab = true;
        self.last_tab_bar_width = None;
        self.last_composed_size = None;
        self.last_composed_at = None;
        self.selection_repaint_deadline = None;
        self.pending_requests.clear();
        self.pane_scroll_in_flight.clear();
        self.pane_scroll_queued.clear();
        self.pane_scroll_targets.clear();
        self.popup_pending = false;
        self.popup_pending_deadline = None;
        self.pending_integration_installs = 0;
        self.endpoint_notice_seen.clear();
        self.visible_endpoint_notice = None;
        self.endpoint_error = None;
        self.endpoint_error_deadline = None;
        self.navigate_workspace_id = None;
        self.pending_workspace_highlight = None;
        self.overlay = self
            .config
            .startup_onboarding
            .then_some(ClientShellOverlay::Onboarding);
        self.previous_pane_id = None;
        self.pane_mouse_gesture = None;
        self.link_hover = None;
        self.url_click_consumes_until_up = false;
        self.replaying_url_click = false;
        self.selection = None;
        self.last_pane_click = None;
        self.selection_autoscroll = None;
        self.selection_autoscroll_deadline = None;
        self.selection_highlight_clear_deadline = None;
        self.word_selection_gesture = None;
        self.copy_mode = None;
        if self.mode == ClientShellMode::Copy {
            self.mode = ClientShellMode::Terminal;
        }
        self.reset_copy_pipeline();
        self.copy_feedback = None;
        self.copy_feedback_deadline = None;
        self.host_mouse_pixels = None;
        self.dismissed_product_announcement = None;
    }

    pub(super) fn apply_active_snapshot(
        &mut self,
        mut snapshot: Box<ClientShellSnapshot>,
        generation: Option<u64>,
    ) {
        snapshot
            .commands
            .retain(|command| command.action != crate::protocol::ClientShellCommandAction::Unknown);
        let graphics_scope = match &self.active_endpoint_id {
            // Local direct uploads use image IDs authored by the server from its boot ID.
            ClientEndpointId::Local => snapshot.boot_id.clone(),
            endpoint_id => format!("{}:{}", endpoint_id.storage_key(), snapshot.boot_id),
        };
        let endpoint_boot_changed =
            self.snapshot.is_some() && self.graphics.scope() != graphics_scope;
        let generation_changed = self.active_snapshot_generation != generation;
        if !endpoint_boot_changed
            && !generation_changed
            && self.snapshot.as_ref().is_some_and(|current| {
                current.boot_id == snapshot.boot_id && snapshot.revision < current.revision
            })
        {
            return;
        }
        // Why here: every move to another server or boot comes through,
        // and a frame of it can be drawn and pressed before the next poll.
        if self
            .layout_plugins
            .owner
            .as_ref()
            .is_some_and(|(endpoint, boot)| {
                *endpoint != self.active_endpoint_id || *boot != snapshot.boot_id
            })
        {
            self.forget_layout_plugins();
        }
        // Screen revisions restart per connection. Keep the displayed surface for selection
        // content comparisons, but retire speculative frames from the old connection.
        if generation_changed {
            self.pending_pane_surface = None;
        }
        self.active_snapshot_generation = generation;
        self.graphics.set_scope(&graphics_scope);
        let command_bindings_changed = self.snapshot.as_ref().is_none_or(|current| {
            current.commands.len() != snapshot.commands.len()
                || current
                    .commands
                    .iter()
                    .zip(&snapshot.commands)
                    .any(|(left, right)| {
                        left.binding_labels != right.binding_labels || left.action != right.action
                    })
        });
        let endpoint_profile_changed = self.snapshot.as_ref().is_none_or(|current| {
            current.server_keybindings_toml != snapshot.server_keybindings_toml
        });
        let snapshot_keybindings_changed = match self.config.keybinding_source {
            ClientShellKeybindingSource::Local => self
                .snapshot
                .as_ref()
                .is_none_or(|current| current.commands != snapshot.commands),
            ClientShellKeybindingSource::Endpoint => {
                endpoint_profile_changed
                    || self
                        .snapshot
                        .as_ref()
                        .is_none_or(|current| current.commands != snapshot.commands)
            }
            ClientShellKeybindingSource::RemoteLocal => false,
        };
        let active_keymap_changed = match self.config.keybinding_source {
            ClientShellKeybindingSource::Local => command_bindings_changed,
            ClientShellKeybindingSource::Endpoint => {
                endpoint_profile_changed || command_bindings_changed
            }
            ClientShellKeybindingSource::RemoteLocal => false,
        };
        self.config_diagnostic = super::config::merged_config_diagnostic(
            self.local_config_diagnostic.as_deref(),
            snapshot.config_diagnostic.as_deref(),
        );
        let boot_changed = endpoint_boot_changed
            || self
                .snapshot
                .as_ref()
                .is_some_and(|current| current.boot_id != snapshot.boot_id);
        if boot_changed
            || self
                .pane_surface
                .as_ref()
                .is_none_or(|surface| surface.projection_revision != snapshot.revision)
        {
            self.hits = ShellHitMap::default();
        }
        if boot_changed {
            // A reboot must not turn Enter on a stale preview into focus on a reused ID.
            let preview = (self.mode == ClientShellMode::Navigate)
                .then(|| self.navigate_workspace_id.take())
                .flatten();
            self.reset_endpoint_projection();
            self.navigate_workspace_id = preview;
        } else if let Some(previous) = self
            .snapshot
            .as_deref()
            .and_then(|current| current.focused_pane_id.as_ref())
            .filter(|previous| Some(previous.as_str()) != snapshot.focused_pane_id.as_deref())
        {
            self.previous_pane_id = Some(previous.clone());
        }
        if snapshot_keybindings_changed {
            if let Err(err) = self.config.apply_snapshot_keybindings(
                snapshot.server_keybindings_toml.as_deref(),
                &snapshot.commands,
            ) {
                self.set_endpoint_error(err);
            } else if active_keymap_changed
                && matches!(
                    self.mode,
                    ClientShellMode::Prefix | ClientShellMode::Navigate | ClientShellMode::Resize
                )
            {
                self.mode = ClientShellMode::Terminal;
            }
        }
        let tab_layout_changed = self.snapshot.as_deref().is_none_or(|current| {
            current.tabs.len() != snapshot.tabs.len()
                || current
                    .tabs
                    .iter()
                    .zip(&snapshot.tabs)
                    .any(|(left, right)| {
                        left.tab_id != right.tab_id
                            || left.workspace_id != right.workspace_id
                            || left.label != right.label
                            || left.zoomed != right.zoomed
                    })
                || render::tab_bar_status_width(current) != render::tab_bar_status_width(&snapshot)
        });
        if self
            .snapshot
            .as_deref()
            .and_then(|current| current.focused_workspace_id.as_deref())
            != snapshot.focused_workspace_id.as_deref()
        {
            self.reveal_focused_workspace = true;
        }
        if tab_layout_changed
            || self
                .snapshot
                .as_deref()
                .and_then(|current| current.focused_tab_id.as_deref())
                != snapshot.focused_tab_id.as_deref()
        {
            self.reveal_focused_tab = true;
        }
        let selection_focus_lost = if let Some(gesture) = self.word_selection_gesture.as_mut() {
            let focused_pane = snapshot.focused_pane_id.as_deref();
            // Remember confirmed focus across intermediate snapshots with no
            // focused pane, without rejecting the gesture's in-flight focus request.
            gesture.focus_confirmed |= focused_pane == Some(gesture.pane_id.as_str());
            !snapshot
                .panes
                .iter()
                .any(|pane| pane.pane_id == gesture.pane_id)
                || (gesture.focus_confirmed
                    && focused_pane.is_some_and(|pane_id| pane_id != gesture.pane_id))
        } else {
            self.selection.as_ref().is_some_and(|selection| {
                snapshot.focused_pane_id.as_deref() != Some(selection.pane_id.as_str())
                    || !snapshot
                        .panes
                        .iter()
                        .any(|pane| pane.pane_id == selection.pane_id)
            })
        };
        if selection_focus_lost {
            self.selection = None;
            self.selection_autoscroll = None;
            self.selection_autoscroll_deadline = None;
            self.selection_highlight_clear_deadline = None;
            self.word_selection_gesture = None;
            self.last_pane_click = None;
        }
        if let Some(copy_pane_id) = self
            .copy_mode
            .as_ref()
            .map(|copy_mode| copy_mode.pane_id.clone())
        {
            let pane_exists = snapshot
                .panes
                .iter()
                .any(|pane| pane.pane_id == copy_pane_id);
            let pane_focused = snapshot.focused_pane_id.as_deref() == Some(copy_pane_id.as_str());
            if !pane_exists {
                self.copy_mode = None;
                self.reset_copy_pipeline();
                if self
                    .selection
                    .as_ref()
                    .is_some_and(|selection| selection.pane_id == copy_pane_id)
                {
                    self.selection = None;
                    self.stop_selection_autoscroll();
                    self.selection_highlight_clear_deadline = None;
                }
                if self.mode == ClientShellMode::Copy {
                    self.mode = ClientShellMode::Terminal;
                }
            } else if pane_focused {
                if self.mode == ClientShellMode::Terminal {
                    self.mode = ClientShellMode::Copy;
                }
                if self.selection.is_none() {
                    self.sync_copy_selection();
                }
            } else {
                if self
                    .selection
                    .as_ref()
                    .is_some_and(|selection| selection.pane_id == copy_pane_id)
                {
                    self.selection = None;
                    self.stop_selection_autoscroll();
                    self.selection_highlight_clear_deadline = None;
                }
                if self.mode == ClientShellMode::Copy {
                    self.mode = ClientShellMode::Terminal;
                }
            }
        }
        if self.mode == ClientShellMode::Navigate && self.navigate_workspace_id.is_none() {
            self.navigate_workspace_id = snapshot
                .focused_workspace_id
                .as_deref()
                .and_then(|id| self.navigation_target(&self.active_endpoint_id, id));
            self.reveal_mobile_workspace = self.mobile_layout_active();
        }
        let pane_exists =
            |pane_id: &String| snapshot.panes.iter().any(|pane| &pane.pane_id == pane_id);
        self.pane_scroll_in_flight
            .retain(|pane_id, _| pane_exists(pane_id));
        self.pane_scroll_queued
            .retain(|pane_id, _| pane_exists(pane_id));
        self.pane_scroll_targets
            .retain(|pane_id, _| pane_exists(pane_id));

        if !self.config.startup_onboarding {
            match snapshot.product_announcement.as_ref() {
                Some(announcement) => {
                    let key = (announcement.version.clone(), announcement.id.clone());
                    let already_open = matches!(
                        self.overlay.as_ref(),
                        Some(ClientShellOverlay::ProductAnnouncement(current))
                            if current.version == announcement.version && current.id == announcement.id
                    );
                    let may_open = self.overlay.is_none()
                        || matches!(
                            self.overlay.as_ref(),
                            Some(ClientShellOverlay::ProductAnnouncement(_))
                        );
                    if self.dismissed_product_announcement.as_ref() != Some(&key)
                        && may_open
                        && !already_open
                    {
                        self.overlay = Some(ClientShellOverlay::ProductAnnouncement(
                            product_announcement_state(announcement),
                        ));
                    }
                }
                None if matches!(
                    self.overlay.as_ref(),
                    Some(ClientShellOverlay::ProductAnnouncement(_))
                ) =>
                {
                    self.overlay = None;
                    self.chrome_drag = None;
                    self.dismissed_product_announcement = None;
                }
                None => {
                    self.dismissed_product_announcement = None;
                }
            }
        }
        if let Some(ClientShellOverlay::ReleaseNotes(current)) = self.overlay.as_ref() {
            match snapshot.release_notes.as_ref() {
                Some(notes)
                    if current.version != notes.version
                        || current.body != notes.body
                        || current.preview != notes.preview =>
                {
                    self.overlay =
                        Some(ClientShellOverlay::ReleaseNotes(release_notes_state(notes)));
                    self.chrome_drag = None;
                }
                None => {
                    self.overlay = None;
                    self.chrome_drag = None;
                }
                Some(_) => {}
            }
        }
        self.snapshot = Some(snapshot);
        self.reconcile_pending_workspace_highlight();
        let pending_surface = self.pending_pane_surface.take();
        if let Some(surface) = pending_surface {
            let matching = self.snapshot.as_ref().is_some_and(|snapshot| {
                surface.boot_id == snapshot.boot_id
                    && surface.projection_revision == snapshot.revision
            });
            if matching {
                self.install_pane_surface(surface, false);
            } else if self.snapshot.as_ref().is_some_and(|snapshot| {
                surface.boot_id == snapshot.boot_id
                    && surface.projection_revision > snapshot.revision
            }) {
                self.pending_pane_surface = Some(surface);
            }
        }
        self.resume_mobile_switcher_if_ready();
        self.reconcile_input_source();
    }

    pub(crate) fn has_presented_surface(&self) -> bool {
        self.pane_surface.is_some()
    }

    pub(crate) fn set_pane_surface(&mut self, surface: PaneSurfaceFrame) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if surface.boot_id != snapshot.boot_id || surface.projection_revision < snapshot.revision {
            return;
        }
        if self.pane_surface.as_ref().is_some_and(|current| {
            self.pane_surface_generation == self.active_snapshot_generation
                && current.boot_id == surface.boot_id
                && (surface.projection_revision < current.projection_revision
                    || (surface.projection_revision == current.projection_revision
                        && surface.surface_revision < current.surface_revision))
        }) {
            return;
        }
        if surface.projection_revision == snapshot.revision.saturating_add(1) {
            // The next expected surface waits separately for its exact snapshot. Keeping the
            // current pair avoids treating this speculative successor as presentation evidence.
            self.pending_pane_surface = Some(surface);
            self.hits = ShellHitMap::default();
            return;
        }
        // A surface that skips one or more revisions supersedes any retained pair, but is still
        // not rendered until its matching snapshot arrives. Retain it monotonically so delayed
        // intermediate surfaces cannot replace it.
        self.install_pane_surface(surface, true);
    }

    fn install_pane_surface(&mut self, mut surface: PaneSurfaceFrame, retain_future: bool) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return;
        };
        if surface.boot_id != snapshot.boot_id
            || surface.projection_revision < snapshot.revision
            || (!retain_future && surface.projection_revision != snapshot.revision)
            || self.pane_surface.as_ref().is_some_and(|current| {
                self.pane_surface_generation == self.active_snapshot_generation
                    && current.boot_id == surface.boot_id
                    && (surface.projection_revision < current.projection_revision
                        || (surface.projection_revision == current.projection_revision
                            && surface.surface_revision < current.surface_revision))
            })
        {
            return;
        }
        // A retained future surface is not presentable yet. Clear hit targets immediately; the
        // exact-pair compose guard prevents it from replacing the visible frame.
        if surface.projection_revision != snapshot.revision {
            self.hits = ShellHitMap::default();
        }
        self.acknowledge_active_surface_agents(&surface);
        let previous_popup = self.popup_terminal_id.clone();
        let next_popup = surface
            .popup
            .as_deref()
            .map(|popup| popup.terminal_id.clone());
        if previous_popup != next_popup {
            if next_popup.is_some() && matches!(self.overlay, Some(ClientShellOverlay::Settings(_)))
            {
                self.cancel_settings_overlay();
            }
            if let Some(terminal_id) = previous_popup.as_ref() {
                self.input_leases
                    .remove_target(&ClientInputTarget::Popup(terminal_id.clone()));
            }
            self.mode = ClientShellMode::Terminal;
            self.navigate_workspace_id = None;
            if !matches!(
                self.overlay.as_ref(),
                Some(ClientShellOverlay::Onboarding | ClientShellOverlay::ProductAnnouncement(_))
            ) {
                self.overlay = self
                    .config
                    .startup_onboarding
                    .then_some(ClientShellOverlay::Onboarding);
            }
            self.selection = None;
            self.last_pane_click = None;
            self.selection_autoscroll = None;
            self.selection_autoscroll_deadline = None;
            self.selection_highlight_clear_deadline = None;
            self.word_selection_gesture = None;
            self.copy_mode = None;
            self.reset_copy_pipeline();
            self.chrome_drag = None;
            self.workspace_press = None;
            self.tab_press = None;
            if self.pane_mouse_gesture.as_ref().is_some_and(|gesture| {
                gesture.hit.popup && previous_popup.as_deref() == Some(gesture.hit.pane_id.as_str())
            }) {
                self.pane_mouse_gesture = None;
            }
            self.hits.popup = None;
            self.endpoint_error = None;
            self.endpoint_error_deadline = None;
        }
        if next_popup.is_some() {
            self.popup_pending = false;
            self.popup_pending_deadline = None;
        }
        let selection_pane = match &self.word_selection_gesture {
            Some(gesture) => Some(&gesture.pane_id),
            None => self.selection.as_ref().map(|selection| &selection.pane_id),
        };
        let selection_invalidated = selection_pane.is_some_and(|pane_id| {
            let Some(previous_surface) = self.pane_surface.as_ref() else {
                return false;
            };
            let previous = previous_surface
                .panes
                .iter()
                .find(|pane| &pane.pane_id == pane_id);
            let next = surface.panes.iter().find(|pane| &pane.pane_id == pane_id);
            let (Some(previous), Some(next)) = (previous, next) else {
                return false;
            };
            previous.inner_rect.width != next.inner_rect.width
                || previous.inner_rect.height != next.inner_rect.height
                || previous.alternate_screen_active != next.alternate_screen_active
                // Ordinary selections are live buffer ranges. Only word gestures
                // cache content-dependent boundaries that output can invalidate.
                || (self.word_selection_gesture.is_some()
                    && previous.content_revision != next.content_revision)
        });
        if selection_invalidated {
            self.word_selection_gesture = None;
            self.selection = None;
            self.stop_selection_autoscroll();
            self.selection_highlight_clear_deadline = None;
        }
        for pane in &surface.panes {
            let Some(target) = self.pane_scroll_targets.get(&pane.pane_id).copied() else {
                continue;
            };
            let Some(scroll) = pane.scroll else {
                continue;
            };
            let target =
                target.min(usize::try_from(scroll.max_offset_from_bottom).unwrap_or(usize::MAX));
            if usize::try_from(scroll.offset_from_bottom).unwrap_or(usize::MAX) == target {
                self.pane_scroll_targets.remove(&pane.pane_id);
            }
        }
        let mut invalidated_copy_pane = None;
        if let Some(copy_mode) = self.copy_mode.as_mut() {
            if let Some(pane) = surface
                .panes
                .iter()
                .find(|pane| pane.pane_id == copy_mode.pane_id)
            {
                let geometry = (pane.inner_rect.width, pane.inner_rect.height);
                let coordinates_changed = copy_mode.geometry != geometry
                    || copy_mode.alternate_screen_active != pane.alternate_screen_active;
                if copy_mode.content_revision != pane.content_revision || coordinates_changed {
                    copy_mode.content_revision = pane.content_revision;
                    copy_mode.geometry = geometry;
                    copy_mode.alternate_screen_active = pane.alternate_screen_active;
                    if coordinates_changed {
                        copy_mode.selection = None;
                        invalidated_copy_pane = Some(copy_mode.pane_id.clone());
                    }
                    copy_mode.search_matches.clear();
                    copy_mode.search_total = 0;
                    copy_mode.search_current = None;
                    copy_mode.search_current_global = None;
                    copy_mode.search_generation = copy_mode.search_generation.saturating_add(1);
                    copy_mode.copy_after_search = false;
                }
                if let Some(scroll) = pane.scroll {
                    let actual_offset =
                        usize::try_from(scroll.offset_from_bottom).unwrap_or(usize::MAX);
                    if !self.pane_scroll_targets.contains_key(&pane.pane_id) {
                        copy_mode.offset_from_bottom = actual_offset;
                    }
                    copy_mode.max_offset_from_bottom =
                        usize::try_from(scroll.max_offset_from_bottom).unwrap_or(usize::MAX);
                }
            }
        }
        if invalidated_copy_pane.as_ref().is_some_and(|pane_id| {
            self.selection
                .as_ref()
                .is_some_and(|selection| &selection.pane_id == pane_id)
        }) {
            self.selection = None;
            self.stop_selection_autoscroll();
            self.selection_highlight_clear_deadline = None;
        }
        self.popup_terminal_id = next_popup;
        self.graphics
            .set_scene(std::mem::take(&mut surface.graphics));
        self.pane_surface = Some(surface);
        self.stale_pane_frame = None;
        self.pane_surface_generation = self.active_snapshot_generation;
        self.invalidate_link_hover();
        self.resume_mobile_switcher_if_ready();
        self.reconcile_input_source();
    }

    pub(crate) fn tick_popup_pending(&mut self, now: std::time::Instant) {
        if self
            .popup_pending_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.popup_pending = false;
            self.popup_pending_deadline = None;
        }
    }

    pub(crate) fn show_copy_feedback(&mut self, now: std::time::Instant) -> bool {
        if !self.config.clipboard_toast_enabled {
            return false;
        }
        self.copy_feedback = Some(crate::app::state::CopyFeedback {
            message: "copied to clipboard".to_owned(),
        });
        self.copy_feedback_deadline = Some(now + std::time::Duration::from_secs(2));
        true
    }

    pub(crate) fn tick_copy_feedback(&mut self, now: std::time::Instant) -> bool {
        let mut repaint = false;
        if self
            .copy_feedback_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.copy_feedback = None;
            self.copy_feedback_deadline = None;
            repaint = true;
        }
        if self
            .selection_highlight_clear_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.selection = None;
            self.selection_highlight_clear_deadline = None;
            repaint = true;
        }
        repaint
    }

    /// Show a transient client-side action error, restarting its lifetime.
    ///
    /// Every assignment must go through this setter so a repeated identical
    /// message gets a fresh deadline instead of inheriting the previous one.
    pub(super) fn set_endpoint_error(&mut self, message: impl Into<String>) {
        self.endpoint_error = Some(message.into());
        self.endpoint_error_deadline = Some(
            std::time::Instant::now() + std::time::Duration::from_secs(ENDPOINT_ERROR_TIMEOUT_SECS),
        );
    }

    pub(crate) fn tick_endpoint_error(&mut self, now: std::time::Instant) -> bool {
        if self.endpoint_error.is_none() {
            self.endpoint_error_deadline = None;
            return false;
        }
        if self
            .endpoint_error_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.endpoint_error = None;
            self.endpoint_error_deadline = None;
            return true;
        }
        false
    }

    pub(crate) fn timer_delay(&self, now: std::time::Instant) -> std::time::Duration {
        let default = std::time::Duration::from_millis(100);
        self.selection_autoscroll_deadline
            .into_iter()
            .chain(self.selection_repaint_deadline)
            .min()
            .map(|deadline| deadline.saturating_duration_since(now).min(default))
            .unwrap_or(default)
    }

    /// True once per passed usage reset, so its window redraws as "–".
    /// Why on the timer and not by the server: a reset is a clock fact the
    /// client can see, and the snapshot stays unchanged.
    pub(crate) fn take_usage_reset_redraw(&mut self) -> bool {
        let now = crate::protocol::usage_now();
        let since = std::mem::replace(&mut self.usage_resets_drawn_until, now);
        self.snapshot.as_ref().is_some_and(|snapshot| {
            crate::protocol::usage_redraw_due(
                &snapshot.agent_usage,
                self.config.agent_usage_style,
                since,
                now,
            )
        })
    }

    pub(crate) fn invalidate_pane_surface(&mut self) {
        // Why kept only when there is a surface: during a drag the next step
        // finds none, and the frame from before the drag must stay.
        if let Some(surface) = self.pane_surface.take() {
            // Why only an exact pair: a snapshot for another tab can arrive
            // before its surface, and the cells still show the last tab.
            let paired = self.snapshot.as_deref().filter(|snapshot| {
                self.pane_surface_generation == self.active_snapshot_generation
                    && surface.boot_id == snapshot.boot_id
                    && surface.projection_revision == snapshot.revision
            });
            self.stale_pane_frame = paired.map(|snapshot| StalePaneFrame {
                frame: surface.frame,
                tab_id: snapshot.focused_tab_id.clone(),
            });
        }
        self.pending_pane_surface = None;
        self.hits = ShellHitMap::default();
        self.host_mouse_pixels = None;
    }
}

#[cfg(test)]
mod container_entry_tests {
    use super::{ClientOpenPickerEntry, OpenPickerHost};
    use crate::api::schema::ContainerInfoDto;

    fn replica(id: &str, name: &str) -> ContainerInfoDto {
        ContainerInfoDto {
            reference: "review/web".into(),
            id: id.into(),
            name: name.into(),
            project: Some("review".into()),
            service: Some("web".into()),
            working_dir: None,
            workspace_id: None,
            ssh_host: None,
            is_default: false,
        }
    }

    #[test]
    fn compose_replicas_sharing_a_reference_get_their_own_entry_ids() {
        let first = ClientOpenPickerEntry::container(
            replica("aaaaaaaaaaaa", "review-web-1"),
            &OpenPickerHost::Local,
        );
        let second = ClientOpenPickerEntry::container(
            replica("bbbbbbbbbbbb", "review-web-2"),
            &OpenPickerHost::Local,
        );

        assert_ne!(first.id, second.id);
        assert_eq!(first.id, "aaaaaaaaaaaa");
        assert_eq!(second.id, "bbbbbbbbbbbb");
        assert_eq!(first.title, "review-web-1");
        assert_eq!(second.title, "review-web-2");
    }
}
