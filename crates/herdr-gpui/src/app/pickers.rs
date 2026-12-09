//! Cards that list something of the server to act on, and the menus a
//! right click or a button opens: Go to with each agent's request and
//! result, worktrees, previews, Ask AI, ssh hosts and containers, the
//! window's settings and the first-run card.

use super::*;
use crate::model::{CloseScope, FileTab, PaletteCommand};
use herdr::api::schema::{
    AssistInfo, AssistProductInfo, ContainerInfoDto, PreviewInfo, SshHostInfoDto, WorktreeInfo,
};

/// One agent of the Go to card.
#[derive(Clone, Debug)]
pub(super) struct GoToRow {
    pub(super) machine: usize,
    pub(super) pane_id: String,
    pub(super) label: String,
    pub(super) hint: String,
}

/// What the Go to card shows of the selected agent.
#[derive(Clone, Debug)]
pub(super) enum GoToPreview {
    Loading,
    /// The last request the agent was given and what it answered.
    Task {
        request: String,
        result: String,
    },
    /// Its recent output, when it was given no request.
    Screen(String),
    Failed(String),
}

/// A card listing something to act on.
#[derive(Clone, Debug)]
pub(super) enum Picker {
    GoTo {
        rows: Vec<GoToRow>,
        selected: usize,
        preview: GoToPreview,
    },
    /// `None` while the list is read.
    Worktrees(Option<Vec<WorktreeInfo>>),
    Previews(Option<Vec<PreviewInfo>>),
    Assist {
        products: Option<Vec<AssistProductInfo>>,
        running: Vec<AssistInfo>,
    },
    Hosts(Option<Vec<SshHostInfoDto>>),
    /// Containers here, or on the named ssh host.
    Containers {
        host: Option<String>,
        items: Option<Vec<ContainerInfoDto>>,
    },
    Settings,
    Onboarding,
}

/// A menu at the pointer: each entry runs a palette command.
#[derive(Clone, Debug)]
pub(super) struct Menu {
    pub(super) at: gpui::Point<Pixels>,
    pub(super) items: Vec<(String, PaletteCommand)>,
}

/// The menu's least width, as `render_menu` draws it.
pub(super) const MENU_WIDTH: f32 = 220.;

/// About how tall a menu of `items` entries draws: a `text_sm` row with
/// `py_1`, inside `p_1` and a border. Why an estimate: the menu is placed
/// before it is laid out, and a few pixels off still keeps it on screen.
pub(super) fn menu_height(items: usize) -> f32 {
    items as f32 * 28. + 10.
}

/// Where a menu opened at `at` draws so it stays inside `viewport`.
pub(super) fn menu_origin(
    at: gpui::Point<Pixels>,
    items: usize,
    viewport: gpui::Size<Pixels>,
) -> gpui::Point<Pixels> {
    let fit =
        |at: Pixels, size: f32, room: Pixels| px(f32::from(at).min(f32::from(room) - size).max(0.));
    gpui::point(
        fit(at.x, MENU_WIDTH, viewport.width),
        fit(at.y, menu_height(items), viewport.height),
    )
}

/// The Go to rows: every machine's agents, most urgent first.
pub(super) fn go_to_rows(
    machines: &[(usize, String, Option<&ClientShellSnapshot>)],
) -> Vec<GoToRow> {
    let mut rows = Vec::new();
    for (machine, label, snapshot) in machines {
        let Some(snapshot) = snapshot else {
            continue;
        };
        for entry in crate::model::palette_entries(Some(snapshot))
            .into_iter()
            .chain(crate::model::machine_palette_entries(
                &[(*machine, label.clone(), Some(snapshot))],
                usize::MAX,
            ))
        {
            let pane = match entry.command {
                PaletteCommand::FocusAgent(pane) | PaletteCommand::FocusAgentOn(_, pane) => pane,
                _ => continue,
            };
            if rows
                .iter()
                .any(|row: &GoToRow| row.machine == *machine && row.pane_id == pane)
            {
                continue;
            }
            rows.push(GoToRow {
                machine: *machine,
                pane_id: pane,
                label: entry.label.trim_start_matches("Agent ").to_owned(),
                hint: if machines.len() > 1 {
                    format!("{} · {label}", entry.hint)
                } else {
                    entry.hint
                },
            });
        }
    }
    rows
}

use herdr::protocol::{ClientShellSnapshot, UsageStyle};

/// The request Go to shows for a pane: the newest one sent to it.
pub(super) fn latest_task_for(
    tasks: Vec<herdr::api::schema::TaskInfo>,
    pane_id: &str,
) -> Option<herdr::api::schema::TaskInfo> {
    tasks
        .into_iter()
        .filter(|task| task.pane_id.as_deref() == Some(pane_id))
        .max_by_key(|task| task.created_at_ms)
}

impl HerdrApp {
    fn machines_view(&self) -> Vec<(usize, String, Option<&ClientShellSnapshot>)> {
        self.links
            .iter()
            .enumerate()
            .map(|(index, link)| (index, link.label.clone(), link.snapshot.as_ref()))
            .collect()
    }

    pub(super) fn open_picker(&mut self, picker: Picker, cx: &mut Context<Self>) {
        self.menu = None;
        let workspace = self
            .model
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.focused_workspace_id.clone());
        match &picker {
            Picker::GoTo { .. } => {}
            Picker::Worktrees(_) => {
                if let Some(method) = workspace.as_deref().and_then(requests::worktree_list) {
                    self.request(method, Pending::PickerList);
                }
            }
            Picker::Previews(_) => {
                if let Some(method) = requests::preview_list() {
                    self.request(method, Pending::PickerList);
                }
            }
            Picker::Assist { .. } => {
                if let Some(method) = requests::assist_products() {
                    self.request(method, Pending::PickerList);
                }
                if let Some(method) = requests::assist_list() {
                    self.request(method, Pending::PickerList);
                }
            }
            Picker::Hosts(_) => {
                if let Some(method) = requests::ssh_hosts() {
                    self.request(method, Pending::PickerList);
                }
            }
            Picker::Containers { host, .. } => {
                if let Some(method) = requests::container_list(host.as_deref()) {
                    self.request(method, Pending::PickerList);
                }
            }
            Picker::Settings | Picker::Onboarding => {}
        }
        // Why applied here too: a card opened over the settings replaces
        // them without closing, and the fonts typed there would be lost.
        if matches!(self.picker, Some(Picker::Settings)) {
            self.apply_font_inputs(None, cx);
        }
        self.picker = Some(picker);
        cx.notify();
    }

    pub(super) fn open_go_to(&mut self, cx: &mut Context<Self>) {
        let rows = go_to_rows(&self.machines_view());
        self.open_picker(
            Picker::GoTo {
                rows,
                selected: 0,
                preview: GoToPreview::Loading,
            },
            cx,
        );
        self.load_go_to_preview();
    }

    /// Asks the selected agent's machine for its requests, to show the
    /// last one and its result.
    fn load_go_to_preview(&mut self) {
        let Some(Picker::GoTo {
            rows,
            selected,
            preview,
        }) = self.picker.as_mut()
        else {
            return;
        };
        let Some(row) = rows.get(*selected).cloned() else {
            *preview = GoToPreview::Failed("no agents".into());
            return;
        };
        *preview = GoToPreview::Loading;
        if !self.links[row.machine].supports("task.list") {
            self.read_go_to_screen(row);
            return;
        }
        if let Some(method) = requests::task_list() {
            self.request_to(
                row.machine,
                method,
                Pending::GoToTasks {
                    pane_id: row.pane_id,
                },
            );
        }
    }

    fn read_go_to_screen(&mut self, row: GoToRow) {
        if let Some(method) = requests::pane_recent(&row.pane_id, 60) {
            self.request_to(row.machine, method, Pending::GoToScreen);
        }
    }

    fn selected_go_to_row(&self) -> Option<GoToRow> {
        match self.picker.as_ref()? {
            Picker::GoTo { rows, selected, .. } => rows.get(*selected).cloned(),
            _ => None,
        }
    }

    /// Takes a Go to answer from any machine.
    pub(super) fn on_go_to(&mut self, pending: Pending, result: Result<ResponseResult, String>) {
        let Some(row) = self.selected_go_to_row() else {
            return;
        };
        let set = |this: &mut Self, value: GoToPreview| {
            if let Some(Picker::GoTo { preview, .. }) = this.picker.as_mut() {
                *preview = value;
            }
        };
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                set(self, GoToPreview::Failed(error));
                return;
            }
        };
        match (pending, result) {
            (Pending::GoToTasks { pane_id }, ResponseResult::TaskList { tasks }) => {
                if pane_id != row.pane_id {
                    return;
                }
                match latest_task_for(tasks, &pane_id) {
                    Some(task) => {
                        set(
                            self,
                            GoToPreview::Task {
                                request: task.text.clone(),
                                result: String::new(),
                            },
                        );
                        if let Some(method) = requests::task_result(&task.task_id) {
                            self.request_to(
                                row.machine,
                                method,
                                Pending::GoToResult { request: task.text },
                            );
                        }
                    }
                    None => self.read_go_to_screen(row),
                }
            }
            (Pending::GoToResult { request }, ResponseResult::TaskResult { result }) => {
                set(
                    self,
                    GoToPreview::Task {
                        request,
                        result: result.text,
                    },
                );
            }
            (Pending::GoToScreen, ResponseResult::PaneRead { read }) => {
                set(self, GoToPreview::Screen(read.text));
            }
            _ => {}
        }
    }

    /// Takes the answer that fills the open card's list.
    pub(super) fn on_picker_list(&mut self, result: ResponseResult) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        match (picker, result) {
            (Picker::Worktrees(items), ResponseResult::WorktreeList { worktrees, .. }) => {
                *items = Some(worktrees)
            }
            (Picker::Previews(items), ResponseResult::PreviewList { previews }) => {
                *items = Some(previews)
            }
            (
                Picker::Assist { products, .. },
                ResponseResult::AssistProducts { products: list },
            ) => *products = Some(list),
            (Picker::Assist { running, .. }, ResponseResult::AssistList { assists }) => {
                *running = assists
            }
            (Picker::Hosts(items), ResponseResult::SshHosts { hosts }) => *items = Some(hosts),
            (Picker::Containers { items, .. }, ResponseResult::ContainerList { containers }) => {
                *items = Some(containers)
            }
            _ => {}
        }
    }

    /// Something the card did changed the server; read its list again.
    pub(super) fn after_picker_action(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = self.picker.clone() {
            match picker {
                Picker::Worktrees(_) | Picker::Previews(_) | Picker::Assist { .. } => {
                    self.open_picker(picker, cx)
                }
                _ => {}
            }
        }
    }

    fn picker_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if key == "escape" {
            self.close_picker(cx);
            cx.stop_propagation();
            return;
        }
        let Some(Picker::GoTo { rows, selected, .. }) = self.picker.as_mut() else {
            return;
        };
        match key {
            "down" => *selected = (*selected + 1).min(rows.len().saturating_sub(1)),
            "up" => *selected = selected.saturating_sub(1),
            "enter" => {
                if let Some(row) = rows.get(*selected).cloned() {
                    self.picker = None;
                    self.go_to_agent(row, window, cx);
                }
                cx.stop_propagation();
                return;
            }
            _ => return,
        }
        self.load_go_to_preview();
        cx.stop_propagation();
        cx.notify();
    }

    fn go_to_agent(&mut self, row: GoToRow, window: &mut Window, cx: &mut Context<Self>) {
        if self.switch_machine(row.machine, cx) {
            self.model.main = Some(MainTab::Terminals);
            self.request(requests::focus_pane(&row.pane_id), Pending::Ignore);
            self.terminal.update(cx, |terminal, cx| {
                terminal.focus_handle(cx).focus(window, cx)
            });
        }
        cx.notify();
    }

    pub(super) fn close_picker(&mut self, cx: &mut Context<Self>) {
        if matches!(self.picker, Some(Picker::Settings)) {
            self.apply_font_inputs(None, cx);
        }
        if matches!(self.picker, Some(Picker::Onboarding)) {
            self.settings.onboarded = true;
            self.save_settings();
        }
        self.picker = None;
        cx.notify();
    }

    pub(super) fn save_settings(&mut self) {
        if let Some(path) = crate::settings::path() {
            if let Err(error) = crate::settings::save_to(&path, &self.settings) {
                self.model.status = format!("settings not saved: {error}");
            }
        }
    }

    pub(super) fn apply_theme(&self, window: &mut Window, cx: &mut App) {
        color::set_light(self.settings.theme == crate::settings::Theme::Light);
        let mode = match self.settings.theme {
            crate::settings::Theme::Dark => gpui_component::ThemeMode::Dark,
            crate::settings::Theme::Light => gpui_component::ThemeMode::Light,
        };
        gpui_component::Theme::change(mode, Some(window), cx);
    }

    /// Opens a menu of `items` at the pointer.
    pub(super) fn open_menu(
        &mut self,
        at: gpui::Point<Pixels>,
        items: Vec<(String, PaletteCommand)>,
        cx: &mut Context<Self>,
    ) {
        if !items.is_empty() {
            self.menu = Some(Menu { at, items });
            self.menu_at = at;
        }
        cx.notify();
    }

    /// The ways to open `path`, as menu entries; with `always`, choosing one
    /// also keeps it for the file's kind.
    pub(super) fn open_with_menu(&self, path: &str, always: bool) -> Vec<(String, PaletteCommand)> {
        let browser = self.supports("preview.start")
            && crate::model::browser_preview_root(self.model.files.root.as_deref(), path).is_some();
        let pattern = crate::open_with::kind_pattern(path);
        let mut items: Vec<_> = crate::open_with::choices(&self.open_rules, path, browser)
            .into_iter()
            .map(|(label, opener)| {
                let label = if always {
                    format!("Always open {pattern} with {label}")
                } else {
                    label
                };
                let command = PaletteCommand::FileOpenAs {
                    path: path.to_owned(),
                    opener,
                    always,
                };
                (label, command)
            })
            .collect();
        items.push((
            if always {
                "Just this once…".into()
            } else {
                format!("Always open {pattern} with…")
            },
            PaletteCommand::FileOpenWith {
                path: path.to_owned(),
                always: !always,
            },
        ));
        items
    }

    pub(super) fn file_menu(&self, path: &str, directory: bool) -> Vec<(String, PaletteCommand)> {
        let mut items = Vec::new();
        let host_only = !current_space_off_host(&self.model);
        if !directory {
            items.push(("Open".into(), PaletteCommand::FileOpen(path.to_owned())));
            items.push((
                "Open with…".into(),
                PaletteCommand::FileOpenWith {
                    path: path.to_owned(),
                    always: false,
                },
            ));
            items.push((
                "Open in the terminal's editor".into(),
                PaletteCommand::FileEditor(path.to_owned()),
            ));
            if crate::model::preview_kind(path).is_some_and(|kind| kind.draws_in_tab()) {
                items.push((
                    "Preview".into(),
                    PaletteCommand::FilePreview(path.to_owned()),
                ));
            }
            if host_only && self.model.files.git.contains_key(path) {
                items.push((
                    "Changes against HEAD".into(),
                    PaletteCommand::FileDiff(path.to_owned()),
                ));
            }
        } else {
            items.push((
                "Serve this folder for a browser".into(),
                PaletteCommand::StartPreviewAt(path.to_owned()),
            ));
        }
        if host_only {
            items.push(("Rename".into(), PaletteCommand::FileRename(path.to_owned())));
            items.push((
                "Move to trash".into(),
                PaletteCommand::FileTrash(path.to_owned()),
            ));
        }
        items.push((
            "Download to this computer".into(),
            PaletteCommand::FileDownload(path.to_owned()),
        ));
        items.push((
            "Copy the path".into(),
            PaletteCommand::CopyText(path.to_owned()),
        ));
        items
    }

    /// The menu of an opened file's tab: close it, the others, or those
    /// after it in the bar.
    pub(super) fn file_tab_menu(&self, tab: &FileTab) -> Vec<(String, PaletteCommand)> {
        let tabs = self.model.file_tabs();
        let index = tabs.iter().position(|open| open == tab);
        let mut items = vec![("Close".into(), PaletteCommand::CloseFileTab(tab.clone()))];
        if tabs.len() > 1 {
            items.push((
                "Close others".into(),
                PaletteCommand::CloseFileTabs(tab.clone(), CloseScope::Others),
            ));
        }
        if index.is_some_and(|index| index + 1 < tabs.len()) {
            items.push((
                "Close to the right".into(),
                PaletteCommand::CloseFileTabs(tab.clone(), CloseScope::Right),
            ));
        }
        items
    }

    pub(super) fn space_menu(&self) -> Vec<(String, PaletteCommand)> {
        vec![
            ("Rename".into(), PaletteCommand::RenameSpace),
            ("Worktrees…".into(), PaletteCommand::Worktrees),
            ("Move up".into(), PaletteCommand::MoveSpace(-1)),
            ("Move down".into(), PaletteCommand::MoveSpace(1)),
            ("Move to the top".into(), PaletteCommand::MoveSpaceToTop),
            ("Close".into(), PaletteCommand::CloseSpace),
        ]
    }

    pub(super) fn pane_menu(&self, cx: &App) -> Vec<(String, PaletteCommand)> {
        let mut items = Vec::new();
        if self.terminal.read(cx).selection_params().is_some() {
            items.push(("Copy".into(), PaletteCommand::CopySelection));
        }
        items.extend([
            ("Paste".into(), PaletteCommand::Paste),
            ("Split right".into(), PaletteCommand::SplitRight),
            ("Split down".into(), PaletteCommand::SplitDown),
            ("Zoom, or back".into(), PaletteCommand::ToggleZoom),
            ("Rename the pane".into(), PaletteCommand::RenamePane),
            ("Find in the pane".into(), PaletteCommand::FindInPane),
            (
                "Select the command's output".into(),
                PaletteCommand::SelectCommandOutput,
            ),
            ("Clear".into(), PaletteCommand::ClearPane),
            (
                "Scrollback in the editor".into(),
                PaletteCommand::EditScrollback,
            ),
            ("Ask AI about this pane".into(), PaletteCommand::Assist),
            ("New tab".into(), PaletteCommand::NewTab),
            ("Close the pane".into(), PaletteCommand::ClosePane),
        ]);
        items
    }

    pub(super) fn global_menu(&self) -> Vec<(String, PaletteCommand)> {
        vec![
            ("Commands…".into(), PaletteCommand::OpenPalette),
            ("Go to an agent…".into(), PaletteCommand::GoTo),
            ("Previews…".into(), PaletteCommand::Previews),
            ("Ask AI…".into(), PaletteCommand::Assist),
            ("Agent integrations…".into(), PaletteCommand::Integrations),
            ("Settings…".into(), PaletteCommand::Settings),
            ("Actions and keys".into(), PaletteCommand::Help),
            (
                "Reload the server's configuration".into(),
                PaletteCommand::ReloadConfig,
            ),
        ]
    }

    pub(super) fn new_space_menu(&self) -> Vec<(String, PaletteCommand)> {
        vec![
            (
                "Here, where new spaces start".into(),
                PaletteCommand::NewSpace,
            ),
            (
                "A worktree of this space…".into(),
                PaletteCommand::Worktrees,
            ),
            ("In a container…".into(), PaletteCommand::OpenContainer),
            ("On an ssh host…".into(), PaletteCommand::OpenSsh),
        ]
    }

    pub(super) fn render_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let menu = self.menu.as_ref()?;
        let origin = menu_origin(menu.at, menu.items.len(), window.viewport_size());
        Some(
            div()
                .id("menu-backdrop")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .absolute()
                        .left(origin.x)
                        .top(origin.y)
                        .min_w(px(MENU_WIDTH))
                        .flex()
                        .flex_col()
                        .p_1()
                        .rounded_md()
                        .bg(rgb(color::panel()))
                        .border_1()
                        .border_color(rgb(color::border()))
                        .children(menu.items.iter().enumerate().map(
                            |(index, (label, command))| {
                                let command = command.clone();
                                div()
                                    .id(("menu-item", index))
                                    .px_3()
                                    .py_1()
                                    .rounded_sm()
                                    .text_sm()
                                    .cursor_pointer()
                                    .hover(|this| this.bg(rgb(color::selected())))
                                    .child(label.clone())
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.menu = None;
                                            this.run_command(command.clone(), window, cx);
                                        }),
                                    )
                            },
                        )),
                ),
        )
    }

    pub(super) fn render_picker(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let picker = self.picker.as_ref()?;
        let small = |id: SharedString, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .rounded_md()
                .text_xs()
                .cursor_pointer()
                .text_color(rgb(color::accent()))
                .hover(|this| this.bg(rgb(color::hover())))
                .child(label)
        };
        let row = || div().flex().flex_row().items_center().gap_3().py_0p5();
        let muted = |text: String| div().text_xs().text_color(rgb(color::muted())).child(text);
        let reading = || muted("reading…".into()).into_any_element();
        let (title, body): (&str, AnyElement) = match picker {
            Picker::GoTo {
                rows,
                selected,
                preview,
            } => {
                let list = div()
                    .id("goto-list")
                    .w(px(260.))
                    .flex()
                    .flex_col()
                    .max_h(px(440.))
                    .overflow_y_scroll()
                    .children(rows.iter().enumerate().map(|(index, entry)| {
                        let pick = entry.clone();
                        div()
                            .id(("goto", index))
                            .flex()
                            .flex_col()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(index == *selected, |this| this.bg(rgb(color::selected())))
                            .hover(|this| this.bg(rgb(color::hover())))
                            .child(div().text_sm().child(entry.label.clone()))
                            .child(muted(entry.hint.clone()))
                            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                if event.click_count() >= 2 {
                                    this.picker = None;
                                    this.go_to_agent(pick.clone(), window, cx);
                                    return;
                                }
                                if let Some(Picker::GoTo { selected, .. }) = this.picker.as_mut() {
                                    *selected = index;
                                }
                                this.load_go_to_preview();
                                cx.notify();
                            }))
                    }));
                let shown: AnyElement = match preview {
                    GoToPreview::Loading => reading(),
                    GoToPreview::Failed(error) => muted(error.clone()).into_any_element(),
                    GoToPreview::Screen(text) => div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(muted("recent output".into()))
                        .child(div().text_xs().font_family("monospace").child(text.clone()))
                        .into_any_element(),
                    GoToPreview::Task { request, result } => div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(muted("asked".into()))
                        .child(div().text_sm().child(request.clone()))
                        .child(muted("answered".into()))
                        .child(gpui_component::text::TextView::markdown(
                            "goto-result",
                            if result.is_empty() {
                                "…".to_owned()
                            } else {
                                result.clone()
                            },
                        ))
                        .into_any_element(),
                };
                (
                    "Go to an agent",
                    div()
                        .flex()
                        .flex_row()
                        .gap_3()
                        .child(list)
                        .child(
                            div()
                                .id("goto-preview")
                                .flex_1()
                                .min_w_0()
                                .max_h(px(440.))
                                .overflow_y_scroll()
                                .child(shown),
                        )
                        .into_any_element(),
                )
            }
            Picker::Worktrees(None)
            | Picker::Previews(None)
            | Picker::Hosts(None)
            | Picker::Containers { items: None, .. } => (picker_title(picker), reading()),
            Picker::Worktrees(Some(items)) => (
                "Worktrees",
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(items.iter().enumerate().map(|(index, item)| {
                        let path = item.path.clone();
                        let open = item.open_workspace_id.clone();
                        let remove = item.open_workspace_id.clone().filter(|_| item.is_linked_worktree);
                        row()
                            .child(div().w(px(180.)).text_sm().child(
                                // Why the branch first: every worktree of a
                                // repository carries the repository's name.
                                item.branch.clone().unwrap_or_else(|| item.label.clone()),
                            ))
                            .child(div().flex_1().min_w_0().overflow_hidden().child(muted(item.path.clone())))
                            .child(match open {
                                Some(workspace) => small(format!("show-{index}").into(), "Show").on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.picker = None;
                                        this.model.reveal_terminals();
                                        this.request(requests::focus_workspace(&workspace), Pending::Ignore);
                                        cx.notify();
                                    }),
                                ),
                                None => small(format!("open-{index}").into(), "Open").on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let workspace = this.model.snapshot.as_ref().and_then(|s| s.focused_workspace_id.clone());
                                        if let Some(method) = workspace.as_deref().and_then(|w| requests::worktree_open(w, &path)) {
                                            this.request(method, Pending::PickerAction);
                                        }
                                        cx.notify();
                                    }),
                                ),
                            })
                            .children(remove.map(|workspace| {
                                small(format!("remove-{index}").into(), "Remove").on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if this.confirm_close(
                                            &format!("worktree:{workspace}"),
                                            "click Remove again to delete the worktree and close its space",
                                        ) {
                                            if let Some(method) = requests::worktree_remove(&workspace, false) {
                                                this.request(method, Pending::PickerAction);
                                            }
                                        }
                                        cx.notify();
                                    },
                                ))
                            }))
                    }))
                    .child(
                        row()
                            .pt_2()
                            .child(div().w(px(260.)).child(Input::new(&self.card_input).small()))
                            .child(small("new-worktree".into(), "New worktree").on_click(cx.listener(
                                |this, _, _, cx| {
                                    let branch = this.card_input.read(cx).value().trim().to_owned();
                                    let workspace = this.model.snapshot.as_ref().and_then(|s| s.focused_workspace_id.clone());
                                    if branch.is_empty() {
                                        this.model.status = "type the new branch's name".into();
                                    } else if let Some(method) = workspace.as_deref().and_then(|w| requests::worktree_create(w, &branch)) {
                                        this.picker = None;
                                        this.clear_card_input = true;
                                        this.request(method, Pending::Ignore);
                                    }
                                    cx.notify();
                                },
                            ))),
                    )
                    .into_any_element(),
            ),
            Picker::Previews(Some(items)) => (
                "Previews",
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(items.is_empty(), |this| this.child(muted("no previews run".into())))
                    .children(items.iter().enumerate().map(|(index, item)| {
                        let url = item.url.clone();
                        let id = item.preview_id.clone();
                        row()
                            .child(div().flex_1().text_sm().child(item.url.clone()))
                            .child(muted(item.root.clone()))
                            .child(small(format!("open-{index}").into(), "Open").on_click(cx.listener(
                                move |_, _, _, cx| cx.open_url(&url),
                            )))
                            .child(small(format!("stop-{index}").into(), "Stop").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(method) = requests::preview_stop(&id) {
                                        this.request(method, Pending::PickerAction);
                                    }
                                    cx.notify();
                                },
                            )))
                    }))
                    .child(row().pt_2().child(small("serve".into(), "Serve the selected folder").on_click(
                        cx.listener(|this, _, window, cx| {
                            if let Some(directory) = this.target_directory() {
                                this.run_command(PaletteCommand::StartPreviewAt(directory), window, cx);
                            }
                        }),
                    )))
                    .into_any_element(),
            ),
            Picker::Assist { products, running } => (
                "Ask AI about the focused pane",
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(running.iter().map(|assist| {
                        muted(format!(
                            "{:?} is assisting {}",
                            assist.product,
                            assist.target_pane_id.clone().unwrap_or_default()
                        ))
                    }))
                    .child(match products {
                        None => reading(),
                        Some(list) if list.is_empty() => {
                            muted("no assisting agent is installed on the server".into()).into_any_element()
                        }
                        Some(list) => div()
                            .flex()
                            .flex_col()
                            .children(list.iter().enumerate().map(|(index, product)| {
                                let value = serde_json::to_value(product.product).unwrap_or_default();
                                row()
                                    .child(div().w(px(160.)).text_sm().child(format!("{:?}", product.product)))
                                    .child(div().flex_1().child(muted(product.path.clone())))
                                    .child(small(format!("ask-{index}").into(), "Ask").on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if let Some(method) = this
                                                .focused_pane()
                                                .and_then(|pane| requests::assist_start(&pane, &value))
                                            {
                                                this.picker = None;
                                                this.model.main = Some(MainTab::Terminals);
                                                this.request(method, Pending::Ignore);
                                            }
                                            cx.notify();
                                        },
                                    )))
                            }))
                            .into_any_element(),
                    })
                    .into_any_element(),
            ),
            Picker::Hosts(Some(hosts)) => (
                "Open a space on an ssh host",
                div()
                    .id("hosts")
                    .flex()
                    .flex_col()
                    .max_h(px(440.))
                    .overflow_y_scroll()
                    .when(hosts.is_empty(), |this| this.child(muted("no hosts in the ssh configuration".into())))
                    .children(hosts.iter().enumerate().map(|(index, host)| {
                        let shell = host.alias.clone();
                        let inside = host.alias.clone();
                        row()
                            .child(div().w(px(200.)).text_sm().child(host.alias.clone()))
                            .child(div().flex_1().child(muted(
                                host.hostname.clone().unwrap_or_default(),
                            )))
                            .child(small(format!("shell-{index}").into(), "Shell").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(method) = requests::ssh_open(&shell) {
                                        this.picker = None;
                                        this.request(method, Pending::Ignore);
                                    }
                                    cx.notify();
                                },
                            )))
                            .child(small(format!("containers-{index}").into(), "Containers").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.open_picker(
                                        Picker::Containers {
                                            host: Some(inside.clone()),
                                            items: None,
                                        },
                                        cx,
                                    )
                                }),
                            ))
                    }))
                    .into_any_element(),
            ),
            Picker::Containers {
                host,
                items: Some(items),
            } => (
                "Open a space in a container",
                div()
                    .id("containers")
                    .flex()
                    .flex_col()
                    .max_h(px(440.))
                    .overflow_y_scroll()
                    .when(items.is_empty(), |this| this.child(muted("no running containers".into())))
                    .children(items.iter().enumerate().map(|(index, item)| {
                        let reference = item.reference.clone();
                        let host = host.clone();
                        row()
                            .child(div().w(px(220.)).text_sm().child(item.name.clone()))
                            .child(div().flex_1().child(muted(
                                item.project.clone().unwrap_or_default(),
                            )))
                            .child(small(format!("container-{index}").into(), "Open").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(method) = requests::container_open(host.as_deref(), &reference) {
                                        this.picker = None;
                                        this.request(method, Pending::Ignore);
                                    }
                                    cx.notify();
                                },
                            )))
                    }))
                    .into_any_element(),
            ),
            Picker::Settings => {
                let settings = &self.settings;
                let choice = |id: &'static str, label: &'static str, on: bool| {
                    div()
                        .id(id)
                        .px_2()
                        .py_0p5()
                        .rounded_md()
                        .text_xs()
                        .cursor_pointer()
                        .when(on, |this| this.bg(rgb(color::selected())).text_color(rgb(color::text())))
                        .when(!on, |this| this.text_color(rgb(color::muted())))
                        .hover(|this| this.bg(rgb(color::hover())))
                        .child(label)
                };
                use crate::settings::{Corner, Theme};
                (
                    "Settings",
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Theme"))
                                .child(choice("theme-dark", "Dark", settings.theme == Theme::Dark).on_click(
                                    cx.listener(|this, _, window, cx| this.set_theme(Theme::Dark, window, cx)),
                                ))
                                .child(choice("theme-light", "Light", settings.theme == Theme::Light).on_click(
                                    cx.listener(|this, _, window, cx| this.set_theme(Theme::Light, window, cx)),
                                )),
                        )
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Notifications"))
                                .child(choice("toast-top", "Top right", settings.toast_corner == Corner::TopRight).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.settings.toast_corner = Corner::TopRight;
                                        this.save_settings();
                                        cx.notify();
                                    }),
                                ))
                                .child(choice("toast-bottom", "Bottom right", settings.toast_corner == Corner::BottomRight).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.settings.toast_corner = Corner::BottomRight;
                                        this.save_settings();
                                        cx.notify();
                                    }),
                                ))
                                .child(choice("toast-desktop", "Also on the desktop", settings.desktop_notifications).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.settings.desktop_notifications = !this.settings.desktop_notifications;
                                        this.save_settings();
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Bell"))
                                .child(choice("bell-tint", "Tint the terminal", settings.bell_tint).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.settings.bell_tint = !this.settings.bell_tint;
                                        this.save_settings();
                                        cx.notify();
                                    }),
                                ))
                                .child(choice("attention", "Ask for attention", settings.attention).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.settings.attention = !this.settings.attention;
                                        this.save_settings();
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Agent usage"))
                                .children(
                                    [
                                        (UsageStyle::Clock, "usage-clock", "Reset time 14:30"),
                                        (UsageStyle::Countdown, "usage-countdown", "Time left 2h13m"),
                                        (UsageStyle::Bar, "usage-bar", "Gauge █▋░░"),
                                        (UsageStyle::Pace, "usage-pace", "Pace 42%▲"),
                                    ]
                                    .into_iter()
                                    .map(|(style, id, label)| {
                                        choice(id, label, settings.usage_style == style).on_click(cx.listener(
                                            move |this, _, _, cx| {
                                                this.settings.usage_style = style;
                                                this.save_settings();
                                                cx.notify();
                                            },
                                        ))
                                    }),
                                ),
                        )
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Editor keys"))
                                .child(choice("editor-vim", "Vim", settings.vim_mode).on_click(
                                    cx.listener(|this, _, _, cx| this.set_vim_mode(true, cx)),
                                ))
                                .child(choice("editor-plain", "Standard", !settings.vim_mode).on_click(
                                    cx.listener(|this, _, _, cx| this.set_vim_mode(false, cx)),
                                )),
                        )
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Font"))
                                .child(div().flex_1().child(Input::new(&self.font_input).small()))
                                .child(div().w(px(64.)).child(Input::new(&self.font_size_input).small())),
                        )
                        .children(self.render_font_suggestions(crate::fonts::Field::Families, cx))
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Fallback fonts"))
                                .child(div().flex_1().child(Input::new(&self.fallback_input).small())),
                        )
                        .children(self.render_font_suggestions(crate::fonts::Field::Fallbacks, cx))
                        .child(
                            row()
                                .child(div().w(px(160.)).text_sm().child("Updates"))
                                .child(choice("update-check", "Look for new versions", settings.update_check).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.settings.update_check = !this.settings.update_check;
                                        this.save_settings();
                                        this.check_for_update_now(cx);
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            row()
                                .pt_2()
                                .child(small("settings-integrations".into(), "Agent integrations…").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.close_picker(cx);
                                        this.open_integrations(cx);
                                    }),
                                ))
                                .child(small("settings-reload".into(), "Reload the server's configuration").on_click(
                                    cx.listener(|this, _, _, cx| this.reload_config(cx)),
                                )),
                        )
                        .into_any_element(),
                )
            }
            Picker::Onboarding => (
                "Welcome to herdr",
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_sm()
                    .child("The left column switches between Spaces, each space with its agents under it, and Files, the files of the space you are in.")
                    .child("Open a file to read or edit it with vim's keys over the whole main area; images and Markdown open in a preview tab.")
                    .child("Ctrl+Shift+P finds every action, agent and space. F1 lists the keys. Right click a pane, a file or a space for its menu; ≡ in the status line opens the main menu.")
                    .child(muted("This card shows once.".into()))
                    .into_any_element(),
            ),
        };
        Some(
            div()
                .absolute()
                .top(px(56.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("picker")
                        // Why occluded: the terminal under the card would
                        // take a press and the focus from a field on it.
                        .occlude()
                        .w(px(if matches!(picker, Picker::GoTo { .. }) {
                            860.
                        } else {
                            680.
                        }))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_4()
                        .rounded_md()
                        .bg(rgb(color::panel()))
                        .border_1()
                        .border_color(rgb(color::border()))
                        // Why only Go to tracks the card's focus: it is the one
                        // walked with the keys, and on the others the card
                        // would take the focus from their text field.
                        .when(matches!(picker, Picker::GoTo { .. }), |this| {
                            this.track_focus(&self.picker_focus)
                        })
                        .on_key_down(cx.listener(Self::picker_key))
                        .child(
                            div()
                                .text_color(rgb(color::text()))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(body)
                        .child(
                            div().flex().flex_row().justify_end().child(
                                div()
                                    .id("picker-close")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .text_sm()
                                    .cursor_pointer()
                                    .bg(rgb(color::selected()))
                                    .hover(|this| this.bg(rgb(color::hover())))
                                    .child("Close")
                                    .on_click(cx.listener(|this, _, _, cx| this.close_picker(cx))),
                            ),
                        ),
                ),
        )
    }

    fn set_theme(
        &mut self,
        theme: crate::settings::Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings.theme = theme;
        self.save_settings();
        self.apply_theme(window, cx);
        cx.notify();
    }
}

fn picker_title(picker: &Picker) -> &'static str {
    match picker {
        Picker::Worktrees(_) => "Worktrees",
        Picker::Previews(_) => "Previews",
        Picker::Hosts(_) => "Open a space on an ssh host",
        Picker::Containers { .. } => "Open a space in a container",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_near_the_window_edge_moves_inside_it() {
        let viewport = gpui::size(px(800.), px(600.));
        let inside = menu_origin(gpui::point(px(100.), px(50.)), 3, viewport);
        assert_eq!(inside, gpui::point(px(100.), px(50.)));
        let corner = menu_origin(gpui::point(px(790.), px(590.)), 3, viewport);
        assert!(f32::from(corner.x) + MENU_WIDTH <= 800., "{corner:?}");
        assert!(f32::from(corner.y) + menu_height(3) <= 600., "{corner:?}");
        let tiny = menu_origin(
            gpui::point(px(10.), px(10.)),
            30,
            gpui::size(px(100.), px(100.)),
        );
        assert_eq!(
            tiny,
            gpui::point(px(0.), px(0.)),
            "never above or left of the window"
        );
    }

    fn task(id: &str, pane: Option<&str>, created: u64) -> herdr::api::schema::TaskInfo {
        serde_json::from_value(serde_json::json!({
            "task_id": id,
            "state": "completed",
            "target": "t",
            "terminal_id": "term",
            "location": { "id": "local", "kind": "host" },
            "text": format!("request {id}"),
            "created_at_ms": created,
            "pane_id": pane,
        }))
        .unwrap()
    }

    #[test]
    fn go_to_shows_the_newest_request_sent_to_the_pane() {
        let tasks = vec![
            task("a", Some("p1"), 10),
            task("b", Some("p2"), 30),
            task("c", Some("p1"), 20),
            task("d", None, 40),
        ];
        assert_eq!(latest_task_for(tasks.clone(), "p1").unwrap().task_id, "c");
        assert_eq!(latest_task_for(tasks.clone(), "p2").unwrap().task_id, "b");
        assert!(latest_task_for(tasks, "p9").is_none());
    }

    #[test]
    fn go_to_lists_every_machines_agents_once_most_urgent_first() {
        let one = crate::model::tests_support::snapshot();
        let two = crate::model::tests_support::snapshot();
        let rows = go_to_rows(&[
            (0, "local".into(), Some(&one)),
            (1, "build".into(), Some(&two)),
            (2, "gpu".into(), None),
        ]);
        let order = rows
            .iter()
            .map(|row| (row.machine, row.pane_id.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            order,
            [
                (0, "p3"),
                (0, "p2"),
                (0, "p1"),
                (1, "p3"),
                (1, "p2"),
                (1, "p1")
            ]
        );
        assert!(rows[3].hint.contains("build"), "{}", rows[3].hint);
        assert_eq!(rows[0].label, "third");
    }
}
