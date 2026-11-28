//! The window: the sidebar with its spaces and files layers, the main area
//! with terminal tabs and documents, and the status bar. It owns the link to
//! the server and turns what the server says into the model.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    actions, div, prelude::FluentBuilder as _, px, rgb, AnyElement, App, AppContext as _, Context,
    Entity, ExternalPaths, FocusHandle, Focusable, Font, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window,
};
use gpui_component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_component::resizable::{h_resizable, resizable_panel};
use gpui_component::Sizable as _;
use herdr::api::schema::{
    AgentStatus, FileChange, FileOperation, FileReadParams, FilesReplaceParams,
    LayoutSetSplitRatioParams, Method, PaneUploadCancelParams, PaneUploadCollision,
    PaneUploadFinishParams, ResponseResult,
};
use herdr::protocol::{ClientMessage, ClientMouseKind, ClientPaneInputEvent, ClientSurfaceSize};

use crate::connection::{request_message, Connection, Event, Target};
use crate::input::mouse_event;
use crate::model::{
    blocked_elsewhere, current_space, join_path, space_rows, Layer, MainTab, Model, SpaceRow,
};
use crate::requests;
use crate::terminal::{TerminalEvent, TerminalPane};

actions!(
    herdr,
    [
        SaveFile,
        ToggleLayer,
        FocusSearch,
        CloseTab,
        RefreshFiles,
        ShowDiff,
        NewTab,
        SplitRight,
        SplitDown,
        ClosePane,
        NewSpace,
        OpenPalette
    ]
);

/// Keys the window handles itself. Why ctrl+shift: plain ctrl chords
/// belong to the applications in the terminals.
pub fn bind_keys(cx: &mut App) {
    // Why the layout chords only from a terminal and the rest never from a
    // text field: a chord typed while editing must not close a pane or move
    // the reader away from the text.
    cx.bind_keys([
        KeyBinding::new("ctrl-s", SaveFile, Some("Document")),
        KeyBinding::new("ctrl-shift-e", ToggleLayer, Some("!Input")),
        KeyBinding::new("ctrl-shift-f", FocusSearch, Some("!Input")),
        KeyBinding::new("ctrl-shift-w", CloseTab, Some("!Input")),
        KeyBinding::new("ctrl-shift-r", RefreshFiles, Some("!Input")),
        KeyBinding::new("ctrl-shift-d", ShowDiff, Some("!Input")),
        KeyBinding::new("ctrl-shift-n", NewSpace, Some("!Input")),
        KeyBinding::new("ctrl-shift-t", NewTab, Some("Terminal")),
        KeyBinding::new("ctrl-shift-l", SplitRight, Some("Terminal")),
        KeyBinding::new("ctrl-shift-j", SplitDown, Some("Terminal")),
        KeyBinding::new("ctrl-shift-x", ClosePane, Some("Terminal")),
        // Why from anywhere: the palette is how to find every other key.
        KeyBinding::new("ctrl-shift-p", OpenPalette, None),
    ]);
}

mod color {
    pub const BG: u32 = 0x11151c;
    pub const RAIL: u32 = 0x151a22;
    pub const PANEL: u32 = 0x19202a;
    pub const BORDER: u32 = 0x2a3340;
    pub const TEXT: u32 = 0xe3e8f0;
    pub const MUTED: u32 = 0x8b96a8;
    pub const ACCENT: u32 = 0x8aa8ff;
    pub const SELECTED: u32 = 0x23304d;
    pub const HOVER: u32 = 0x1d2532;
    pub const BLOCKED: u32 = 0xff7a6b;
    pub const WORKING: u32 = 0xf0b43c;
    pub const DONE: u32 = 0x5fcf8e;
    pub const IDLE: u32 = 0x6b7686;
}

fn status_color(status: AgentStatus) -> u32 {
    match status {
        AgentStatus::Blocked => color::BLOCKED,
        AgentStatus::Working => color::WORKING,
        AgentStatus::Done => color::DONE,
        AgentStatus::Idle | AgentStatus::Unknown => color::IDLE,
    }
}

fn dot(status: AgentStatus) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(8.))
        .rounded_full()
        .bg(rgb(status_color(status)))
}

fn change_color(change: crate::model::Change) -> u32 {
    match change {
        crate::model::Change::Modified => color::WORKING,
        crate::model::Change::Added => color::DONE,
        crate::model::Change::Deleted | crate::model::Change::Conflicted => color::BLOCKED,
    }
}

fn change_mark(change: crate::model::Change) -> &'static str {
    match change {
        crate::model::Change::Modified => "M",
        crate::model::Change::Added => "A",
        crate::model::Change::Deleted => "D",
        crate::model::Change::Conflicted => "!",
    }
}

fn image_format(path: &str) -> gpui::ImageFormat {
    match path
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => gpui::ImageFormat::Jpeg,
        Some("gif") => gpui::ImageFormat::Gif,
        Some("webp") => gpui::ImageFormat::Webp,
        Some("svg") => gpui::ImageFormat::Svg,
        Some("bmp") => gpui::ImageFormat::Bmp,
        Some("ico") => gpui::ImageFormat::Ico,
        _ => gpui::ImageFormat::Png,
    }
}

/// The language the editor highlights a file as.
fn language_for(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "rs" => "rust",
        "toml" => "toml",
        "json" | "jsonc" => "json",
        "md" | "markdown" => "markdown",
        "yaml" | "yml" => "yaml",
        "sh" | "bash" | "zsh" => "bash",
        "py" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" | "mts" => "typescript",
        "go" => "go",
        _ => "text",
    }
}

/// What the window does once it knows the current space's files.
#[derive(Clone, Debug, Default)]
pub struct Startup {
    pub layer: Layer,
    /// Files to open, absolute or relative to the space's root.
    pub open: Vec<String>,
    pub search: Option<String>,
    /// A file whose changes against `HEAD` to show.
    pub diff: Option<String>,
    /// Local files and folders to send into the space's root, as a drop
    /// would.
    pub upload: Vec<std::path::PathBuf>,
    /// With `search`, previews replacing its matches with this text.
    pub replace: Option<String>,
}

/// Matches drawn at once. Why a cap: every match is a row of the window,
/// and a broad query can return the server's limit of 10,000.
const SHOWN_MATCHES: usize = 500;

/// What a request in flight was for.
enum Pending {
    List,
    /// A file read for the space it was opened from.
    Read(Option<String>),
    /// A background reread of an open document.
    Poll,
    Save {
        path: String,
        text: String,
    },
    Search(u64),
    Operate,
    /// Git state for the root it names.
    GitStatus(String),
    Diff(String),
    Bytes(String),
    /// A file read for the replacement following search `generation`.
    ReplaceRead(u64),
    /// A replacement written; `originals` undo it, empty when it was an undo.
    ReplaceApply {
        originals: Vec<FileChange>,
    },
    /// A dragged split ratio; the next one waits for it.
    SplitRatio,
    /// Selected text to put on the clipboard.
    CopySelection,
    UploadBegin(Box<crate::upload::Plan>),
    UploadWrite,
    UploadFinish,
    Ignore,
}

/// How long a first Ctrl+Shift+X waits for the second that closes the pane.
const CLOSE_CONFIRM: std::time::Duration = std::time::Duration::from_secs(2);

/// How long an endpoint request may go unanswered before the next one goes.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// How often open documents, the tree and its Git state are read again, so
/// an agent's edit shows without asking.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// An inline prompt in the files layer.
#[derive(Clone, Debug)]
enum Prompt {
    NewFile(String),
    NewFolder(String),
    Rename(String),
    /// A terminal tab's new name: its id and current name.
    RenameTab(String, String),
    /// A space's new name: its id and current name.
    RenameSpace(String, String),
}

pub struct HerdrApp {
    target: Target,
    session: String,
    model: Model,
    connection: Option<Connection>,
    methods: Vec<String>,
    pending: HashMap<String, Pending>,
    queue: requests::RequestQueue,
    next_request: u64,
    terminal: Entity<TerminalPane>,
    editors: HashMap<String, Entity<EditorState>>,
    images: HashMap<String, Arc<gpui::Image>>,
    search_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    palette_input: Entity<InputState>,
    /// The palette's highlighted entry while it is open.
    palette: Option<usize>,
    prompt: Option<Prompt>,
    prompt_input: Entity<InputState>,
    space_picker: bool,
    preview: bool,
    close_guard: crate::model::CloseGuard,
    /// The drop being sent, one write at a time.
    upload: Option<crate::upload::Upload>,
    /// How the upload publishes names already in its folder, once chosen.
    upload_collision: Option<PaneUploadCollision>,
    /// A root Git refused, not asked again until the files are listed anew.
    not_git: Option<String>,
    /// Previews a replacement once the running search answers.
    preview_after_search: bool,
    /// The split ratio to send once the one in flight is answered.
    split_next: Option<(Vec<bool>, f32)>,
    startup: Option<Startup>,
    focus: FocusHandle,
    rail_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl HerdrApp {
    pub fn new(
        target: Target,
        session: String,
        font: Font,
        font_size: Pixels,
        startup: Startup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal = cx.new(|cx| TerminalPane::new(font, font_size, cx));
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search in files"));
        let prompt_input = cx.new(|cx| InputState::new(window, cx));
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder("Replace with"));
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Type a command, agent or space"));
        let mut subscriptions = vec![cx.subscribe_in(&terminal, window, Self::on_terminal)];
        subscriptions.push(cx.subscribe_in(
            &palette_input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.run_palette(window, cx),
                InputEvent::Change => {
                    if this.palette.is_some() {
                        this.palette = Some(0);
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    this.palette = None;
                    cx.notify();
                }
                _ => {}
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.run_search(cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &prompt_input,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let value = input.read(cx).value().to_string();
                    this.finish_prompt(value, window, cx);
                }
                InputEvent::Blur => {
                    this.prompt = None;
                    cx.notify();
                }
                _ => {}
            },
        ));
        let mut app = Self {
            target,
            session,
            model: Model::default(),
            connection: None,
            methods: Vec::new(),
            pending: HashMap::new(),
            queue: requests::RequestQueue::default(),
            next_request: 0,
            terminal,
            editors: HashMap::new(),
            images: HashMap::new(),
            search_input,
            replace_input,
            palette_input: palette_input.clone(),
            palette: None,
            prompt: None,
            prompt_input,
            space_picker: false,
            preview: false,
            close_guard: Default::default(),
            upload: None,
            upload_collision: None,
            not_git: None,
            preview_after_search: false,
            split_next: None,
            startup: None,
            focus: cx.focus_handle(),
            rail_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        app.model.layer = startup.layer;
        app.startup = Some(startup);
        app.model.status = format!("connecting to {}…", app.target.label());
        app.connect(window, cx);
        app.start_polling(window, cx);
        app
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sender, receiver) = smol::channel::unbounded::<Event>();
        let target = self.target.clone();
        let session = self.session.clone();
        let (cols, rows) = self.terminal.read(cx).grid().unwrap_or((100, 30));
        let cell_px = self.terminal.read(cx).cell_px();
        let opening = cx.background_spawn(async move {
            Connection::open(
                &target,
                &session,
                ClientSurfaceSize { cols, rows },
                cell_px,
                move |event| sender.send_blocking(event).is_ok(),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            match opening.await {
                Ok(connection) => {
                    log::info!("connection opened");
                    let _ = this.update(cx, |this, cx| {
                        this.connection = Some(connection);
                        this.model.status = format!("connected to {}", this.target.label());
                        this.send_resize(cx);
                        cx.notify();
                    });
                }
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.model.status = format!("could not connect: {error}");
                        cx.notify();
                    });
                    return;
                }
            }
            while let Ok(event) = receiver.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_event(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn send(&mut self, message: ClientMessage) {
        if let Some(connection) = self.connection.as_mut() {
            if let Err(error) = connection.send(&message) {
                self.model.status = format!("send failed: {error}");
                self.connection = None;
            }
        }
    }

    fn request(&mut self, method: Method, pending: Pending) {
        let Some(boot_id) = self.model.snapshot.as_ref().map(|s| s.boot_id.clone()) else {
            return;
        };
        let _ = boot_id;
        self.next_request += 1;
        let id = format!("gpui-{}", self.next_request);
        self.pending.insert(id.clone(), pending);
        self.queue.push(id, method);
        self.pump();
    }

    /// Sends the next queued request when the lane is free.
    fn pump(&mut self) {
        let Some(boot_id) = self.model.snapshot.as_ref().map(|s| s.boot_id.clone()) else {
            return;
        };
        if let Some((id, method)) = self.queue.next(std::time::Instant::now()) {
            self.send(request_message(&boot_id, &id, method));
        }
    }

    fn supports(&self, method: &str) -> bool {
        self.methods.is_empty() || self.methods.iter().any(|m| m == method)
    }

    fn send_resize(&mut self, cx: &mut Context<Self>) {
        let terminal = self.terminal.read(cx);
        let Some((cols, rows)) = terminal.grid() else {
            return;
        };
        let (width, height) = terminal.cell_px();
        self.send(ClientMessage::ClientShellResize {
            cell_width_px: width,
            cell_height_px: height,
            surface_size: ClientSurfaceSize { cols, rows },
            pixel_mouse: false,
        });
    }

    fn on_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        log::debug!(
            "event {}",
            format!("{event:?}").chars().take(60).collect::<String>()
        );
        match event {
            Event::Connected { methods } => self.methods = methods,
            Event::Snapshot(snapshot) => {
                if let Some(workspace) = self.model.apply_snapshot(*snapshot) {
                    self.list(workspace, None);
                }
            }
            Event::Surface(surface) => {
                let surface = Arc::new(*surface);
                self.model.surface = Some((*surface).clone());
                self.terminal
                    .update(cx, |terminal, cx| terminal.set_surface(surface, cx));
            }
            Event::Response { request_id, result } => {
                self.queue.finish(&request_id);
                if let Some(pending) = self.pending.remove(&request_id) {
                    self.on_response(pending, *result, window, cx);
                }
                self.pump();
            }
            Event::Notice(notice) => self.model.status = notice,
            Event::Resync(reason) => {
                log::debug!("surface resync: {reason}");
                self.send_resize(cx);
            }
            Event::Closed(reason) => {
                self.queue.clear();
                self.pending.clear();
                self.upload = None;
                self.upload_collision = None;
                self.model.status = reason;
                self.connection = None;
            }
        }
        cx.notify();
    }

    fn on_response(
        &mut self,
        pending: Pending,
        result: Result<ResponseResult, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                // Why quiet: a folder outside Git is ordinary, and the
                // reread every two seconds would cover every other message.
                if let Pending::GitStatus(root) = pending {
                    self.not_git = Some(root);
                    return;
                }
                if let Pending::SplitRatio = pending {
                    self.model.status = error;
                    self.send_split_ratio();
                    return;
                }
                if let Pending::ReplaceRead(generation) = pending {
                    if let Some(plan) = self
                        .model
                        .replace
                        .as_mut()
                        .filter(|plan| plan.generation == generation)
                    {
                        plan.error = Some(error);
                    }
                    return;
                }
                if matches!(
                    pending,
                    Pending::UploadBegin(_) | Pending::UploadWrite | Pending::UploadFinish
                ) {
                    self.cancel_upload(format!("upload failed: {error}"));
                    return;
                }
                if let Pending::Save { path, .. } = &pending {
                    if let Some(document) = self.model.document_mut(path) {
                        document.conflict = true;
                    }
                    self.model.status = format!("not saved: {error}");
                } else {
                    self.model.status = error;
                }
                return;
            }
        };
        match pending {
            Pending::List => {
                if let Some((root, path, entries)) = requests::listing(result) {
                    let first = self.model.files.root.is_none();
                    self.model.files.apply_listing(&root, &path, entries);
                    if first {
                        self.request_git_status();
                    }
                    self.run_startup(&root, window, cx);
                }
            }
            Pending::Read(workspace) => {
                if let Some((path, Some(text), revision)) = requests::document(result) {
                    self.model
                        .apply_document(path.clone(), text, revision, workspace);
                    self.sync_editor(&path, window, cx);
                }
            }
            Pending::Poll => {
                if let Some((path, Some(text), revision)) = requests::document(result) {
                    self.model
                        .apply_document(path.clone(), text, revision, None);
                    self.sync_editor(&path, window, cx);
                }
            }
            Pending::Save { path, text } => match requests::saved_revision(&path, result) {
                Ok(revision) => {
                    if let Some(document) = self.model.document_mut(&path) {
                        document.apply_saved(text, revision);
                    }
                    self.model.status = format!("saved {}", self.shown_path(&path));
                    self.request_git_status();
                }
                Err(error) => {
                    if let Some(document) = self.model.document_mut(&path) {
                        document.conflict = true;
                    }
                    self.model.status = format!("not saved: {error}");
                }
            },
            Pending::GitStatus(_) => {
                if let ResponseResult::FilesGitStatus { entries, .. } = result {
                    self.model
                        .files
                        .apply_git(entries.into_iter().map(|entry| (entry.path, entry.code)));
                }
            }
            Pending::Diff(path) => {
                if let ResponseResult::FileDiff {
                    diff, truncated, ..
                } = result
                {
                    self.model.diffs.insert(
                        path,
                        crate::model::DiffView {
                            text: diff,
                            truncated,
                        },
                    );
                }
            }
            Pending::Bytes(path) => {
                if let ResponseResult::FileBytes { data, .. } = result {
                    use base64::Engine as _;
                    match base64::engine::general_purpose::STANDARD.decode(data) {
                        Ok(bytes) => {
                            let format = image_format(&path);
                            self.images
                                .insert(path, Arc::new(gpui::Image::from_bytes(format, bytes)));
                        }
                        Err(error) => self.model.status = format!("bad image data: {error}"),
                    }
                }
            }
            Pending::Search(generation) => {
                if generation == self.model.search.generation {
                    if let ResponseResult::FileSearch {
                        matches, truncated, ..
                    } = result
                    {
                        self.model.search.matches = matches;
                        self.model.search.truncated = truncated;
                        self.model.search.searching = false;
                        if std::mem::take(&mut self.preview_after_search) {
                            self.preview_replace(cx);
                        }
                    }
                }
            }
            Pending::Operate => {
                if let ResponseResult::FilesChanged { outcomes } = result {
                    if let Some(error) = outcomes.iter().find_map(|o| o.error.clone()) {
                        self.model.status = error;
                    }
                }
                self.refresh_files();
            }
            Pending::UploadBegin(plan) => {
                if let ResponseResult::PaneUploadStarted(started) = result {
                    let upload = crate::upload::Upload::new(
                        *plan,
                        started.upload_id,
                        started.destination,
                        started.conflicts,
                        started.chunk_bytes,
                    );
                    if upload.conflicts.is_empty() {
                        self.upload_collision = Some(PaneUploadCollision::Fail);
                    } else {
                        self.model.status = format!(
                            "{} already in {}",
                            upload.conflicts.join(", "),
                            self.shown_path(&upload.destination)
                        );
                    }
                    self.upload = Some(upload);
                    self.continue_upload();
                }
            }
            Pending::UploadWrite => self.continue_upload(),
            Pending::SplitRatio => self.send_split_ratio(),
            Pending::CopySelection => {
                if let ResponseResult::PaneSelection { text, .. } = result {
                    let count = text.chars().count();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.model.status = format!("copied {count} characters");
                }
            }
            Pending::ReplaceRead(generation) => self.apply_replace_read(generation, result),
            Pending::ReplaceApply { originals } => {
                if let ResponseResult::FilesChanged { outcomes } = result {
                    let failed = outcomes.iter().find_map(|outcome| outcome.error.clone());
                    let written: Vec<_> = outcomes
                        .into_iter()
                        .filter(|outcome| outcome.error.is_none())
                        .map(|outcome| (outcome.path, outcome.revision))
                        .collect();
                    let undo = originals.is_empty();
                    self.model.replace_undo = crate::model::undo_changes(&originals, &written);
                    self.model.status = match failed {
                        Some(error) => format!("replaced in {} files; {error}", written.len()),
                        None if undo => format!("restored {} files", written.len()),
                        None => format!("replaced in {} files", written.len()),
                    };
                }
                self.run_search(cx);
            }
            Pending::UploadFinish => {
                let upload = self.upload.take();
                self.upload_collision = None;
                if let ResponseResult::PaneUploadFinished(finished) = result {
                    let mut status = format!(
                        "uploaded {} to {}",
                        finished.paths.len(),
                        self.shown_path(&finished.destination)
                    );
                    if let Some(warning) = finished.warnings.first() {
                        status.push_str(&format!(" ({warning})"));
                    }
                    self.model.status = status;
                } else if let Some(upload) = upload {
                    self.model.status = format!("uploaded to {}", upload.destination);
                }
                self.refresh_files();
            }
            Pending::Ignore => {}
        }
    }

    fn open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = Some(0);
        self.palette_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn palette_matches(&self, cx: &App) -> Vec<crate::model::PaletteEntry> {
        let entries = crate::model::palette_entries(self.model.snapshot.as_ref());
        let query = self.palette_input.read(cx).value().to_string();
        crate::model::palette_filter(&query, &entries)
            .into_iter()
            .cloned()
            .collect()
    }

    fn run_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.palette.take() else {
            return;
        };
        let matches = self.palette_matches(cx);
        let Some(entry) = matches.get(index.min(matches.len().saturating_sub(1))) else {
            cx.notify();
            return;
        };
        self.terminal.update(cx, |terminal, cx| {
            terminal.focus_handle(cx).focus(window, cx)
        });
        self.run_command(entry.command.clone(), window, cx);
    }

    /// Does what a palette entry names, as its key or button would.
    fn run_command(
        &mut self,
        command: crate::model::PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::model::PaletteCommand as C;
        let focused_tab = self.model.snapshot.as_ref().and_then(|snapshot| {
            let tab_id = snapshot.focused_tab_id.clone()?;
            let label = snapshot
                .tabs
                .iter()
                .find(|tab| tab.tab_id == tab_id)
                .map(|tab| tab.label.clone())?;
            Some((tab_id, label))
        });
        let focused_space = self.model.snapshot.as_ref().and_then(|snapshot| {
            let workspace_id = snapshot.focused_workspace_id.clone()?;
            let label = snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == workspace_id)
                .map(|workspace| workspace.label.clone())?;
            Some((workspace_id, label))
        });
        match command {
            C::ToggleLayer => self.toggle_layer(&ToggleLayer, window, cx),
            C::Search => self.focus_search(&FocusSearch, window, cx),
            C::Refresh => self.refresh(&RefreshFiles, window, cx),
            C::NewTab => self.new_tab(&NewTab, window, cx),
            C::SplitRight => self.split_right(&SplitRight, window, cx),
            C::SplitDown => self.split_down(&SplitDown, window, cx),
            C::ClosePane => self.close_pane(&ClosePane, window, cx),
            C::NewSpace => self.new_space(&NewSpace, window, cx),
            C::ShowDiff => self.toggle_diff(&ShowDiff, window, cx),
            C::Save => self.save(&SaveFile, window, cx),
            C::CloseDocument => self.close_tab(&CloseTab, window, cx),
            C::OpenInEditor => {
                let path = match self.model.main_tab() {
                    MainTab::Document(path) => Some(path),
                    _ => self.model.files.selected.clone(),
                };
                match path {
                    Some(path) => self.open_in_editor(&path, None, cx),
                    None => self.model.status = "select a file to open".into(),
                }
            }
            C::CopySelection => match self.terminal.read(cx).selection_params() {
                Some(params) => {
                    self.request(Method::PaneSelectionRead(params), Pending::CopySelection)
                }
                None => self.model.status = "select terminal text first".into(),
            },
            C::RenameTab => {
                if let Some((tab_id, label)) = focused_tab {
                    self.start_prompt(Prompt::RenameTab(tab_id, label), window, cx);
                }
            }
            C::CloseTab => {
                if let Some((tab_id, _)) = focused_tab {
                    // Why one step: choosing the entry already confirms.
                    self.close_guard.press(
                        &format!("tab:{tab_id}"),
                        std::time::Instant::now(),
                        CLOSE_CONFIRM,
                    );
                    self.close_terminal_tab(&tab_id, cx);
                }
            }
            C::RenameSpace => {
                if let Some((workspace_id, label)) = focused_space {
                    self.start_prompt(Prompt::RenameSpace(workspace_id, label), window, cx);
                }
            }
            C::CloseSpace => {
                if let Some((workspace_id, _)) = focused_space {
                    self.close_space(&workspace_id, cx);
                }
            }
            C::FocusSpace(workspace_id) => {
                self.request(requests::focus_workspace(&workspace_id), Pending::Ignore)
            }
            C::FocusAgent(pane_id) => {
                self.model.main = Some(MainTab::Terminals);
                self.request(requests::focus_pane(&pane_id), Pending::Ignore);
            }
        }
        cx.notify();
    }

    fn palette_key(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.palette else {
            return;
        };
        let count = self.palette_matches(cx).len();
        match event.keystroke.key.as_str() {
            "down" => self.palette = Some((index + 1).min(count.saturating_sub(1))),
            "up" => self.palette = Some(index.saturating_sub(1)),
            "escape" => self.palette = None,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The palette over the window's top while it is open.
    fn render_palette(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let selected = self.palette?;
        let matches = self.palette_matches(cx);
        Some(
            div()
                .absolute()
                .top(px(48.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(560.))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(color::PANEL))
                        .border_1()
                        .border_color(rgb(color::BORDER))
                        .capture_key_down(cx.listener(Self::palette_key))
                        .child(Input::new(&self.palette_input))
                        .children(matches.into_iter().take(14).enumerate().map(
                            |(index, entry)| {
                                div()
                                    .id(("palette", index))
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .gap_3()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_sm()
                                    .when(index == selected, |this| this.bg(rgb(color::SELECTED)))
                                    .hover(|this| this.bg(rgb(color::HOVER)))
                                    .child(div().text_color(rgb(color::TEXT)).child(entry.label))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(color::MUTED))
                                            .child(entry.hint),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.palette = Some(index);
                                        this.run_palette(window, cx);
                                    }))
                            },
                        )),
                ),
        )
    }

    /// Opens `path` in `$EDITOR` in the space's pane, at `line` when given,
    /// and shows the terminals so the editor is in view.
    fn open_in_editor(&mut self, path: &str, line: Option<usize>, cx: &mut Context<Self>) {
        let method =
            self.model
                .files
                .workspace_id
                .as_deref()
                .and_then(|workspace| {
                    self.model.snapshot.as_ref().and_then(|snapshot| {
                        requests::open_in_editor(snapshot, workspace, path, line)
                    })
                });
        let Some(method) = method else {
            self.model.status = "no pane to open the editor in".into();
            return;
        };
        self.model.main = Some(MainTab::Terminals);
        self.request(method, Pending::Ignore);
        cx.notify();
    }

    /// Reads every file the search matched, to show what replacing its
    /// matches changes before anything is written.
    fn preview_replace(&mut self, cx: &mut Context<Self>) {
        let paths = match self.model.search.replace_paths() {
            Ok(paths) => paths,
            Err(error) => {
                self.model.status = error;
                return;
            }
        };
        let generation = self.model.search.generation;
        self.model.replace = Some(crate::model::ReplacePlan {
            replacement: self.replace_input.read(cx).value().to_string(),
            waiting: paths.iter().cloned().collect(),
            generation,
            ..Default::default()
        });
        for path in paths {
            self.request(
                Method::FileRead(FileReadParams {
                    path,
                    revision: None,
                }),
                Pending::ReplaceRead(generation),
            );
        }
    }

    fn apply_replace_read(&mut self, generation: u64, result: ResponseResult) {
        let Some((path, Some(text), revision)) = requests::document(result) else {
            return;
        };
        let Some(plan) = self
            .model
            .replace
            .as_mut()
            .filter(|plan| plan.generation == generation)
        else {
            return;
        };
        plan.waiting.remove(&path);
        match self
            .model
            .search
            .plan_file(&plan.replacement, &path, &revision, &text)
        {
            Ok(Some(file)) => plan.files.push(file),
            Ok(None) => {}
            Err(error) => plan.error = Some(error),
        }
    }

    /// Writes the previewed replacement in one `files.replace`, which
    /// refuses each file changed since it was read.
    fn apply_replace(&mut self) {
        let Some(plan) = self.model.replace.take() else {
            return;
        };
        if !plan.ready() || plan.files.is_empty() {
            self.model.status = "nothing to replace".into();
            return;
        }
        let (originals, changes) = plan
            .files
            .into_iter()
            .map(|file| (file.before, file.after))
            .unzip();
        self.request(
            Method::FilesReplace(FilesReplaceParams { changes }),
            Pending::ReplaceApply { originals },
        );
    }

    fn undo_replace(&mut self) {
        let changes = std::mem::take(&mut self.model.replace_undo);
        if changes.is_empty() {
            return;
        }
        self.request(
            Method::FilesReplace(FilesReplaceParams { changes }),
            Pending::ReplaceApply {
                originals: Vec::new(),
            },
        );
    }

    /// Sends files dropped on the files layer into `destination`, through
    /// the space's pane when its files are not on the server's host.
    fn start_upload(&mut self, paths: &[std::path::PathBuf], destination: String) {
        if self.upload.is_some() {
            self.model.status = "an upload is still running".into();
            return;
        }
        if !self.supports("pane.upload.begin") {
            self.model.status = "this server cannot receive files".into();
            return;
        }
        let plan = match crate::upload::plan(paths) {
            Ok(plan) => plan,
            Err(error) => {
                self.model.status = format!("cannot upload: {error}");
                return;
            }
        };
        let pane_id = self
            .model
            .files
            .workspace_id
            .as_deref()
            .and_then(|workspace| {
                self.model
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| requests::off_host_pane(snapshot, workspace))
            });
        self.model.status = format!(
            "uploading {} to {}",
            plan.names.join(", "),
            self.shown_path(&destination)
        );
        let begin = plan.begin(pane_id, destination);
        self.request(
            Method::PaneUploadBegin(begin),
            Pending::UploadBegin(Box::new(plan)),
        );
    }

    /// Sends the next write, or publishes once every write is sent. Waits
    /// while names already in the folder have no answer yet.
    fn continue_upload(&mut self) {
        let Some(collision) = self.upload_collision else {
            return;
        };
        let Some(upload) = self.upload.as_mut() else {
            return;
        };
        match upload.next_write() {
            Ok(Some(write)) => {
                if upload.total_bytes() > 0 {
                    self.model.status = format!(
                        "uploading {}%",
                        upload.sent_bytes * 100 / upload.total_bytes()
                    );
                }
                self.request(Method::PaneUploadWrite(write), Pending::UploadWrite);
            }
            Ok(None) => {
                let finish = PaneUploadFinishParams {
                    upload_id: upload.id.clone(),
                    collision,
                };
                self.request(Method::PaneUploadFinish(finish), Pending::UploadFinish);
            }
            Err(error) => self.cancel_upload(format!("upload stopped: {error}")),
        }
    }

    /// Answers the question about names already in the folder.
    fn choose_upload_collision(&mut self, collision: Option<PaneUploadCollision>) {
        match collision {
            Some(collision) => {
                self.upload_collision = Some(collision);
                self.continue_upload();
            }
            None => self.cancel_upload("upload cancelled".into()),
        }
    }

    /// Drops the running upload, telling the server so it removes what it
    /// staged.
    fn cancel_upload(&mut self, status: String) {
        self.upload_collision = None;
        if let Some(upload) = self.upload.take() {
            self.request(
                Method::PaneUploadCancel(PaneUploadCancelParams {
                    upload_id: upload.id,
                }),
                Pending::Ignore,
            );
        }
        self.model.status = status;
    }

    /// Creates the editor of a newly read document, or follows the disk in
    /// an unedited one.
    fn sync_editor(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.model.document(path) else {
            return;
        };
        let text = document.text.clone();
        if let Some(editor) = self.editors.get(path) {
            if editor.read(cx).value().as_ref() != text {
                editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
            }
            return;
        }
        let language = language_for(path);
        let editor = cx.new(|cx| {
            // Why no soft wrap: code reads by its lines, and a wrapped line
            // would no longer match the line numbers agents and tools report.
            let mut state = EditorState::new(window, cx)
                .language(language)
                .soft_wrap(false);
            state.set_value(text, window, cx);
            state
        });
        let watched = path.to_owned();
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this, editor, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    let value = editor.read(cx).value().to_string();
                    if let Some(document) = this.model.document_mut(&watched) {
                        document.text = value;
                    }
                    cx.notify();
                }
            },
        );
        self._subscriptions.push(subscription);
        self.editors.insert(path.to_owned(), editor);
    }

    /// Opens the files and runs the search the command line asked for, once
    /// the root they are relative to is known.
    fn run_startup(&mut self, root: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(startup) = self.startup.take() else {
            return;
        };
        for path in startup.open {
            let path = if path.starts_with('/') {
                path
            } else {
                join_path(root, path.trim_start_matches("./"))
            };
            self.open_file(path, cx);
        }
        if let Some(path) = startup.diff {
            let path = if path.starts_with('/') {
                path
            } else {
                join_path(root, path.trim_start_matches("./"))
            };
            self.open_file(path.clone(), cx);
            self.show_diff(path, cx);
        }
        if !startup.upload.is_empty() {
            self.start_upload(&startup.upload, root.to_owned());
        }
        if let Some(query) = startup.search {
            self.search_input
                .update(cx, |input, cx| input.set_value(query, window, cx));
            if let Some(replacement) = startup.replace {
                self.replace_input
                    .update(cx, |input, cx| input.set_value(replacement, window, cx));
                self.preview_after_search = true;
            }
            self.run_search(cx);
        }
    }

    /// Arrow keys and Enter on the sidebar, so it works without a mouse.
    fn rail_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        match self.model.layer {
            Layer::Files => match key {
                "down" => self.model.files.step(1),
                "up" => self.model.files.step(-1),
                "left" => self.model.files.collapse_or_parent(),
                "right" | "enter" => {
                    let Some(row) = self.model.files.selected_row() else {
                        return;
                    };
                    if row.directory {
                        if key == "right" && row.expanded {
                            self.model.files.step(1);
                        } else if let Some(listing) = self.model.files.toggle(&row.path) {
                            if let Some(workspace) = self.model.files.workspace_id.clone() {
                                self.list(workspace, Some(listing));
                            }
                        }
                    } else if key == "enter" {
                        self.open_file(row.path, cx);
                        if let Some(editor) = self
                            .editors
                            .get(&self.model.files.selected.clone().unwrap_or_default())
                        {
                            editor.update(cx, |editor, cx| editor.focus(window, cx));
                        }
                    }
                }
                _ => return,
            },
            Layer::Spaces => {
                let Some(snapshot) = self.model.snapshot.as_ref() else {
                    return;
                };
                let rows = space_rows(snapshot);
                let spaces = rows
                    .iter()
                    .filter_map(|row| match row {
                        SpaceRow::Space { workspace_id, .. } => Some(workspace_id.clone()),
                        SpaceRow::Agent { .. } | SpaceRow::View { .. } => None,
                    })
                    .collect::<Vec<_>>();
                let current = snapshot
                    .focused_workspace_id
                    .as_ref()
                    .and_then(|id| spaces.iter().position(|space| space == id))
                    .unwrap_or(0);
                let next = match key {
                    "down" => (current + 1).min(spaces.len().saturating_sub(1)),
                    "up" => current.saturating_sub(1),
                    "enter" | "right" => {
                        self.model.layer = Layer::Files;
                        cx.notify();
                        return;
                    }
                    _ => return,
                };
                if let Some(workspace) = spaces.get(next).filter(|_| next != current) {
                    self.request(requests::focus_workspace(workspace), Pending::Ignore);
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn list(&mut self, workspace: String, path: Option<String>) {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return;
        };
        let method = requests::list_directory(snapshot, &workspace, path);
        self.request(method, Pending::List);
    }

    fn refresh_files(&mut self) {
        let Some(workspace) = self.model.files.workspace_id.clone() else {
            return;
        };
        let directories = self.model.files.visible_directories();
        if directories.is_empty() {
            self.list(workspace, None);
            return;
        }
        for directory in directories {
            self.list(workspace.clone(), Some(directory));
        }
    }

    fn open_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.model.files.selected = Some(path.clone());
        if crate::model::is_image(&path) {
            self.model.main = Some(MainTab::Document(path.clone()));
            if !self.images.contains_key(&path) {
                if self.supports("file.read_bytes") && !current_space_off_host(&self.model) {
                    self.request(requests::read_bytes(&path), Pending::Bytes(path.clone()));
                } else {
                    self.model.status = "images of this space cannot be shown here".into();
                }
            }
            if self.model.document(&path).is_none() {
                self.model.documents.push(crate::model::Document::new(
                    path,
                    String::new(),
                    String::new(),
                ));
            }
            cx.notify();
            return;
        }
        if self.model.open_document(&path) {
            let (Some(snapshot), Some(workspace)) = (
                self.model.snapshot.as_ref(),
                self.model.files.workspace_id.clone(),
            ) else {
                return;
            };
            let method = requests::read_file(snapshot, &workspace, &path, None);
            self.request(method, Pending::Read(Some(workspace)));
        }
        cx.notify();
    }

    fn save(&mut self, _: &SaveFile, _window: &mut Window, cx: &mut Context<Self>) {
        let MainTab::Document(path) = self.model.main_tab() else {
            return;
        };
        let Some(document) = self.model.document(&path) else {
            return;
        };
        // The space the file came from, not the one shown now.
        let Some(workspace) = document
            .workspace_id
            .clone()
            .or_else(|| self.model.files.workspace_id.clone())
        else {
            return;
        };
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return;
        };
        let off_host = requests::off_host_pane(snapshot, &workspace).is_some();
        let method_name = if off_host {
            "pane.file.write"
        } else {
            "files.replace"
        };
        if !self.supports(method_name) {
            self.model.status = "this server cannot save files of this space".into();
            cx.notify();
            return;
        }
        let method = requests::save_file(
            snapshot,
            &workspace,
            &path,
            &document.revision,
            &document.text,
        );
        let text = document.text.clone();
        self.request(method, Pending::Save { path, text });
        self.model.status = "saving…".into();
        cx.notify();
    }

    fn toggle_layer(&mut self, _: &ToggleLayer, _window: &mut Window, cx: &mut Context<Self>) {
        self.model.layer = match self.model.layer {
            Layer::Spaces => Layer::Files,
            Layer::Files => Layer::Spaces,
        };
        cx.notify();
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.model.layer = Layer::Files;
        self.search_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn close_tab(&mut self, _: &CloseTab, _window: &mut Window, cx: &mut Context<Self>) {
        match self.model.main_tab() {
            MainTab::Document(path) => {
                self.model.close_document(&path);
                self.editors.remove(&path);
            }
            MainTab::Search => self.model.main = None,
            MainTab::Diff(path) => {
                self.model.diffs.remove(&path);
                self.model.main = Some(MainTab::Document(path));
            }
            MainTab::Terminals => {}
        }
        cx.notify();
    }

    /// Reads open documents, the tree and its Git state again every
    /// `POLL_INTERVAL`, so edits made on disk by agents show by themselves.
    fn start_polling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        if self.connection.is_none() || self.model.snapshot.is_none() {
            return;
        }
        if let Some(lost) = self
            .queue
            .expire(std::time::Instant::now(), REQUEST_TIMEOUT)
        {
            self.pending.remove(&lost);
            self.pump();
        }
        // Why only on an idle lane: a slow off-host link would otherwise pile
        // up rereads behind the reader's own requests.
        if !self.queue.is_idle() {
            return;
        }
        if let Some(snapshot) = self.model.snapshot.as_ref() {
            let current = self.model.files.workspace_id.clone();
            let methods = self
                .model
                .documents_to_poll()
                .into_iter()
                .filter(|(path, ..)| !crate::model::is_image(path))
                .filter_map(|(path, revision, workspace)| {
                    let workspace = workspace.or_else(|| current.clone())?;
                    Some(requests::read_file(
                        snapshot,
                        &workspace,
                        &path,
                        Some(revision),
                    ))
                })
                .collect::<Vec<_>>();
            for method in methods {
                self.request(method, Pending::Poll);
            }
        }
        self.refresh_files();
        self.request_git_status();
        if let MainTab::Diff(path) = self.model.main_tab() {
            self.request(requests::diff(&path), Pending::Diff(path));
        }
        cx.notify();
    }

    fn request_git_status(&mut self) {
        if !self.supports("files.git_status") || current_space_off_host(&self.model) {
            return;
        }
        if self
            .pending
            .values()
            .any(|pending| matches!(pending, Pending::GitStatus(_)))
        {
            return;
        }
        if let Some(root) = self.model.files.root.clone() {
            if self.not_git.as_deref() == Some(root.as_str()) {
                return;
            }
            self.request(
                requests::git_status(&root),
                Pending::GitStatus(root.clone()),
            );
        }
    }

    fn show_diff(&mut self, path: String, cx: &mut Context<Self>) {
        self.request(requests::diff(&path), Pending::Diff(path.clone()));
        self.model.main = Some(MainTab::Diff(path));
        cx.notify();
    }

    fn focused_pane(&self) -> Option<String> {
        self.model.snapshot.as_ref()?.focused_pane_id.clone()
    }

    fn layout_request(&mut self, method: Option<Method>, cx: &mut Context<Self>) {
        if let Some(method) = method {
            self.model.main = Some(MainTab::Terminals);
            self.request(method, Pending::Ignore);
        }
        cx.notify();
    }

    fn new_tab(&mut self, _: &NewTab, _window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self
            .model
            .snapshot
            .as_ref()
            .and_then(|s| s.focused_workspace_id.clone());
        let method = workspace.as_deref().and_then(requests::new_tab);
        self.layout_request(method, cx);
    }

    fn split_right(&mut self, _: &SplitRight, _window: &mut Window, cx: &mut Context<Self>) {
        let method = self
            .focused_pane()
            .and_then(|pane| requests::split(&pane, false));
        self.layout_request(method, cx);
    }

    fn split_down(&mut self, _: &SplitDown, _window: &mut Window, cx: &mut Context<Self>) {
        let method = self
            .focused_pane()
            .and_then(|pane| requests::split(&pane, true));
        self.layout_request(method, cx);
    }

    /// Closes the focused pane on a second press within `CLOSE_CONFIRM`.
    /// Why asked twice: closing ends the pane's process, and the chord sits
    /// beside the copy and paste chords.
    fn close_pane(&mut self, _: &ClosePane, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        if self.confirm_close(
            &format!("pane:{pane}"),
            "press Ctrl+Shift+X again to close the pane",
        ) {
            self.layout_request(requests::close_pane(&pane), cx);
        }
        cx.notify();
    }

    /// Whether this press confirms closing `target`; the first press only
    /// says how to confirm.
    fn confirm_close(&mut self, target: &str, ask: &str) -> bool {
        let confirmed = self
            .close_guard
            .press(target, std::time::Instant::now(), CLOSE_CONFIRM);
        self.model.status = if confirmed {
            String::new()
        } else {
            ask.to_owned()
        };
        confirmed
    }

    fn close_terminal_tab(&mut self, tab_id: &str, cx: &mut Context<Self>) {
        if self.confirm_close(&format!("tab:{tab_id}"), "click × again to close the tab") {
            self.layout_request(requests::close_tab(tab_id), cx);
        }
        cx.notify();
    }

    fn close_space(&mut self, workspace_id: &str, cx: &mut Context<Self>) {
        if self.confirm_close(
            &format!("space:{workspace_id}"),
            "click × again to close the space and its terminals",
        ) {
            if let Some(method) = requests::close_space(workspace_id) {
                self.request(method, Pending::Ignore);
            }
        }
        cx.notify();
    }

    fn new_space(&mut self, _: &NewSpace, _window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.model.snapshot.as_ref().and_then(|snapshot| {
            let focused = snapshot.focused_workspace_id.as_deref()?;
            snapshot
                .workspaces
                .iter()
                .find(|w| w.workspace_id == focused)
                .map(|w| w.new_workspace_cwd.clone())
        });
        let method = cwd.as_deref().and_then(requests::new_space);
        self.layout_request(method, cx);
    }

    /// Switches the shown document between its text and its diff.
    fn toggle_diff(&mut self, _: &ShowDiff, _window: &mut Window, cx: &mut Context<Self>) {
        match self.model.main_tab() {
            MainTab::Document(path) => self.show_diff(path, cx),
            MainTab::Diff(path) => {
                self.model.main = Some(MainTab::Document(path));
                cx.notify();
            }
            _ => {}
        }
    }

    fn refresh(&mut self, _: &RefreshFiles, _window: &mut Window, cx: &mut Context<Self>) {
        self.not_git = None;
        self.refresh_files();
        cx.notify();
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        let Some(root) = self.model.files.root.clone() else {
            return;
        };
        if query.trim().is_empty() || current_space_off_host(&self.model) {
            return;
        }
        self.model.search.generation += 1;
        let generation = self.model.search.generation;
        self.model.search.query = query.clone();
        self.model.search.searching = true;
        self.model.search.matches.clear();
        self.model.main = Some(MainTab::Search);
        let method = requests::search(
            &root,
            &query,
            &format!("gpui-{}", std::process::id()),
            generation,
        );
        self.request(method, Pending::Search(generation));
        cx.notify();
    }

    fn start_prompt(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let initial = match &prompt {
            Prompt::Rename(path) => path.rsplit('/').next().unwrap_or_default().to_owned(),
            Prompt::RenameTab(_, label) | Prompt::RenameSpace(_, label) => label.clone(),
            _ => String::new(),
        };
        self.prompt = Some(prompt);
        self.prompt_input.update(cx, |input, cx| {
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn finish_prompt(&mut self, value: String, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        let name = value.trim();
        if name.is_empty() {
            cx.notify();
            return;
        }
        // Why labels may hold a slash: they name tabs and spaces, not files.
        match &prompt {
            Prompt::RenameTab(tab_id, _) => {
                if let Some(method) = requests::rename_tab(tab_id, name) {
                    self.request(method, Pending::Ignore);
                }
                cx.notify();
                return;
            }
            Prompt::RenameSpace(workspace_id, _) => {
                if let Some(method) = requests::rename_space(workspace_id, name) {
                    self.request(method, Pending::Ignore);
                }
                cx.notify();
                return;
            }
            _ if name.contains('/') => {
                cx.notify();
                return;
            }
            _ => {}
        }
        let method = match prompt {
            Prompt::RenameTab(..) | Prompt::RenameSpace(..) => return,
            Prompt::NewFile(directory) => requests::operate(
                FileOperation::CreateFile,
                vec![join_path(&directory, name)],
                None,
            ),
            Prompt::NewFolder(directory) => requests::operate(
                FileOperation::CreateDirectory,
                vec![join_path(&directory, name)],
                None,
            ),
            Prompt::Rename(path) => {
                let parent = path.rsplit_once('/').map_or("/", |(parent, _)| parent);
                let parent = if parent.is_empty() { "/" } else { parent };
                requests::operate(
                    FileOperation::Move,
                    vec![path.clone()],
                    Some(join_path(parent, name)),
                )
            }
        };
        self.request(method, Pending::Operate);
        cx.notify();
    }

    /// The folder new files go in: the selected folder, the selected file's
    /// folder, or the root.
    fn target_directory(&self) -> Option<String> {
        let rows = self.model.files.rows();
        if let Some(selected) = &self.model.files.selected {
            if let Some(row) = rows.iter().find(|row| &row.path == selected) {
                if row.directory {
                    return Some(row.path.clone());
                }
                return selected
                    .rsplit_once('/')
                    .map(|(parent, _)| parent.to_owned());
            }
        }
        self.model.files.root.clone()
    }

    fn on_terminal(
        &mut self,
        _terminal: &Entity<TerminalPane>,
        event: &TerminalEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::debug!("terminal event {event:?}");
        match event {
            TerminalEvent::Input(input) => {
                if let Some(pane_id) = self
                    .model
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.focused_pane_id.clone())
                {
                    self.send(ClientMessage::ClientShellPaneInput {
                        pane_id,
                        events: vec![input.clone()],
                    });
                }
            }
            TerminalEvent::PointerInput { column, row, event } => {
                let Some(pane) = self
                    .model
                    .surface
                    .as_ref()
                    .and_then(|surface| requests::pane_at(&surface.panes, *column, *row))
                    .filter(|pane| pane.mouse_reporting)
                    .cloned()
                else {
                    return;
                };
                if let ClientPaneInputEvent::Mouse {
                    kind, modifiers, ..
                } = event
                {
                    let local = mouse_event(
                        *kind,
                        column - pane.inner_rect.x,
                        row - pane.inner_rect.y,
                        *modifiers,
                    );
                    self.send(ClientMessage::ClientShellPaneInput {
                        pane_id: pane.pane_id,
                        events: vec![local],
                    });
                }
            }
            TerminalEvent::Pressed { column, row } => {
                let target = self
                    .model
                    .surface
                    .as_ref()
                    .and_then(|surface| requests::pane_at(&surface.panes, *column, *row))
                    .filter(|pane| !pane.focused)
                    .map(|pane| pane.pane_id.clone());
                if let Some(pane_id) = target {
                    self.request(requests::focus_pane(&pane_id), Pending::Ignore);
                }
            }
            TerminalEvent::Wheel { column, row, up } => {
                let Some(pane) = self
                    .model
                    .surface
                    .as_ref()
                    .and_then(|surface| requests::pane_at(&surface.panes, *column, *row))
                    .cloned()
                else {
                    return;
                };
                match requests::wheel(&pane, *up) {
                    requests::Wheel::Forward => {
                        let kind = if *up {
                            ClientMouseKind::ScrollUp
                        } else {
                            ClientMouseKind::ScrollDown
                        };
                        self.send(ClientMessage::ClientShellPaneInput {
                            pane_id: pane.pane_id.clone(),
                            events: vec![mouse_event(
                                kind,
                                column.saturating_sub(pane.inner_rect.x),
                                row.saturating_sub(pane.inner_rect.y),
                                0,
                            )],
                        });
                    }
                    requests::Wheel::Scroll(method) => self.request(*method, Pending::Ignore),
                    requests::Wheel::Nothing => {}
                }
            }
            TerminalEvent::Resized => self.send_resize(cx),
            TerminalEvent::SplitRatio { path, ratio } => {
                self.split_next = Some((path.clone(), *ratio));
                self.send_split_ratio();
            }
            TerminalEvent::Copy(params) => {
                self.request(
                    Method::PaneSelectionRead(params.clone()),
                    Pending::CopySelection,
                );
            }
        }
    }

    /// Sends the latest dragged split ratio once the previous one is
    /// answered. Why not every step: a fast drag would queue dozens of
    /// layout changes behind each other.
    fn send_split_ratio(&mut self) {
        if self
            .pending
            .values()
            .any(|pending| matches!(pending, Pending::SplitRatio))
        {
            return;
        }
        let Some((path, ratio)) = self.split_next.take() else {
            return;
        };
        let tab_id = self
            .model
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.focused_tab_id.clone());
        self.request(
            Method::LayoutSetSplitRatio(LayoutSetSplitRatioParams {
                tab_id,
                pane_id: None,
                path,
                ratio,
            }),
            Pending::SplitRatio,
        );
    }
}

fn current_space_off_host(model: &Model) -> bool {
    model
        .snapshot
        .as_ref()
        .and_then(current_space)
        .is_some_and(|space| space.off_host)
}

impl Focusable for HerdrApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// --- rendering --------------------------------------------------------------

impl HerdrApp {
    fn render_layer_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = self.model.layer;
        let blocked = self.model.snapshot.as_ref().map_or(0, blocked_elsewhere);
        let segment = |id: &'static str, label: &'static str, active: bool| {
            div()
                .id(id)
                .flex_1()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap_1()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .text_color(rgb(if active { color::TEXT } else { color::MUTED }))
                .when(active, |this| this.bg(rgb(color::SELECTED)))
                .hover(|this| this.bg(rgb(color::HOVER)))
                .child(label)
        };
        div()
            .flex()
            .flex_row()
            .gap_1()
            .p_1()
            .mx_2()
            .mt_2()
            .rounded_lg()
            .bg(rgb(color::PANEL))
            .child(
                segment("layer-spaces", "Spaces", layer == Layer::Spaces)
                    .when(blocked > 0 && layer == Layer::Files, |this| {
                        this.child(
                            div()
                                .px_1()
                                .rounded_full()
                                .bg(rgb(color::BLOCKED))
                                .text_color(rgb(color::BG))
                                .text_xs()
                                .child(blocked.to_string()),
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.layer = Layer::Spaces;
                        cx.notify();
                    })),
            )
            .child(
                segment("layer-files", "Files", layer == Layer::Files).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.model.layer = Layer::Files;
                        cx.notify();
                    },
                )),
            )
    }

    fn render_spaces(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return div()
                .p_3()
                .text_color(rgb(color::MUTED))
                .child("waiting for the server…")
                .into_any_element();
        };
        let rows = space_rows(snapshot);
        div()
            .id("spaces")
            .flex()
            .flex_col()
            .gap_px()
            .px_2()
            .py_2()
            .overflow_y_scroll()
            .child(
                div()
                    .id("new-space")
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(color::MUTED))
                    .cursor_pointer()
                    .hover(|this| this.text_color(rgb(color::TEXT)))
                    .child("+ New space")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.new_space(&NewSpace, window, cx)),
                    ),
            )
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                match row {
                    SpaceRow::View { label } => div()
                        .id(("view", index))
                        .px_2()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(rgb(color::ACCENT))
                        .child(format!("agent view · {label}"))
                        .into_any_element(),
                    SpaceRow::Space {
                        workspace_id,
                        label,
                        detail,
                        status,
                        focused,
                    } => {
                        let rename_id = workspace_id.clone();
                        let rename_label = label.clone();
                        let close_id = workspace_id.clone();
                        let action = |id: (&'static str, usize), mark: &'static str| {
                            div()
                                .id(id)
                                .px_1()
                                .rounded_sm()
                                .text_xs()
                                .text_color(rgb(color::MUTED))
                                .invisible()
                                .group_hover("space-row", |this| this.visible())
                                .hover(|this| {
                                    this.text_color(rgb(color::TEXT)).bg(rgb(color::SELECTED))
                                })
                                .child(mark)
                        };
                        div()
                            .id(("space", index))
                            .group("space-row")
                            .flex()
                            .flex_col()
                            .px_2()
                            .py_1()
                            .mt_1()
                            .rounded_md()
                            .cursor_pointer()
                            .when(focused, |this| this.bg(rgb(color::SELECTED)))
                            .hover(|this| this.bg(rgb(color::HOVER)))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(dot(status))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .overflow_hidden()
                                            .flex_1()
                                            .text_color(rgb(color::TEXT))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(label),
                                    )
                                    .child(action(("rename-space", index), "✎").on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.start_prompt(
                                                Prompt::RenameSpace(
                                                    rename_id.clone(),
                                                    rename_label.clone(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        }),
                                    ))
                                    .child(action(("close-space", index), "×").on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.close_space(&close_id, cx);
                                        }),
                                    )),
                            )
                            .children(detail.map(|detail| {
                                div()
                                    .pl_4()
                                    .text_xs()
                                    .text_color(rgb(color::MUTED))
                                    .child(detail)
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.request(
                                    requests::focus_workspace(&workspace_id),
                                    Pending::Ignore,
                                );
                                cx.notify();
                            }))
                            .into_any_element()
                    }
                    SpaceRow::Agent {
                        pane_id,
                        label,
                        tab,
                        status,
                        focused,
                        ..
                    } => div()
                        .id(("agent", index))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .pl_6()
                        .pr_2()
                        .py_0p5()
                        .rounded_md()
                        .cursor_pointer()
                        .text_sm()
                        .when(focused, |this| this.bg(rgb(color::HOVER)))
                        .hover(|this| this.bg(rgb(color::HOVER)))
                        .child(dot(status))
                        .child(div().text_color(rgb(color::TEXT)).child(label))
                        .children(tab.map(|tab| {
                            div()
                                .text_color(rgb(color::MUTED))
                                .child(format!("· {tab}"))
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request(requests::focus_pane(&pane_id), Pending::Ignore);
                            cx.notify();
                        }))
                        .into_any_element(),
                }
            }))
            .into_any_element()
    }

    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = self.model.snapshot.as_ref() else {
            return div().into_any_element();
        };
        let space = current_space(snapshot);
        let chip = div()
            .id("current-space")
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .mx_2()
            .mt_2()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(color::SELECTED))
            .cursor_pointer()
            .children(space.as_ref().map(|space| dot(space.status)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .overflow_hidden()
                            .text_color(rgb(color::TEXT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(
                                space
                                    .as_ref()
                                    .map_or("no space".to_owned(), |space| space.label.clone()),
                            ),
                    )
                    .children(space.as_ref().and_then(|space| space.detail.clone()).map(
                        |detail| {
                            div()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .overflow_hidden()
                                .text_xs()
                                .text_color(rgb(color::MUTED))
                                .child(detail)
                        },
                    )),
            )
            .child(div().text_color(rgb(color::ACCENT)).child("▾"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.space_picker = !this.space_picker;
                cx.notify();
            }));
        let picker = self.space_picker.then(|| {
            div()
                .flex()
                .flex_col()
                .mx_2()
                .p_1()
                .rounded_md()
                .bg(rgb(color::PANEL))
                .border_1()
                .border_color(rgb(color::BORDER))
                .children(
                    snapshot
                        .workspaces
                        .iter()
                        .enumerate()
                        .map(|(index, workspace)| {
                            let id = workspace.workspace_id.clone();
                            div()
                                .id(("pick-space", index))
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|this| this.bg(rgb(color::HOVER)))
                                .child(dot(workspace.agent_status))
                                .child(
                                    div()
                                        .text_color(rgb(color::TEXT))
                                        .child(workspace.label.clone()),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.space_picker = false;
                                    this.request(requests::focus_workspace(&id), Pending::Ignore);
                                    cx.notify();
                                }))
                        }),
                )
        });
        let root = self
            .model
            .files
            .root
            .clone()
            .unwrap_or_else(|| "loading…".into());
        let toolbar_button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .text_color(rgb(color::MUTED))
                .cursor_pointer()
                .hover(|this| this.bg(rgb(color::HOVER)).text_color(rgb(color::TEXT)))
                .child(label)
        };
        let host_only = !space.as_ref().is_some_and(|space| space.off_host);
        let toolbar = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_1()
            .px_2()
            .child(
                toolbar_button("files-refresh", "Refresh").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.not_git = None;
                        this.refresh_files();
                        cx.notify();
                    },
                )),
            )
            .child(
                toolbar_button("files-editor", "Editor").on_click(cx.listener(|this, _, _, cx| {
                    let file = this.model.files.selected.clone().filter(|path| {
                        this.model
                            .files
                            .rows()
                            .iter()
                            .any(|row| &row.path == path && !row.directory)
                    });
                    match file {
                        Some(path) => this.open_in_editor(&path, None, cx),
                        None => {
                            this.model.status = "select a file to open".into();
                            cx.notify();
                        }
                    }
                })),
            )
            .when(host_only, |this| {
                this.child(
                    toolbar_button("files-new-file", "New file").on_click(cx.listener(
                        |this, _, window, cx| {
                            if let Some(directory) = this.target_directory() {
                                this.start_prompt(Prompt::NewFile(directory), window, cx);
                            }
                        },
                    )),
                )
                .child(
                    toolbar_button("files-new-folder", "New folder").on_click(cx.listener(
                        |this, _, window, cx| {
                            if let Some(directory) = this.target_directory() {
                                this.start_prompt(Prompt::NewFolder(directory), window, cx);
                            }
                        },
                    )),
                )
                .child(
                    toolbar_button("files-rename", "Rename").on_click(cx.listener(
                        |this, _, window, cx| {
                            if let Some(path) = this.model.files.selected.clone() {
                                this.start_prompt(Prompt::Rename(path), window, cx);
                            }
                        },
                    )),
                )
                .child(toolbar_button("files-trash", "Trash").on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(path) = this.model.files.selected.take() {
                            this.request(
                                requests::operate(FileOperation::Trash, vec![path], None),
                                Pending::Operate,
                            );
                            cx.notify();
                        }
                    },
                )))
            });
        let prompt = self.prompt.as_ref().and_then(|prompt| {
            let label = match prompt {
                Prompt::NewFile(_) => "New file name",
                Prompt::NewFolder(_) => "New folder name",
                Prompt::Rename(_) => "Rename to",
                Prompt::RenameTab(..) | Prompt::RenameSpace(..) => return None,
            };
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .child(div().text_xs().text_color(rgb(color::MUTED)).child(label))
                    .child(Input::new(&self.prompt_input).small()),
            )
        });
        let upload_choice = self
            .upload
            .as_ref()
            .filter(|_| self.upload_collision.is_none())
            .map(|upload| {
                let choice = |id: &'static str, label: &'static str, collision| {
                    toolbar_button(id, label).on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_upload_collision(collision);
                        cx.notify();
                    }))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(color::BLOCKED))
                            .child(format!("{} already here", upload.conflicts.join(", "))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_1()
                            .child(choice(
                                "upload-keep-both",
                                "Keep both",
                                Some(PaneUploadCollision::Rename),
                            ))
                            .child(choice(
                                "upload-replace",
                                "Replace",
                                Some(PaneUploadCollision::Replace),
                            ))
                            .child(choice("upload-cancel", "Cancel", None)),
                    )
            });
        let rows = self.model.files.rows();
        let selected = self.model.files.selected.clone();
        let tree = div()
            .id("files-tree")
            .flex()
            .flex_col()
            .flex_1()
            .px_2()
            .pb_2()
            .overflow_y_scroll()
            .children(rows.into_iter().enumerate().map(|(index, row)| {
                let path = row.path.clone();
                let drop_path = row.path.clone();
                let is_selected = selected.as_deref() == Some(row.path.as_str());
                let directory = row.directory;
                let change = self.model.files.row_change(&row);
                let icon = if directory {
                    if row.expanded {
                        "▾"
                    } else {
                        "▸"
                    }
                } else {
                    " "
                };
                div()
                    .id(("file", index))
                    .flex()
                    .flex_row()
                    .gap_1()
                    .pl(px(8. + row.depth as f32 * 14.))
                    .pr_2()
                    .py_px()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_sm()
                    .text_color(rgb(if row.ignored {
                        color::MUTED
                    } else {
                        color::TEXT
                    }))
                    .when(is_selected, |this| this.bg(rgb(color::SELECTED)))
                    .hover(|this| this.bg(rgb(color::HOVER)))
                    .child(div().w(px(10.)).text_color(rgb(color::MUTED)).child(icon))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .overflow_hidden()
                            .when_some(change.map(change_color), |this, color| {
                                this.text_color(rgb(color))
                            })
                            .child(row.name.clone()),
                    )
                    .when_some(change.filter(|_| !directory), |this, change| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(rgb(change_color(change)))
                                .child(change_mark(change)),
                        )
                    })
                    .when(directory, |this| {
                        this.drag_over::<ExternalPaths>(|style, _, _, _| {
                            style.bg(rgb(color::SELECTED))
                        })
                        .on_drop(cx.listener(
                            move |this, paths: &ExternalPaths, _, cx| {
                                this.start_upload(paths.paths(), drop_path.clone());
                                cx.notify();
                            },
                        ))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if directory {
                            this.model.files.selected = Some(path.clone());
                            if let Some(listing) = this.model.files.toggle(&path) {
                                if let Some(workspace) = this.model.files.workspace_id.clone() {
                                    this.list(workspace, Some(listing));
                                }
                            }
                            cx.notify();
                        } else {
                            this.open_file(path.clone(), cx);
                        }
                    }))
            }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .gap_2()
            .overflow_hidden()
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(color::HOVER)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(directory) = this.target_directory() {
                    this.start_upload(paths.paths(), directory);
                }
                cx.notify();
            }))
            .child(chip)
            .children(picker)
            .child(
                div()
                    .px_3()
                    .text_xs()
                    .text_color(rgb(color::MUTED))
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(root),
            )
            .child(div().px_2().child(Input::new(&self.search_input).small()))
            .child(toolbar)
            .children(prompt)
            .children(upload_choice)
            .child(tree)
            .into_any_element()
    }

    /// The field naming a terminal tab or a space, over the top of the main
    /// area. Why over it: pushing the terminals down would resize every
    /// pane for a moment's typing.
    fn render_label_prompt(&self) -> Option<impl IntoElement> {
        let label = match self.prompt.as_ref()? {
            Prompt::RenameTab(_, current) => format!("Rename tab {current} to"),
            Prompt::RenameSpace(_, current) => format!("Rename space {current} to"),
            _ => return None,
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(rgb(color::PANEL))
                .border_b_1()
                .border_color(rgb(color::BORDER))
                .child(div().text_xs().text_color(rgb(color::MUTED)).child(label))
                .child(
                    div()
                        .w(px(280.))
                        .child(Input::new(&self.prompt_input).small()),
                ),
        )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let main = self.model.main_tab();
        let tab = |id: SharedString, label: String, active: bool, dirty: bool| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_3()
                .py_1()
                .rounded_t_md()
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(if active { color::TEXT } else { color::MUTED }))
                .when(active, |this| this.bg(rgb(color::PANEL)))
                .hover(|this| this.text_color(rgb(color::TEXT)))
                .child(label)
                .when(dirty, |this| {
                    this.child(div().text_color(rgb(color::WORKING)).child("●"))
                })
        };
        let mut tabs: Vec<AnyElement> = Vec::new();
        if let Some(snapshot) = self.model.snapshot.as_ref() {
            for (index, terminal_tab) in snapshot
                .tabs
                .iter()
                .filter(|t| Some(&t.workspace_id) == snapshot.focused_workspace_id.as_ref())
                .enumerate()
            {
                let id = terminal_tab.tab_id.clone();
                let close_id = terminal_tab.tab_id.clone();
                let label = terminal_tab.label.clone();
                let active = main == MainTab::Terminals && terminal_tab.focused;
                tabs.push(
                    tab(
                        format!("tab-{index}").into(),
                        format!("▸ {}", terminal_tab.label),
                        active,
                        false,
                    )
                    .child(dot(terminal_tab.agent_status))
                    .when(active, |this| {
                        this.child(
                            div()
                                .id(("close-tab", index))
                                .px_1()
                                .text_color(rgb(color::MUTED))
                                .hover(|this| this.text_color(rgb(color::TEXT)))
                                .child("×")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.close_terminal_tab(&close_id, cx);
                                })),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                this.start_prompt(
                                    Prompt::RenameTab(id.clone(), label.clone()),
                                    window,
                                    cx,
                                );
                                return;
                            }
                            this.model.main = Some(MainTab::Terminals);
                            this.request(requests::focus_tab(&id), Pending::Ignore);
                            this.terminal.update(cx, |terminal, cx| {
                                terminal.focus_handle(cx).focus(window, cx)
                            });
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                );
            }
        }
        if self.model.snapshot.is_some() {
            tabs.push(
                div()
                    .id("new-tab")
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(rgb(color::MUTED))
                    .cursor_pointer()
                    .hover(|this| this.text_color(rgb(color::TEXT)))
                    .child("+")
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(&NewTab, window, cx)))
                    .into_any_element(),
            );
        }
        for (index, document) in self.model.documents.iter().enumerate() {
            let path = document.path.clone();
            let close_path = document.path.clone();
            let active = main == MainTab::Document(document.path.clone());
            tabs.push(
                tab(
                    format!("doc-{index}").into(),
                    document.name().to_owned(),
                    active,
                    document.dirty(),
                )
                .when(document.conflict, |this| {
                    this.child(div().text_color(rgb(color::BLOCKED)).child("!"))
                })
                .child(
                    div()
                        .id(("close", index))
                        .px_1()
                        .text_color(rgb(color::MUTED))
                        .hover(|this| this.text_color(rgb(color::TEXT)))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.model.close_document(&close_path);
                            this.editors.remove(&close_path);
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.main = Some(MainTab::Document(path.clone()));
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        if let MainTab::Diff(path) = &main {
            tabs.push(
                tab(
                    "diff-tab".into(),
                    format!("Δ {}", path.rsplit('/').next().unwrap_or(path)),
                    true,
                    false,
                )
                .into_any_element(),
            );
        }
        if !self.model.search.query.is_empty() {
            tabs.push(
                tab(
                    "search-tab".into(),
                    format!("⌕ {}", self.model.search.query),
                    main == MainTab::Search,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model.main = Some(MainTab::Search);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_row()
            .items_end()
            .gap_1()
            .px_2()
            .pt_1()
            .h(px(34.))
            .border_b_1()
            .border_color(rgb(color::BORDER))
            .bg(rgb(color::BG))
            .children(tabs)
    }

    fn render_document(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let Some(document) = self.model.document(path) else {
            return div()
                .p_4()
                .text_color(rgb(color::MUTED))
                .child("loading…")
                .into_any_element();
        };
        let markdown = language_for(path) == "markdown";
        let image = crate::model::is_image(path);
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(rgb(color::MUTED))
            .border_b_1()
            .border_color(rgb(color::BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(self.shown_path(path)),
            )
            .when(document.conflict, |this| {
                this.child(
                    div()
                        .id("reload")
                        .text_color(rgb(color::BLOCKED))
                        .cursor_pointer()
                        .child("changed on disk · reload")
                        .on_click(cx.listener({
                            let path = path.to_owned();
                            move |this, _, window, cx| {
                                if let Some(document) = this.model.document_mut(&path) {
                                    document.text = document.saved.clone();
                                    document.conflict = false;
                                    document.revision.clear();
                                }
                                let workspace = this
                                    .model
                                    .document(&path)
                                    .and_then(|document| document.workspace_id.clone())
                                    .or_else(|| this.model.files.workspace_id.clone());
                                if let (Some(snapshot), Some(workspace)) =
                                    (this.model.snapshot.as_ref(), workspace)
                                {
                                    let method =
                                        requests::read_file(snapshot, &workspace, &path, None);
                                    this.request(method, Pending::Read(Some(workspace)));
                                }
                                if let Some(editor) = this.editors.get(&path) {
                                    let saved = this
                                        .model
                                        .document(&path)
                                        .map(|d| d.saved.clone())
                                        .unwrap_or_default();
                                    editor.update(cx, |editor, cx| {
                                        editor.set_value(saved, window, cx)
                                    });
                                }
                                cx.notify();
                            }
                        })),
                )
            })
            .when(
                self.supports("file.diff")
                    && !image
                    && !current_space_off_host(&self.model)
                    && self.model.files.git.contains_key(path),
                |this| {
                    let path = path.to_owned();
                    this.child(
                        div()
                            .id("show-diff")
                            .cursor_pointer()
                            .text_color(rgb(color::ACCENT))
                            .child("diff")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.show_diff(path.clone(), cx)),
                            ),
                    )
                },
            )
            .when(markdown, |this| {
                this.child(
                    div()
                        .id("preview-toggle")
                        .cursor_pointer()
                        .text_color(rgb(color::ACCENT))
                        .child(if self.preview { "edit" } else { "preview" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview = !this.preview;
                            cx.notify();
                        })),
                )
            })
            .when(!image, |this| {
                this.child(if document.dirty() {
                    "unsaved · Ctrl+S"
                } else {
                    "saved"
                })
            });
        let body: AnyElement = if crate::model::is_image(path) {
            match self.images.get(path) {
                Some(image) => div()
                    .id("image-view")
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .overflow_hidden()
                    .child(gpui::img(image.clone()).max_w_full().max_h_full())
                    .into_any_element(),
                None => div()
                    .p_4()
                    .text_color(rgb(color::MUTED))
                    .child("loading image…")
                    .into_any_element(),
            }
        } else if markdown && self.preview {
            div()
                .id("markdown-preview")
                .flex_1()
                .p_4()
                .overflow_y_scroll()
                .child(gpui_component::text::TextView::markdown(
                    "preview",
                    document.text.clone(),
                ))
                .into_any_element()
        } else if let Some(editor) = self.editors.get(path) {
            div()
                .flex_1()
                .key_context("Document")
                .on_action(cx.listener(Self::save))
                .child(Editor::new(editor).h_full().bordered(false))
                .into_any_element()
        } else {
            div().into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(color::PANEL))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// `path` as the reader thinks of it: relative to the space's root.
    fn shown_path(&self, path: &str) -> String {
        self.model
            .files
            .root
            .as_deref()
            .and_then(|root| path.strip_prefix(root))
            .map(|rest| rest.trim_start_matches('/').to_owned())
            .filter(|rest| !rest.is_empty())
            .unwrap_or_else(|| path.to_owned())
    }

    fn render_diff(&self, path: &str, cx: &mut Context<Self>) -> AnyElement {
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(rgb(color::MUTED))
            .border_b_1()
            .border_color(rgb(color::BORDER))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(format!("{} · changes against HEAD", self.shown_path(path))),
            )
            .child(
                div()
                    .id("diff-back")
                    .cursor_pointer()
                    .text_color(rgb(color::ACCENT))
                    .child("edit")
                    .on_click(cx.listener({
                        let path = path.to_owned();
                        move |this, _, _, cx| {
                            this.model.main = Some(MainTab::Document(path.clone()));
                            cx.notify();
                        }
                    })),
            );
        let body = match self.model.diffs.get(path) {
            None => div()
                .p_4()
                .text_color(rgb(color::MUTED))
                .child("reading the diff…")
                .into_any_element(),
            Some(view) if view.text.is_empty() => div()
                .p_4()
                .text_color(rgb(color::MUTED))
                .child("no changes against HEAD")
                .into_any_element(),
            Some(view) => div()
                .id("diff-lines")
                .flex_1()
                .flex()
                .flex_col()
                .px_3()
                .py_2()
                .overflow_y_scroll()
                .font(self.terminal.read(cx).font())
                .text_sm()
                .children(view.text.lines().map(|line| {
                    let (fg, bg) = match crate::model::diff_line(line) {
                        crate::model::DiffLine::Added => (color::DONE, Some(0x16261c)),
                        crate::model::DiffLine::Removed => (color::BLOCKED, Some(0x2a1a1a)),
                        crate::model::DiffLine::Hunk => (color::ACCENT, None),
                        crate::model::DiffLine::Header => (color::MUTED, None),
                        crate::model::DiffLine::Context => (color::TEXT, None),
                    };
                    div()
                        .whitespace_nowrap()
                        .text_color(rgb(fg))
                        .when_some(bg, |this, bg| this.bg(rgb(bg)))
                        .child(if line.is_empty() {
                            " ".to_owned()
                        } else {
                            line.to_owned()
                        })
                }))
                .when(view.truncated, |this| {
                    this.child(
                        div()
                            .text_color(rgb(color::MUTED))
                            .child("… the diff is longer than 1 MiB"),
                    )
                })
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(color::PANEL))
            .child(header)
            .child(body)
            .into_any_element()
    }

    /// The replace row above the matches, and the preview of a prepared
    /// replacement.
    fn render_replace(&self, root: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .text_color(rgb(color::MUTED))
                .cursor_pointer()
                .hover(|this| this.bg(rgb(color::HOVER)).text_color(rgb(color::TEXT)))
                .child(label)
        };
        let shown = |path: &str| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .trim_start_matches('/')
                .to_owned()
        };
        let plan = self
            .model
            .replace
            .as_ref()
            .filter(|plan| plan.generation == self.model.search.generation);
        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(
                div()
                    .w(px(260.))
                    .child(Input::new(&self.replace_input).small()),
            )
            .child(
                button("replace-preview", "Preview").on_click(cx.listener(|this, _, _, cx| {
                    this.preview_replace(cx);
                    cx.notify();
                })),
            )
            .when(!self.model.replace_undo.is_empty(), |this| {
                this.child(button("replace-undo", "Undo replace").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.undo_replace();
                        cx.notify();
                    },
                )))
            });
        let preview = plan.map(|plan| {
            let lines: usize = plan.files.iter().map(|file| file.lines.len()).sum();
            let summary = if let Some(error) = &plan.error {
                error.clone()
            } else if !plan.waiting.is_empty() {
                format!("reading {} files…", plan.waiting.len())
            } else {
                format!("{} lines in {} files change", lines, plan.files.len())
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(color::BORDER))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(if plan.error.is_some() {
                                    color::BLOCKED
                                } else {
                                    color::TEXT
                                }))
                                .child(summary),
                        )
                        .when(plan.ready() && !plan.files.is_empty(), |this| {
                            this.child(button("replace-apply", "Apply").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.apply_replace();
                                    cx.notify();
                                },
                            )))
                        })
                        .child(button("replace-cancel", "Cancel").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.model.replace = None;
                                cx.notify();
                            },
                        ))),
                )
                .children(plan.files.iter().take(SHOWN_MATCHES).map(|file| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(color::ACCENT))
                                .child(shown(&file.after.path)),
                        )
                        .children(file.lines.iter().take(3).flat_map(|(line, old, new)| {
                            let side = |mark: &str, text: &Option<String>, tone: u32| {
                                text.as_ref().map(|text| {
                                    div()
                                        .text_xs()
                                        .text_color(rgb(tone))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(format!("{mark}{line} {}", text.trim()))
                                })
                            };
                            side("-", old, color::BLOCKED).into_iter().chain(side(
                                "+",
                                new,
                                color::DONE,
                            ))
                        }))
                }))
        });
        div().flex().flex_col().gap_1().child(row).children(preview)
    }

    fn render_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let search = &self.model.search;
        let root = self.model.files.root.clone().unwrap_or_default();
        let replace = self.render_replace(&root, cx);
        div()
            .id("search-results")
            .flex()
            .flex_col()
            .size_full()
            .p_3()
            .gap_1()
            .bg(rgb(color::PANEL))
            .overflow_y_scroll()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(color::MUTED))
                    .child(if search.searching {
                        "searching…".to_owned()
                    } else {
                        format!(
                            "{} matches{}{}",
                            search.matches.len(),
                            if search.truncated { " (truncated)" } else { "" },
                            if search.matches.len() > SHOWN_MATCHES {
                                format!(", first {SHOWN_MATCHES} shown")
                            } else {
                                String::new()
                            }
                        )
                    }),
            )
            .child(replace)
            .children(search.matches.iter().take(SHOWN_MATCHES).enumerate().map(
                |(index, found)| {
                    let path = found.path.clone();
                    let editor_path = found.path.clone();
                    let line = found.line;
                    let shown = found
                        .path
                        .strip_prefix(&root)
                        .unwrap_or(&found.path)
                        .trim_start_matches('/')
                        .to_owned();
                    div()
                        .id(("match", index))
                        .flex()
                        .flex_col()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|this| this.bg(rgb(color::HOVER)))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(color::ACCENT))
                                        .child(format!("{shown}:{}", found.line)),
                                )
                                .child(
                                    div()
                                        .id(("match-editor", index))
                                        .text_xs()
                                        .text_color(rgb(color::MUTED))
                                        .hover(|this| this.text_color(rgb(color::TEXT)))
                                        .child("↗ editor")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.open_in_editor(&editor_path, Some(line), cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(color::TEXT))
                                .child(found.text.trim().to_owned()),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_file(path.clone(), cx)),
                        )
                },
            ))
            .into_any_element()
    }

    fn render_status(&self) -> impl IntoElement {
        let connected = self.connection.is_some();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(24.))
            .text_xs()
            .text_color(rgb(color::MUTED))
            .bg(rgb(color::RAIL))
            .border_t_1()
            .border_color(rgb(color::BORDER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(6.)).rounded_full().bg(rgb(if connected {
                        color::DONE
                    } else {
                        color::BLOCKED
                    })))
                    .child(format!("{} · {}", self.target.label(), self.session)),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .child(self.model.status.clone()),
            )
            .child("Ctrl+Shift+P commands · Ctrl+Shift+E files · Ctrl+Shift+F search · Ctrl+S save")
    }
}

impl Render for HerdrApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rail_body = match self.model.layer {
            Layer::Spaces => self.render_spaces(cx),
            Layer::Files => self.render_files(cx),
        };
        let side = match self.model.main_tab() {
            MainTab::Terminals => None,
            MainTab::Document(path) => Some(self.render_document(&path, cx)),
            MainTab::Search => Some(self.render_search(cx)),
            MainTab::Diff(path) => Some(self.render_diff(&path, cx)),
        };
        // Why the terminals stay on screen beside a document: the agent that
        // edits the file is the one the reader is checking it against.
        let main = match side {
            None => div()
                .size_full()
                .child(self.terminal.clone())
                .into_any_element(),
            Some(side) => h_resizable("document-split")
                .child(
                    resizable_panel()
                        .size_range(px(240.)..px(4000.))
                        .child(side),
                )
                .child(
                    resizable_panel()
                        .size(px(520.))
                        .size_range(px(240.)..px(4000.))
                        .child(self.terminal.clone()),
                )
                .into_any_element(),
        };
        div()
            .id("herdr")
            .track_focus(&self.focus)
            .key_context("Herdr")
            .on_action(cx.listener(Self::toggle_layer))
            .on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::toggle_diff))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::split_right))
            .on_action(cx.listener(Self::split_down))
            .on_action(cx.listener(Self::close_pane))
            .on_action(cx.listener(Self::new_space))
            .on_action(cx.listener(Self::open_palette))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(color::BG))
            .text_color(rgb(color::TEXT))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("window-split")
                        .child(
                            resizable_panel()
                                .size(px(280.))
                                .size_range(px(200.)..px(520.))
                                .child(
                                    div()
                                        .id("rail")
                                        .track_focus(&self.rail_focus)
                                        .key_context("Rail")
                                        .on_key_down(cx.listener(Self::rail_key))
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(|this, _, window, cx| {
                                                window.focus(&this.rail_focus, cx);
                                            }),
                                        )
                                        .flex()
                                        .flex_col()
                                        .size_full()
                                        .bg(rgb(color::RAIL))
                                        .border_r_1()
                                        .border_color(rgb(color::BORDER))
                                        .child(self.render_layer_switch(cx))
                                        .child(rail_body),
                                ),
                        )
                        .child(
                            resizable_panel().child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .size_full()
                                    .min_w_0()
                                    .child(self.render_tabs(cx))
                                    .child(
                                        div()
                                            .relative()
                                            .flex_1()
                                            .min_h_0()
                                            .child(main)
                                            .children(self.render_label_prompt()),
                                    ),
                            ),
                        ),
                ),
            )
            .child(self.render_status())
            .children(self.render_palette(cx))
    }
}
