//! The window: the sidebar with its spaces and files layers, the main area
//! with terminal tabs and documents, and the status bar. It owns the link to
//! the server and turns what the server says into the model.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    actions, div, prelude::FluentBuilder as _, px, rgb, AnyElement, App, AppContext as _, Context,
    Entity, ExternalPaths, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window,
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
    blocked_elsewhere, current_space, join_path, space_rows, FileOrigin, Layer, MainTab, Model,
    SpaceRow,
};
use crate::requests;
use crate::terminal::{TerminalEvent, TerminalPane};

mod external;
mod files;
mod font_settings;
mod launch;
mod layout;
mod layout_edit;
mod layout_view;
mod links;
mod memo;
mod overlay;
mod palette;
mod panes;
mod pickers;
mod plugin_board;
mod plugin_items;
mod plugin_views;
mod preview;
mod render;
mod replace;
mod server_update;
mod update;
mod upload;
mod vim;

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
        OpenPalette,
        ZoomPane,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        GrowLeft,
        GrowRight,
        GrowUp,
        GrowDown,
        OpenHelp,
        OpenGoTo,
        CopyMemo,
        NextLayout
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
        KeyBinding::new("ctrl-s", CopyMemo, Some("Memo")),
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
        KeyBinding::new("ctrl-shift-z", ZoomPane, Some("Terminal")),
        KeyBinding::new("f1", OpenHelp, None),
        KeyBinding::new("ctrl-shift-g", OpenGoTo, None),
        KeyBinding::new("ctrl-alt-l", NextLayout, None),
        KeyBinding::new("ctrl-alt-left", FocusLeft, Some("Terminal")),
        KeyBinding::new("ctrl-alt-right", FocusRight, Some("Terminal")),
        KeyBinding::new("ctrl-alt-up", FocusUp, Some("Terminal")),
        KeyBinding::new("ctrl-alt-down", FocusDown, Some("Terminal")),
        KeyBinding::new("ctrl-alt-shift-left", GrowLeft, Some("Terminal")),
        KeyBinding::new("ctrl-alt-shift-right", GrowRight, Some("Terminal")),
        KeyBinding::new("ctrl-alt-shift-up", GrowUp, Some("Terminal")),
        KeyBinding::new("ctrl-alt-shift-down", GrowDown, Some("Terminal")),
    ]);
}

mod color {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use crate::layouts::model::{Paint, Token};

    /// Why one switch for the process: every drawing call reads these,
    /// and the window has one theme at a time.
    static LIGHT: AtomicBool = AtomicBool::new(false);

    /// Marks a colour the shown layout leaves to the theme. Why not 0:
    /// black is a colour a layout can give.
    const UNSET: u32 = u32::MAX;

    /// The shown layout's colours, by `Token`. Why atomics: every drawing
    /// call reads them, and a lock there would cost each frame.
    static OVERRIDES: [AtomicU32; Token::ALL.len()] =
        [const { AtomicU32::new(UNSET) }; Token::ALL.len()];

    pub fn set_light(light: bool) {
        LIGHT.store(light, Ordering::Relaxed);
    }

    /// Gives the window the shown layout's colours, and the theme's for
    /// the rest.
    pub fn set_overrides(colors: &[(Token, u32)]) {
        for slot in &OVERRIDES {
            slot.store(UNSET, Ordering::Relaxed);
        }
        for (token, rgb) in colors {
            OVERRIDES[*token as usize].store(*rgb, Ordering::Relaxed);
        }
    }

    pub fn paint(paint: Paint) -> u32 {
        match paint {
            Paint::Rgb(rgb) => rgb,
            Paint::Token(token) => match token {
                Token::Bg => bg(),
                Token::Rail => rail(),
                Token::Panel => panel(),
                Token::Border => border(),
                Token::Text => text(),
                Token::Muted => muted(),
                Token::Accent => accent(),
                Token::Selected => selected(),
                Token::Hover => hover(),
            },
        }
    }

    fn themed(token: Token, dark: u32, light: u32) -> u32 {
        match OVERRIDES[token as usize].load(Ordering::Relaxed) {
            UNSET => pick(dark, light),
            rgb => rgb,
        }
    }

    fn pick(dark: u32, light: u32) -> u32 {
        if LIGHT.load(Ordering::Relaxed) {
            light
        } else {
            dark
        }
    }

    pub fn bg() -> u32 {
        themed(Token::Bg, 0x11151c, 0xf4f5f7)
    }
    pub fn rail() -> u32 {
        themed(Token::Rail, 0x151a22, 0xeceef2)
    }
    pub fn panel() -> u32 {
        themed(Token::Panel, 0x19202a, 0xffffff)
    }
    pub fn border() -> u32 {
        themed(Token::Border, 0x2a3340, 0xd5d9e0)
    }
    pub fn text() -> u32 {
        themed(Token::Text, 0xe3e8f0, 0x1d232c)
    }
    pub fn muted() -> u32 {
        themed(Token::Muted, 0x8b96a8, 0x5f6b7c)
    }
    pub fn accent() -> u32 {
        themed(Token::Accent, 0x8aa8ff, 0x2f5bd8)
    }
    pub fn selected() -> u32 {
        themed(Token::Selected, 0x23304d, 0xdbe4fb)
    }
    pub fn hover() -> u32 {
        themed(Token::Hover, 0x1d2532, 0xe6e9ef)
    }
    pub fn blocked() -> u32 {
        pick(0xff7a6b, 0xd4402f)
    }
    pub fn working() -> u32 {
        pick(0xf0b43c, 0xb7790b)
    }
    pub fn done() -> u32 {
        pick(0x5fcf8e, 0x1f9a55)
    }
    pub fn idle() -> u32 {
        pick(0x6b7686, 0x8a94a3)
    }
}

fn status_color(status: AgentStatus) -> u32 {
    match status {
        AgentStatus::Blocked => color::blocked(),
        AgentStatus::Working => color::working(),
        AgentStatus::Done => color::done(),
        AgentStatus::Idle | AgentStatus::Unknown => color::idle(),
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
        crate::model::Change::Modified => color::working(),
        crate::model::Change::Added => color::done(),
        crate::model::Change::Deleted | crate::model::Change::Conflicted => color::blocked(),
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
use crate::model::SHOWN_MATCHES;

/// What a request in flight was for.
/// What follows a save once it lands. Why carried by the save request: an
/// earlier save of the same file can answer first, and must not start
/// what a later one was asked to.
enum AfterSave {
    Nothing,
    /// A preview to start, so it never shows what a refused save left on
    /// disk.
    Preview(Box<Method>),
    /// A file to open outside the built-in editor.
    Open(Box<OpenLater>),
}

/// An open outside the built-in editor waiting on an answer or a save.
#[derive(Clone, Debug)]
pub(super) struct OpenLater {
    pub(super) path: String,
    pub(super) opener: crate::open_with::Opener,
    pub(super) line: Option<usize>,
    pub(super) origin: FileOrigin,
}

enum Pending {
    List,
    /// A file read for the space it was opened from. `opened` is the path
    /// of a first read and the tab shown before it.
    Read {
        workspace: Option<String>,
        opened: Option<(String, Option<MainTab>)>,
        /// The files tree's root when the file was opened from it.
        tree_root: Option<String>,
        /// Where a first read went, recorded on the document for its later
        /// requests.
        host: Option<crate::model::FileHost>,
        /// On a reload, the text the reader asked to drop for the disk's and
        /// where it is read from.
        reload: Option<(String, crate::model::FileHost)>,
    },
    /// A background reread of an open document from where it was read.
    Poll(crate::model::FileHost),
    Save {
        path: String,
        text: String,
        then: AfterSave,
    },
    Search(u64),
    Operate,
    /// Git state for the root it names.
    GitStatus(String),
    Diff(String),
    Bytes(String),
    /// An image download started for the path.
    ImageBegin(String),
    /// A part of an image download for the path.
    ImageRead(String),
    /// A file read for the replacement following search `generation`.
    ReplaceRead(u64),
    /// A replacement written; `originals` undo it, empty when it was an undo.
    ReplaceApply {
        originals: Vec<FileChange>,
    },
    /// The start of the word around `point`, asked first.
    WordStart {
        pane_id: String,
        point: (u32, u16),
    },
    /// The end of that word, once its start is known.
    WordEnd {
        pane_id: String,
        point: (u32, u16),
        start: (u32, u16),
    },
    /// The agent integrations, for their card.
    Integrations,
    /// An integration installed; the card is read again.
    IntegrationInstalled,
    /// The link regions under the pointer.
    LinkResolve(crate::terminal::LinkProbe),
    /// A clicked link; one no plugin took opens in the browser here.
    LinkActivate,
    /// A pane focused by a click; a refusal hands typing back.
    FocusPane(String),
    /// The space's file names, for the palette.
    FileIndex,
    /// The prompt a jump found.
    PromptJump {
        pane_id: String,
    },
    /// The rows a command printed.
    CommandOutput {
        pane_id: String,
    },
    /// Matches of a search in a pane's text.
    PaneSearch {
        pane_id: String,
        query: String,
    },
    /// A preview started; its address opens in the browser.
    PreviewStarted,
    /// Facts about the selected path, for the details band.
    Stat(String),
    /// A save to this machine started or continued.
    SaveStream,
    /// The list the open card shows.
    PickerList,
    /// Something the card did; its list is read again.
    PickerAction,
    /// The requests of the agent selected in Go to.
    GoToTasks {
        pane_id: String,
    },
    /// The result of the selected agent's last request.
    GoToResult {
        request: String,
    },
    /// The selected agent's recent output, when it had no request.
    GoToScreen,
    /// A dragged split ratio; the next one waits for it.
    SplitRatio,
    /// Selected text to put on the clipboard.
    CopySelection,
    UploadBegin(Box<crate::upload::Plan>),
    UploadWrite,
    UploadFinish,
    /// A command run on a file over a pane: the file, and the command for a
    /// failure's notice.
    OpenedWith(String, String, FileOrigin),
    /// A step of a copy kept for a desktop app.
    Copy(u64, external::CopyStep),
    /// A plugin view's content, by `<plugin.id>.<view.id>`.
    PluginView(String),
    PluginLayoutList,
    PluginLayout,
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
    /// A pane's new name: its id and current name; empty clears it.
    RenamePane(String, String),
    /// Text to find in a pane, searching up from its bottom.
    FindInPane(String),
    /// A name to keep the search conditions under.
    SaveSearch,
}

/// A machine to connect to: where, which session, and its name.
pub struct MachineSpec {
    pub target: Target,
    pub session: String,
    pub label: String,
}

pub struct HerdrApp {
    /// One connection per machine; the first is the one asked for.
    links: Vec<links::Link>,
    /// The machine shown.
    active: usize,
    model: Model,
    terminal: Entity<TerminalPane>,
    editors: HashMap<String, Entity<EditorState>>,
    /// The clipboard memo's text, kept while its tab is closed.
    memo_editor: Entity<EditorState>,
    /// Text previews built for the open preview tabs, by path.
    preview_texts: HashMap<String, crate::model::PreviewText>,
    images: HashMap<String, Arc<gpui::Image>>,
    /// Tables of the CSV and TSV previews, by path.
    tables: HashMap<String, preview::table::TablePreview>,
    /// The table cell being edited, if any.
    cell_edit: Option<preview::table::CellEdit>,
    /// Parsed JSON previews and their folds, by path.
    json_views: HashMap<String, preview::json::JsonView>,
    /// Parsed ANSI logs, by path.
    ansi_views: HashMap<String, preview::ansi::AnsiView>,
    /// Bytes of compressed recordings, by path.
    cast_bytes: HashMap<String, Arc<Vec<u8>>>,
    /// Recording players, by path.
    casts: HashMap<String, preview::cast::CastPlayer>,
    /// Read notebooks, by path.
    notebooks: HashMap<String, preview::notebook::NotebookView>,
    search_input: Entity<InputState>,
    include_input: Entity<InputState>,
    exclude_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    palette_input: Entity<InputState>,
    /// The palette's highlighted entry while it is open.
    palette: Option<usize>,
    prompt: Option<Prompt>,
    /// The recent search the search fields show, stepped with Up and Down;
    /// `None` while they show what was typed.
    recent_search: Option<usize>,
    /// The saved searches list is open under the search fields.
    saved_searches_open: bool,
    prompt_input: Entity<InputState>,
    space_picker: bool,
    /// Why an image could not be read, shown in its preview tab.
    image_errors: HashMap<String, String>,
    /// Images being read through `pane.download.*`.
    downloads: HashMap<String, crate::download::FileDownload>,
    close_guard: crate::model::CloseGuard,
    /// The drop being sent, one write at a time.
    upload: Option<crate::upload::Upload>,
    /// How the upload publishes names already in its folder, once chosen.
    upload_collision: Option<PaneUploadCollision>,
    /// A root Git refused, not asked again until the files are listed anew.
    not_git: Option<String>,
    /// Previews a replacement once the running search answers.
    preview_after_search: bool,
    /// The card over the window, if one is open.
    overlay: Option<overlay::Overlay>,
    /// Notices closed this session, not shown again.
    closed_notices: Vec<overlay::Dismiss>,
    /// The last search in a pane and where its match starts, for the next.
    last_find: Option<(String, String, (u32, u16))>,
    /// The latest cell to look for a link at, waiting for the question
    /// before it to be answered.
    link_probe: Option<crate::terminal::LinkProbe>,
    /// Whether the palette lists files by name, and the names it has.
    file_palette: Option<palette::FileIndex>,
    /// Whether the prefix was pressed and the next key is awaited.
    prefix_armed: bool,
    /// The title the window's own title bar shows.
    window_title: String,
    /// The pane a mouse press went to, which gets the rest of the gesture.
    pointer_pane: Option<String>,
    /// The card listing something to act on, if one is open.
    picker: Option<pickers::Picker>,
    /// The menu at the pointer, if one is open.
    menu: Option<pickers::Menu>,
    /// Where the last menu opened, so a menu that leads to another opens
    /// the next one in the same place.
    menu_at: gpui::Point<Pixels>,
    /// The text field of cards that take a name.
    card_input: Entity<InputState>,
    picker_focus: FocusHandle,
    /// Empties the card's text field on the next frame, after a use.
    clear_card_input: bool,
    /// The window's own preferences.
    settings: crate::settings::Settings,
    /// Epoch seconds the usage was last checked for a label to change.
    usage_drawn_until: i64,
    /// Fonts given on the command line; one edited in the settings stops
    /// overriding for the rest of the run.
    font_overrides: crate::fonts::FontOverrides,
    font_input: Entity<InputState>,
    font_size_input: Entity<InputState>,
    fallback_input: Entity<InputState>,
    /// The platform's font families, read once.
    font_names: Option<Vec<String>>,
    /// Families measured for the suggestions, and whether each is monospaced.
    monospace_fonts: HashMap<String, bool>,
    font_suggestions: Option<font_settings::FontSuggestions>,
    /// Rewrites the size field with the size kept on the next frame.
    normalize_font_size: bool,
    /// The `open_with` rules read from the preferences.
    open_rules: Vec<crate::open_with::Rule>,
    /// Files opened in desktop apps through copies on this desktop.
    copies: Vec<external::ExternalCopy>,
    next_copy: u64,
    /// The download being saved on this machine: its id, next part and
    /// where it writes.
    saving: Option<(String, u64, crate::save::TreeSaver)>,
    download: links::DownloadSlot,
    /// Machines whose spaces are folded away in the Spaces layer.
    folded_machines: std::collections::HashSet<usize>,
    /// Spaces, by machine, whose agents are folded away.
    folded_spaces: std::collections::HashMap<usize, std::collections::HashSet<String>>,
    /// The selected path and what the server reported of it.
    details: Option<(String, herdr::api::schema::FileStat)>,
    /// Notifications in the window's corner.
    toasts: crate::model::Toasts,
    /// Until when the terminal shows a bell.
    bell_until: Option<std::time::Instant>,
    /// The split ratio to send once the one in flight is answered.
    split_next: Option<(Vec<bool>, f32)>,
    startup: Option<Startup>,
    focus: FocusHandle,
    rail_focus: FocusHandle,
    /// Takes the keys while a layout overlay is open, so they do not reach
    /// the terminal under it.
    overlay_focus: FocusHandle,
    /// What had the keys before the first overlay opened.
    focus_before_overlay: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
    vim: crate::vim::Vim,
    /// The document the vim state belongs to.
    vim_path: Option<String>,
    /// Where an update of this window stands.
    update: crate::self_update::UpdateState,
    server_updates: overlay::ServerUpdateJobs,
    /// The layouts to choose from and the one drawn.
    layouts: layout_view::LayoutState,
    plugins: plugin_views::PluginCache,
    plugin_ui: plugin_items::PluginUi,
}

impl HerdrApp {
    pub fn new(
        machines: Vec<MachineSpec>,
        font_overrides: crate::fonts::FontOverrides,
        startup: Startup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = crate::settings::path()
            .map(|path| crate::settings::load_from(&path))
            .unwrap_or_default();
        let font_names = window.text_system().all_font_names();
        let (font_choice, font_problem) = font_settings::usable_font(
            crate::fonts::choose(&font_overrides, &settings),
            &font_names,
            window.text_system(),
        );
        let terminal = cx.new(|cx| TerminalPane::new(&font_choice, cx));
        let font_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(crate::fonts::default_family());
            state.set_value(
                crate::fonts::format_list(&settings.font_families),
                window,
                cx,
            );
            state
        });
        let font_size_input = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder(crate::fonts::DEFAULT_SIZE.to_string());
            state.set_value(
                settings
                    .font_size
                    .map(|size| size.to_string())
                    .unwrap_or_default(),
                window,
                cx,
            );
            state
        });
        let fallback_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("BIZ UDGothic, MS Gothic");
            state.set_value(
                crate::fonts::format_list(&settings.fallback_fonts),
                window,
                cx,
            );
            state
        });
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search in files"));
        let include_input = cx.new(|cx| InputState::new(window, cx).placeholder("include"));
        let exclude_input = cx.new(|cx| InputState::new(window, cx).placeholder("exclude"));
        let prompt_input = cx.new(|cx| InputState::new(window, cx));
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder("Replace with"));
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Type a command, agent or space"));
        let mut subscriptions = vec![cx.subscribe_in(&terminal, window, Self::on_terminal)];
        subscriptions.push(cx.on_app_quit(|this, _| {
            this.clean_copies();
            async {}
        }));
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
        for input in [&search_input, &include_input, &exclude_input] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this, _, event: &InputEvent, _, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        if this.run_search(cx) {
                            this.remember_search();
                        }
                    }
                },
            ));
        }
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
        // Why not on blur: a click on a suggested name takes the focus
        // first, and a half-typed name would be tried and refused.
        for (input, field) in [
            (&font_input, crate::fonts::Field::Families),
            (&font_size_input, crate::fonts::Field::Size),
            (&fallback_input, crate::fonts::Field::Fallbacks),
        ] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                move |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } => this.apply_font_inputs(Some(field), cx),
                    InputEvent::Change => this.refresh_font_suggestions(field, cx),
                    _ => {}
                },
            ));
        }
        let open_rules = crate::open_with::rules(&settings.open_with);
        let links = machines
            .into_iter()
            .map(|machine| links::Link::new(machine.target, machine.session, machine.label))
            .collect::<Vec<_>>();
        let window_title = links.first().map_or_else(
            || "herdr".to_owned(),
            |link| format!("herdr — {}", link.label),
        );
        let mut app = Self {
            links,
            active: 0,
            model: Model::default(),
            terminal,
            editors: HashMap::new(),
            preview_texts: HashMap::new(),
            images: HashMap::new(),
            tables: HashMap::new(),
            cell_edit: None,
            json_views: HashMap::new(),
            ansi_views: HashMap::new(),
            cast_bytes: HashMap::new(),
            casts: HashMap::new(),
            notebooks: HashMap::new(),
            search_input,
            include_input,
            exclude_input,
            replace_input,
            memo_editor: Self::new_memo_editor(window, cx),
            palette_input: palette_input.clone(),
            palette: None,
            prompt: None,
            recent_search: None,
            saved_searches_open: false,
            prompt_input,
            space_picker: false,
            image_errors: HashMap::new(),
            downloads: HashMap::new(),
            close_guard: Default::default(),
            upload: None,
            upload_collision: None,
            not_git: None,
            preview_after_search: false,
            split_next: None,
            toasts: Default::default(),
            details: None,
            folded_machines: Default::default(),
            folded_spaces: Default::default(),
            saving: None,
            download: Default::default(),
            picker: None,
            menu: None,
            menu_at: Default::default(),
            card_input: cx.new(|cx| InputState::new(window, cx).placeholder("new branch name")),
            picker_focus: cx.focus_handle(),
            clear_card_input: false,
            closed_notices: overlay::closed_from_seen(&settings.seen_release_notes),
            open_rules: open_rules.0,
            copies: Vec::new(),
            next_copy: 0,
            layouts: layout_view::LayoutState::new(settings.layout.clone()),
            plugins: plugin_views::PluginCache::default(),
            plugin_ui: plugin_items::PluginUi::default(),
            settings,
            usage_drawn_until: 0,
            font_overrides,
            font_input,
            font_size_input,
            fallback_input,
            font_names: Some(font_names),
            monospace_fonts: HashMap::new(),
            font_suggestions: None,
            normalize_font_size: false,
            bell_until: None,
            overlay: None,
            last_find: None,
            link_probe: None,
            file_palette: None,
            prefix_armed: false,
            window_title,
            pointer_pane: None,
            startup: None,
            focus: cx.focus_handle(),
            rail_focus: cx.focus_handle(),
            overlay_focus: cx.focus_handle(),
            focus_before_overlay: None,
            _subscriptions: subscriptions,
            vim: Default::default(),
            vim_path: None,
            update: Default::default(),
            server_updates: Default::default(),
        };
        if !open_rules.1.is_empty() {
            app.toasts.push(crate::model::Toast {
                title: "some open_with rules were skipped".into(),
                body: Some(open_rules.1.join("\n")),
                machine: app.active,
                pane_id: None,
                open: None,
                at: std::time::Instant::now(),
            });
        }
        app.model.layer = startup.layer;
        app.startup = Some(startup);
        app.model.status = format!("connecting to {}…", app.link().label);
        if let Some(problem) = font_problem {
            app.tell_font_problem(problem, &font_choice.family);
        }
        for index in 0..app.links.len() {
            app.connect(index, window, cx);
        }
        app.apply_theme(window, cx);
        app.scan_layouts(cx);
        app.apply_layout(cx);
        if !app.settings.onboarded {
            app.picker = Some(pickers::Picker::Onboarding);
        }
        // Why the terminal: typing and the window's chords work at once,
        // without a click to give some element the keys first.
        app.terminal.update(cx, |terminal, cx| {
            terminal.focus_handle(cx).focus(window, cx)
        });
        app.start_polling(window, cx);
        app.start_update_checks(window, cx);
        let weak = cx.entity().downgrade();
        app._subscriptions
            .push(cx.intercept_keystrokes(move |event, window, cx| {
                let _ = weak.update(cx, |this, cx| this.vim_keystroke(event, window, cx));
            }));
        app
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
                if let Pending::PluginView(view) = pending {
                    self.on_plugin_view_failed(&view, error, cx);
                    return;
                }
                // Why quiet: a plugin layout that does not read is told when
                // it is chosen, and a list asked every 30 s would repeat.
                if matches!(pending, Pending::PluginLayoutList | Pending::PluginLayout) {
                    return;
                }
                if let Pending::Copy(id, step) = pending {
                    self.copy_answer(id, step, Err(error), cx);
                    return;
                }
                if let Pending::SaveStream = pending {
                    self.saving = None;
                    self.download.release();
                    self.model.status = format!("download failed: {error}");
                    return;
                }
                if let Pending::Bytes(path) | Pending::ImageBegin(path) | Pending::ImageRead(path) =
                    pending
                {
                    self.fail_image(path, error);
                    return;
                }
                // Why quiet: a hover asks speculatively, and output
                // running past the pointer makes its content stale often.
                if let Pending::FocusPane(pane_id) = &pending {
                    self.model.focus_failed(pane_id);
                }
                if let Pending::LinkResolve(_) = pending {
                    self.resolve_next_link();
                    return;
                }
                if let Pending::FileIndex = pending {
                    if self.file_palette.is_some() {
                        self.file_palette = Some(palette::FileIndex::Missing(error));
                        cx.notify();
                    }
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
                if let Pending::Read {
                    opened: Some((path, previous)),
                    workspace,
                    host,
                    ..
                } = pending
                {
                    self.model.fail_open(&path, previous);
                    self.model.status = format!("{}: {error}", self.shown_path(&path));
                    if crate::open_with::refused_as_text(&error) {
                        self.offer_system_app(path, workspace, host);
                    }
                    cx.notify();
                    return;
                }
                if let Pending::Save { path, .. } = &pending {
                    if let Some(document) = self.model.document_mut(path) {
                        document.conflict = true;
                    }
                    self.model.save_failed(path);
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
            Pending::Read {
                workspace,
                tree_root,
                host,
                reload,
                ..
            } => {
                if let Some((path, Some(text), revision)) = requests::document(result) {
                    // Why dropped: the same path opened from two hosts at
                    // once; the first read decided which file is shown.
                    if host
                        .as_ref()
                        .is_some_and(|host| self.model.read_is_stale(&path, host))
                    {
                        return;
                    }
                    if let Some((asked, from)) = reload {
                        self.model
                            .apply_reload(&path, text, revision, &asked, &from);
                    } else {
                        self.model
                            .apply_document(path.clone(), text, revision, workspace);
                        self.model.remember_tree_root(&path, tree_root);
                        if let Some(host) = host {
                            self.model.remember_host(&path, host);
                        }
                    }
                    self.sync_editor(&path, window, cx);
                }
            }
            Pending::Poll(host) => {
                if let Some((path, Some(text), revision)) = requests::document(result) {
                    self.model.apply_poll(&path, text, revision, &host);
                    self.sync_editor(&path, window, cx);
                }
            }
            Pending::Save { path, text, then } => match requests::saved_revision(&path, result) {
                Ok(revision) => {
                    if let Some(document) = self.model.document_mut(&path) {
                        document.apply_saved(text, revision);
                    }
                    self.model.status = format!("saved {}", self.shown_path(&path));
                    let then = match then {
                        AfterSave::Preview(method) => {
                            self.request(*method, Pending::PreviewStarted);
                            self.model.status = format!("serving {}…", self.shown_path(&path));
                            AfterSave::Nothing
                        }
                        then => then,
                    };
                    if self.model.saved_closes(&path) {
                        self.editors.remove(&path);
                    }
                    self.request_git_status();
                    if let AfterSave::Open(later) = then {
                        let OpenLater {
                            path,
                            opener,
                            line,
                            origin,
                        } = *later;
                        self.open_outside(path, opener, line, Some(origin), window, cx);
                    }
                }
                Err(error) => {
                    if let Some(document) = self.model.document_mut(&path) {
                        document.conflict = true;
                    }
                    self.model.save_failed(&path);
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
                        Ok(bytes) => self.bytes_loaded(path, bytes),
                        Err(error) => self.fail_image(path, format!("bad image data: {error}")),
                    }
                }
            }
            Pending::ImageBegin(path) | Pending::ImageRead(path) => {
                self.continue_image(path, result)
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
            Pending::Copy(id, step) => self.copy_answer(id, step, Ok(result), cx),
            // Why nothing: these answers are taken before the shown machine
            // is checked (`links.rs`).
            Pending::OpenedWith(..) => {}
            Pending::SplitRatio => self.send_split_ratio(),
            Pending::PickerList => self.on_picker_list(result),
            Pending::SaveStream => self.continue_save(result),
            Pending::Stat(path) => {
                let stat = match result {
                    ResponseResult::FileStat { stat } => Some(stat),
                    ResponseResult::PaneFileStat(status) => Some(status.stat),
                    _ => None,
                };
                if let Some(stat) = stat {
                    if self.model.files.selected.as_deref() == Some(path.as_str()) {
                        self.details = Some((path, stat));
                    }
                }
            }
            Pending::PreviewStarted => {
                if let ResponseResult::PreviewStarted { preview } = result {
                    self.model.status = format!("serving {}", preview.url);
                    cx.open_url(&preview.url);
                }
                self.after_picker_action(cx);
            }
            Pending::PickerAction => self.after_picker_action(cx),
            Pending::GoToTasks { .. } | Pending::GoToResult { .. } | Pending::GoToScreen => {
                self.on_go_to(pending, Ok(result))
            }
            Pending::Integrations => {
                if let ResponseResult::IntegrationList { integrations } = result {
                    if matches!(self.overlay, Some(overlay::Overlay::Integrations(_))) {
                        self.overlay = Some(overlay::Overlay::Integrations(Some(integrations)));
                    }
                }
            }
            Pending::IntegrationInstalled => {
                self.model.status = "integration installed".into();
                if let Some(method) = requests::list_integrations() {
                    self.request(method, Pending::Integrations);
                }
            }
            Pending::PaneSearch { pane_id, query } => self.show_match(pane_id, query, result, cx),
            Pending::PromptJump { pane_id } => self.show_prompt(pane_id, result, cx),
            Pending::LinkResolve(probe) => self.show_link(probe, result, cx),
            Pending::LinkActivate => {
                if let Some(url) = crate::model::link_to_open(&result) {
                    cx.open_url(&url);
                }
            }
            Pending::FocusPane(_) => {}
            Pending::FileIndex => self.on_file_index(result, cx),
            Pending::CommandOutput { pane_id } => self.show_command_output(pane_id, result, cx),
            Pending::WordStart { pane_id, point } => {
                self.finish_word(pane_id, point, None, result, cx)
            }
            Pending::WordEnd {
                pane_id,
                point,
                start,
            } => self.finish_word(pane_id, point, Some(start), result, cx),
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
            Pending::PluginView(_) => {
                if let ResponseResult::PluginView { view } = result {
                    self.on_plugin_view(view, cx);
                }
            }
            Pending::PluginLayoutList => {
                if let ResponseResult::PluginLayoutList { layouts } = result {
                    self.on_plugin_layout_list(layouts, cx);
                }
            }
            Pending::PluginLayout => {
                if let ResponseResult::PluginLayout { layout, text } = result {
                    self.on_plugin_layout(layout, text, cx);
                }
            }
            Pending::Ignore => {}
        }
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
            Layer::Files => {
                match key {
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
                            self.open_by_rules(row.path, None, window, cx);
                            if let Some(editor) = self
                                .editors
                                .get(&self.model.files.selected.clone().unwrap_or_default())
                            {
                                editor.update(cx, |editor, cx| editor.focus(window, cx));
                            }
                        }
                    }
                    _ => return,
                }
                self.refresh_details();
            }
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

    fn start_prompt(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let initial = match &prompt {
            Prompt::Rename(path) => path.rsplit('/').next().unwrap_or_default().to_owned(),
            Prompt::RenameTab(_, label)
            | Prompt::RenameSpace(_, label)
            | Prompt::RenamePane(_, label) => label.clone(),
            _ => String::new(),
        };
        self.prompt = Some(prompt);
        self.prompt_input.update(cx, |input, cx| {
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn finish_prompt(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        // Why back to the terminal: the field goes away with the prompt,
        // and without a focused element no key reaches the window.
        self.terminal.update(cx, |terminal, cx| {
            terminal.focus_handle(cx).focus(window, cx)
        });
        let name = value.trim();
        // Why before the slash check: a search's name is not a file's.
        if let Prompt::SaveSearch = &prompt {
            self.save_search(name, cx);
            cx.notify();
            return;
        }
        if let Prompt::FindInPane(pane_id) = &prompt {
            if !name.is_empty() {
                self.find_in_pane(pane_id.clone(), name.to_owned(), None);
            }
            cx.notify();
            return;
        }
        // Why before the empty check: an empty pane name clears it.
        if let Prompt::RenamePane(pane_id, _) = &prompt {
            if let Some(method) = requests::rename_pane(pane_id, name) {
                self.request(method, Pending::Ignore);
            }
            cx.notify();
            return;
        }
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
            Prompt::RenameTab(..)
            | Prompt::RenameSpace(..)
            | Prompt::RenamePane(..)
            | Prompt::FindInPane(..)
            | Prompt::SaveSearch => return,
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
