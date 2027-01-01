//! What the window shows, as plain data: the server's projection, the
//! sidebar layer, the files of the current space and the open documents.
//! Nothing here touches GPUI, so every rule is testable without a window.

use std::collections::{BTreeMap, BTreeSet};

use herdr::api::schema::{AgentStatus, DirectoryEntry, DirectoryEntryKind, FileChange, FileMatch};
use herdr::api::search::SearchConditions;
use herdr::protocol::{
    ClientShellAgent, ClientShellSnapshot, ClientShellWorkspace, PaneSurfaceFrame,
};

/// Which list the sidebar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layer {
    #[default]
    Spaces,
    Files,
}

/// One row of the spaces layer: a space, or an agent listed under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpaceRow {
    Space {
        workspace_id: String,
        label: String,
        detail: Option<String>,
        status: AgentStatus,
        focused: bool,
    },
    Agent {
        pane_id: String,
        workspace_id: String,
        label: String,
        tab: Option<String>,
        status: AgentStatus,
        focused: bool,
    },
    /// The label of an active agent view, above its agents.
    View { label: String },
}

/// Where the files of a space live, when not on the server's host.
fn off_host_location(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
) -> Option<String> {
    let pane = snapshot
        .panes
        .iter()
        .filter(|pane| {
            pane.workspace_id == workspace.workspace_id && pane.tab_id == workspace.active_tab_id
        })
        .max_by_key(|pane| pane.focused)?;
    match (pane.container.as_deref(), pane.ssh_host.as_deref()) {
        (Some(container), Some(host)) => Some(format!("{container}@{host}")),
        (Some(container), None) => Some(container.to_owned()),
        (None, Some(host)) => Some(host.to_owned()),
        (None, None) => None,
    }
}

/// The second piece of a space's identity: its location off the host,
/// else the branch of the pane on screen.
fn space_detail(
    snapshot: &ClientShellSnapshot,
    workspace: &ClientShellWorkspace,
) -> Option<String> {
    if let Some(location) = off_host_location(snapshot, workspace) {
        return Some(format!("⇢ {location}"));
    }
    workspace.shown_branch().map(str::to_owned)
}

fn agent_label(agent: &ClientShellAgent) -> String {
    agent
        .display_agent
        .as_deref()
        .or(agent.name.as_deref())
        .or(agent.agent.as_deref())
        .or(agent.title.as_deref())
        .unwrap_or("agent")
        .to_owned()
}

fn status_rank(status: AgentStatus) -> u8 {
    match status {
        AgentStatus::Blocked => 4,
        AgentStatus::Done => 3,
        AgentStatus::Working => 2,
        AgentStatus::Idle => 1,
        AgentStatus::Unknown => 0,
    }
}

/// The rows left showing once the agents of the folded spaces are hidden.
pub fn without_folded_agents(
    rows: Vec<SpaceRow>,
    folded: &std::collections::HashSet<String>,
) -> Vec<SpaceRow> {
    rows.into_iter()
        .filter(|row| match row {
            SpaceRow::Agent { workspace_id, .. } => !folded.contains(workspace_id),
            _ => true,
        })
        .collect()
}

/// The spaces layer: each space followed by its agents, most urgent first.
/// While an agent view is active, its label and its agents in its order
/// instead, each naming its space: the view orders agents across spaces.
pub fn space_rows(snapshot: &ClientShellSnapshot) -> Vec<SpaceRow> {
    if let Some(label) = &snapshot.agent_view_label {
        let mut rows = vec![SpaceRow::View {
            label: label.clone(),
        }];
        for pane_id in &snapshot.agent_order {
            let Some(agent) = snapshot
                .agents
                .iter()
                .find(|agent| &agent.pane_id == pane_id)
            else {
                continue;
            };
            let space = snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == agent.workspace_id)
                .map(|workspace| workspace.label.clone());
            rows.push(SpaceRow::Agent {
                pane_id: agent.pane_id.clone(),
                workspace_id: agent.workspace_id.clone(),
                label: agent_label(agent),
                tab: space,
                status: agent.agent_status,
                focused: agent.focused,
            });
        }
        return rows;
    }
    let mut rows = Vec::new();
    for workspace in &snapshot.workspaces {
        rows.push(SpaceRow::Space {
            workspace_id: workspace.workspace_id.clone(),
            label: workspace.label.clone(),
            detail: space_detail(snapshot, workspace),
            status: workspace.agent_status,
            focused: snapshot.focused_workspace_id.as_deref()
                == Some(workspace.workspace_id.as_str()),
        });
        let tab_count = snapshot
            .tabs
            .iter()
            .filter(|tab| tab.workspace_id == workspace.workspace_id)
            .count();
        let mut agents = snapshot
            .agents
            .iter()
            .filter(|agent| agent.workspace_id == workspace.workspace_id)
            .collect::<Vec<_>>();
        agents.sort_by_key(|agent| {
            (
                std::cmp::Reverse(status_rank(agent.agent_status)),
                std::cmp::Reverse(agent.state_change_seq),
            )
        });
        for agent in agents {
            let tab = snapshot
                .tabs
                .iter()
                .find(|tab| tab.tab_id == agent.tab_id)
                .filter(|tab| tab_count > 1 || tab.custom_label)
                .map(|tab| tab.label.clone());
            rows.push(SpaceRow::Agent {
                pane_id: agent.pane_id.clone(),
                workspace_id: agent.workspace_id.clone(),
                label: agent_label(agent),
                tab,
                status: agent.agent_status,
                focused: agent.focused,
            });
        }
    }
    rows
}

/// Blocked agents outside the focused space, for the spaces switch's badge.
pub fn blocked_elsewhere(snapshot: &ClientShellSnapshot) -> usize {
    snapshot
        .agents
        .iter()
        .filter(|agent| {
            agent.agent_status == AgentStatus::Blocked
                && snapshot.focused_workspace_id.as_deref() != Some(agent.workspace_id.as_str())
        })
        .count()
}

/// The focused space as the files layer names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrentSpace {
    pub workspace_id: String,
    pub label: String,
    pub detail: Option<String>,
    pub status: AgentStatus,
    pub off_host: bool,
}

pub fn current_space(snapshot: &ClientShellSnapshot) -> Option<CurrentSpace> {
    let id = snapshot.focused_workspace_id.as_deref()?;
    let workspace = snapshot.workspaces.iter().find(|w| w.workspace_id == id)?;
    Some(CurrentSpace {
        workspace_id: workspace.workspace_id.clone(),
        label: workspace.label.clone(),
        detail: space_detail(snapshot, workspace),
        status: workspace.agent_status,
        off_host: off_host_location(snapshot, workspace).is_some(),
    })
}

/// One visible row of the files tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub directory: bool,
    pub expanded: bool,
    pub ignored: bool,
}

/// The files tree of one space: the listings received so far and which
/// folders are open.
#[derive(Clone, Debug, Default)]
pub struct FilesTree {
    pub workspace_id: Option<String>,
    pub root: Option<String>,
    pub listings: BTreeMap<String, Vec<DirectoryEntry>>,
    pub expanded: BTreeSet<String>,
    pub loading: BTreeSet<String>,
    pub selected: Option<String>,
    pub error: Option<String>,
    /// Porcelain codes of changed paths, by absolute path.
    pub git: BTreeMap<String, String>,
    /// Folders holding a changed path somewhere below them.
    pub changed_dirs: BTreeSet<String>,
}

/// How a changed path reads at a glance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Modified,
    Added,
    Deleted,
    Conflicted,
}

/// The change a two-letter porcelain code names.
pub fn change_of(code: &str) -> Option<Change> {
    let mut chars = code.chars();
    let index = chars.next().unwrap_or(' ');
    let tree = chars.next().unwrap_or(' ');
    Some(match (index, tree) {
        ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => Change::Conflicted,
        ('?', '?') | ('A', _) => Change::Added,
        ('D', _) | (_, 'D') => Change::Deleted,
        (' ', ' ') | ('!', '!') => return None,
        _ => Change::Modified,
    })
}

pub fn join_path(directory: &str, name: &str) -> String {
    if directory.ends_with('/') {
        format!("{directory}{name}")
    } else {
        format!("{directory}/{name}")
    }
}

fn is_directory(entry: &DirectoryEntry) -> bool {
    entry.kind == DirectoryEntryKind::Dir
        || (entry.kind == DirectoryEntryKind::Symlink
            && entry.target_kind == Some(DirectoryEntryKind::Dir))
}

impl FilesTree {
    /// Starts over for `workspace_id`, whose root the first listing names.
    pub fn reset(&mut self, workspace_id: Option<String>) {
        *self = Self {
            workspace_id,
            ..Self::default()
        };
    }

    /// Records a listing. The first one fixes the root.
    pub fn apply_listing(&mut self, root: &str, path: &str, entries: Vec<DirectoryEntry>) {
        if self.root.is_none() {
            self.root = Some(root.to_owned());
        }
        self.loading.remove(path);
        self.error = None;
        self.listings.insert(path.to_owned(), entries);
    }

    /// Opens or closes a folder. Returns the folder to list when its
    /// contents are not known yet.
    pub fn toggle(&mut self, path: &str) -> Option<String> {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_owned());
            if !self.listings.contains_key(path) && self.loading.insert(path.to_owned()) {
                return Some(path.to_owned());
            }
        }
        None
    }

    /// The tree in display order: folders first, as the server sorts them.
    pub fn rows(&self) -> Vec<FileRow> {
        let mut rows = Vec::new();
        if let Some(root) = &self.root {
            self.push_rows(root, 0, &mut rows);
        }
        rows
    }

    fn push_rows(&self, directory: &str, depth: usize, rows: &mut Vec<FileRow>) {
        let Some(entries) = self.listings.get(directory) else {
            return;
        };
        for entry in entries {
            let path = join_path(directory, &entry.name);
            let directory_entry = is_directory(entry);
            let expanded = directory_entry && self.expanded.contains(&path);
            rows.push(FileRow {
                path: path.clone(),
                name: entry.name.clone(),
                depth,
                directory: directory_entry,
                expanded,
                ignored: entry.ignored == Some(true),
            });
            if expanded {
                self.push_rows(&path, depth + 1, rows);
            }
        }
    }

    /// Moves the selection `delta` rows through the visible tree, starting
    /// at the first row when nothing is selected.
    pub fn step(&mut self, delta: isize) {
        let rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let current = self
            .selected
            .as_ref()
            .and_then(|selected| rows.iter().position(|row| &row.path == selected));
        let next = match current {
            Some(index) => (index as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
            None => 0,
        };
        self.selected = Some(rows[next].path.clone());
    }

    /// The selected row, if it is visible.
    pub fn selected_row(&self) -> Option<FileRow> {
        let selected = self.selected.as_ref()?;
        self.rows().into_iter().find(|row| &row.path == selected)
    }

    /// Left on a row: closes an open folder, else selects the parent.
    pub fn collapse_or_parent(&mut self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        if row.directory && row.expanded {
            self.expanded.remove(&row.path);
            return;
        }
        if let Some((parent, _)) = row.path.rsplit_once('/') {
            if self.root.as_deref() != Some(row.path.as_str())
                && self.rows().iter().any(|candidate| candidate.path == parent)
            {
                self.selected = Some(parent.to_owned());
            }
        }
    }

    /// Records a `files.git_status` answer, marking every folder above a
    /// changed path so a closed folder still shows it holds changes.
    pub fn apply_git(&mut self, entries: impl IntoIterator<Item = (String, String)>) {
        self.git.clear();
        self.changed_dirs.clear();
        for (path, code) in entries {
            let mut parent = path.as_str();
            while let Some((above, _)) = parent.rsplit_once('/') {
                if above.is_empty() {
                    break;
                }
                self.changed_dirs.insert(above.to_owned());
                parent = above;
            }
            self.git.insert(path, code);
        }
    }

    /// The change shown on a row: its own, or for a folder that it holds one.
    pub fn row_change(&self, row: &FileRow) -> Option<Change> {
        if let Some(code) = self.git.get(&row.path) {
            return change_of(code);
        }
        (row.directory && self.changed_dirs.contains(&row.path)).then_some(Change::Modified)
    }

    /// Folders to list again after the tree may have changed on disk.
    pub fn visible_directories(&self) -> Vec<String> {
        let mut directories = Vec::new();
        if let Some(root) = &self.root {
            directories.push(root.clone());
            for row in self.rows() {
                if row.directory && row.expanded {
                    directories.push(row.path);
                }
            }
        }
        directories
    }
}

/// One file open in the main area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Document {
    pub path: String,
    /// The text last read from or written to disk.
    pub saved: String,
    pub revision: String,
    /// The text shown, edited or not.
    pub text: String,
    /// The file changed on disk while the shown text had edits.
    pub conflict: bool,
    /// The space the file was opened from. Why kept: rereads and saves must
    /// reach the environment the file came from, an ssh host or container
    /// included, even after the reader moves to another space.
    pub workspace_id: Option<String>,
    /// The files tree's root the file was opened under, which a browser
    /// preview serves so its relative links resolve, whatever space shows.
    pub tree_root: Option<String>,
    /// Where the file was first read from. Saves, rereads and previews go
    /// there even after the space's active pane changes.
    pub host: Option<FileHost>,
}

/// Where a document's file lives: the server's host, or the ssh host or
/// container behind the pane it was opened through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileHost {
    Local,
    Pane(String),
}

impl FileHost {
    /// The pane behind an ssh host or container; `None` on the server's
    /// host, where `pane.download.*` and `pane.upload.*` need no pane.
    pub fn pane(&self) -> Option<&str> {
        match self {
            FileHost::Pane(pane_id) => Some(pane_id),
            FileHost::Local => None,
        }
    }
}

/// Where a file opened outside the built-in editor lives, fixed when the
/// open starts. Why fixed: a save, a path lookup or a failure notice can
/// end after the user moved to another machine, space or pane, and must
/// still mean the same file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileOrigin {
    /// The connection, by index.
    pub machine: usize,
    pub workspace: String,
    pub host: FileHost,
}

impl Document {
    pub fn new(path: String, text: String, revision: String) -> Self {
        Self {
            path,
            saved: text.clone(),
            revision,
            text,
            conflict: false,
            workspace_id: None,
            tree_root: None,
            host: None,
        }
    }

    pub fn dirty(&self) -> bool {
        self.text != self.saved
    }

    pub fn name(&self) -> &str {
        self.path
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or(&self.path)
    }

    /// A newer read of the file. Unedited text follows the disk; edited text
    /// is kept and marked as conflicting, so nothing typed is lost.
    pub fn apply_read(&mut self, text: String, revision: String) {
        if revision == self.revision {
            return;
        }
        if self.dirty() {
            self.conflict = true;
            return;
        }
        self.saved = text.clone();
        self.text = text;
        self.revision = revision;
        self.conflict = false;
    }

    /// A reload the reader asked for was read: the disk's text replaces
    /// unsaved edits, which were kept until now in case the read failed.
    pub fn apply_reload(&mut self, text: String, revision: String) {
        self.saved = text.clone();
        self.text = text;
        self.revision = revision;
        self.conflict = false;
    }

    /// The write succeeded with `revision`.
    pub fn apply_saved(&mut self, text: String, revision: String) {
        self.saved = text;
        self.revision = revision;
        self.conflict = false;
    }
}

/// What the main area shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MainTab {
    /// The terminals of the focused space's active tab.
    Terminals,
    /// One open document, over the whole main area.
    Document(String),
    /// Content search results across the space.
    Search,
    /// How a file differs from `HEAD`.
    Diff(String),
    /// A file shown as it reads: a rendered Markdown file or an image, in
    /// its own tab over the whole main area.
    Preview(String),
    /// The clipboard memo, over the whole main area.
    Memo,
}

/// A file's diff as last read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiffView {
    pub text: String,
    pub truncated: bool,
}

/// How a diff line is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLine {
    Added,
    Removed,
    Hunk,
    Header,
    Context,
}

pub fn diff_line(line: &str) -> DiffLine {
    if line.starts_with("+++")
        || line.starts_with("---")
        || line.starts_with("diff ")
        || line.starts_with("index ")
    {
        DiffLine::Header
    } else if line.starts_with('+') {
        DiffLine::Added
    } else if line.starts_with('-') {
        DiffLine::Removed
    } else if line.starts_with("@@") {
        DiffLine::Hunk
    } else {
        DiffLine::Context
    }
}

/// How the editor's preview tab draws a file. Text kinds render the text the
/// editor holds, unsaved edits included; the others are read as bytes and
/// open straight into the preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Markdown,
    /// A unified diff or patch, coloured like the changes view.
    Diff,
    /// HTML, served to a browser: the preview tab cannot draw CSS or run
    /// scripts.
    Html,
    /// Comma-separated values, shown as a table.
    Csv,
    /// Tab-separated values, shown as a table.
    Tsv,
    /// One JSON value, shown as a folding tree.
    Json,
    /// JSON Lines: one value per line, each a tree.
    JsonLines,
    /// Logs and captured output, with ANSI colours drawn.
    Ansi,
    /// An asciicast recording, replayed in a player.
    Cast,
    /// A gzip-compressed recording as `herdr --log` writes it, read as bytes.
    CastGz,
    /// A Jupyter notebook, read only.
    Notebook,
}

impl PreviewKind {
    /// Whether the file opens straight into the preview rather than in the
    /// editor, because it is not text.
    pub fn opens_directly(self) -> bool {
        matches!(self, Self::Image | Self::CastGz)
    }

    /// Whether the editor's preview tab draws the file, rather than a
    /// browser.
    pub fn draws_in_tab(self) -> bool {
        !matches!(self, Self::Html)
    }

    /// The field delimiter of a table kind.
    pub fn delimiter(self) -> Option<char> {
        match self {
            Self::Csv => Some(','),
            Self::Tsv => Some('\t'),
            _ => None,
        }
    }
}

/// The preview a file gets, from its name, or `None` for files only the
/// editor shows.
pub fn preview_kind(path: &str) -> Option<PreviewKind> {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    if name.ends_with(".cast.gz") {
        return Some(PreviewKind::CastGz);
    }
    let (_, extension) = name.rsplit_once('.')?;
    match extension {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" => Some(PreviewKind::Image),
        "md" | "markdown" => Some(PreviewKind::Markdown),
        "diff" | "patch" => Some(PreviewKind::Diff),
        "html" | "htm" => Some(PreviewKind::Html),
        "csv" => Some(PreviewKind::Csv),
        "tsv" => Some(PreviewKind::Tsv),
        "json" => Some(PreviewKind::Json),
        "jsonl" | "ndjson" => Some(PreviewKind::JsonLines),
        "log" | "ansi" | "out" => Some(PreviewKind::Ansi),
        "cast" => Some(PreviewKind::Cast),
        "ipynb" => Some(PreviewKind::Notebook),
        _ => None,
    }
}

/// Whether a file is shown as an image rather than as text.
pub fn is_image(path: &str) -> bool {
    preview_kind(path) == Some(PreviewKind::Image)
}

/// How much text a preview reads; the rest is left out and said so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextLimits {
    pub lines: usize,
    pub bytes: usize,
}

impl TextLimits {
    /// The limits in words, for the note under a cut preview.
    pub fn describe(self) -> String {
        if self.bytes == usize::MAX {
            format!("{} lines", self.lines)
        } else {
            format!("{} lines or {} MiB", self.lines, self.bytes / (1024 * 1024))
        }
    }
}

/// For a preview laid out whole on every frame: Markdown, and a file of
/// no known kind, which shows as Markdown.
pub const LAID_OUT: TextLimits = TextLimits {
    lines: 50_000,
    bytes: 1024 * 1024,
};
// Why below 8 MiB: the server refuses to read text past that, so a limit
// there would never cut anything.
const _: () = assert!(LAID_OUT.bytes < 8 * 1024 * 1024);

/// For a preview that builds only the rows in view. Why no byte limit: the
/// server reads at most 8 MiB of text, which such a preview draws in full.
/// Why a line limit: list offsets are f32 pixels, which past 2^24 no longer
/// hold every whole pixel. A million rows of 23 px end near 2.3e7 and still
/// lay out evenly; far more would not.
pub const LISTED: TextLimits = TextLimits {
    lines: 1_000_000,
    bytes: usize::MAX,
};

/// The limits of the preview `path` opens in.
pub fn text_limits(path: &str) -> TextLimits {
    match preview_kind(path) {
        Some(PreviewKind::Markdown | PreviewKind::Html) | None => LAID_OUT,
        Some(_) => LISTED,
    }
}

/// Most characters a row of a listed preview draws; the rest shows as `…`.
/// Why: a row is laid out whole even when only part of it is in view, and
/// one line of a few MiB (a log without line breaks) took gigabytes.
pub const ROW_MAX_CHARS: usize = 10_000;

/// `text` within `max` characters, ending in `…` when it was longer.
pub fn clip_row(text: &str, max: usize) -> std::borrow::Cow<'_, str> {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]).into(),
        None => text.into(),
    }
}

/// The part of `text` a preview draws, cut at a line end within `limits`,
/// and whether anything was left out.
pub fn preview_text(text: &str, limits: TextLimits) -> (&str, bool) {
    let mut end = 0;
    for (count, line) in text.split_inclusive('\n').enumerate() {
        if count == limits.lines || end + line.len() > limits.bytes {
            return (&text[..end], true);
        }
        end += line.len();
    }
    (text, false)
}

/// The byte ranges of the lines a preview draws, without their line ends,
/// and whether anything was left out.
pub fn preview_lines(text: &str, limits: TextLimits) -> (Vec<std::ops::Range<usize>>, bool) {
    let (shown, cut) = preview_text(text, limits);
    let mut start = 0;
    let lines = shown
        .split_inclusive('\n')
        .map(|line| {
            let body = line
                .strip_suffix('\n')
                .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line));
            let range = start..start + body.len();
            start += line.len();
            range
        })
        .collect();
    (lines, cut)
}

/// A text preview's shown part and its lines, built once per change of the
/// text it came from rather than on every frame.
#[derive(Clone, Debug)]
pub struct PreviewText {
    /// The whole text it was built from, to tell when it is stale.
    source: String,
    pub shown: gpui::SharedString,
    pub lines: std::sync::Arc<[std::ops::Range<usize>]>,
    /// The line taking the most columns, which sets a row's width.
    pub widest: usize,
    pub truncated: bool,
    /// The limits it was cut at, for the note saying so.
    pub limits: TextLimits,
}

impl PreviewText {
    pub fn new(text: &str, limits: TextLimits) -> Self {
        let (lines, truncated) = preview_lines(text, limits);
        let widest = lines
            .iter()
            .enumerate()
            .max_by_key(|(_, line)| unicode_width::UnicodeWidthStr::width(&text[(*line).clone()]))
            .map_or(0, |(index, _)| index);
        let (shown, _) = preview_text(text, limits);
        Self {
            source: text.to_owned(),
            shown: shown.to_owned().into(),
            lines: lines.into(),
            widest,
            truncated,
            limits,
        }
    }

    /// Whether this was built from `text`.
    pub fn is_of(&self, text: &str) -> bool {
        self.source == text
    }
}

/// The folder a browser preview of `path` serves: the files tree's root when
/// the file is under it, so relative stylesheets, images and links resolve,
/// otherwise the file's own folder.
pub fn browser_preview_root(tree_root: Option<&str>, path: &str) -> Option<String> {
    // Why a backslash separates only Windows paths: on POSIX it is an
    // ordinary character of a name.
    let bytes = path.as_bytes();
    let windows = path.starts_with(r"\\")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
    let is_separator = |c: char| c == '/' || (windows && c == '\\');
    if let Some(root) = tree_root {
        let trimmed = root.trim_end_matches(is_separator);
        if let Some(rest) = path.strip_prefix(trimmed) {
            if rest.starts_with(is_separator) && rest.len() > 1 {
                return Some(root.to_owned());
            }
        }
    }
    let parent = path.rfind(is_separator)?;
    // Why the separator kept at a root, `/` or `C:/`: without it, `C:`
    // names the drive's current folder, which the server refuses.
    let at_root = parent == 0 || (parent == 2 && bytes[1] == b':');
    Some(if at_root {
        path[..=parent].to_owned()
    } else {
        path[..parent].to_owned()
    })
}

/// Content search across the files of the current space.
#[derive(Clone, Debug, Default)]
pub struct Search {
    /// The conditions the shown matches were found under. Why not the
    /// fields being edited: a replacement must find each match the way the
    /// search did, or its offsets mean something else.
    pub conditions: SearchConditions,
    pub matches: Vec<FileMatch>,
    pub searching: bool,
    pub truncated: bool,
    pub generation: u64,
    /// Matches a replacement leaves as they are, by index.
    pub omitted: BTreeSet<usize>,
}

/// A tab of an opened file in the bar: its document or its preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileTab {
    Document(String),
    Preview(String),
}

impl FileTab {
    fn main_tab(&self) -> MainTab {
        match self {
            Self::Document(path) => MainTab::Document(path.clone()),
            Self::Preview(path) => MainTab::Preview(path.clone()),
        }
    }
}

/// Which file tabs a bulk close takes, around the one clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseScope {
    Others,
    Right,
}

/// What a bulk close did with documents.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ClosedTabs {
    pub documents: Vec<String>,
    /// Documents left open because closing would drop their edits.
    pub unsaved: Vec<String>,
}

/// What a command palette entry does when chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteCommand {
    ToggleLayer,
    Search,
    Refresh,
    NewTab,
    SplitRight,
    SplitDown,
    ClosePane,
    NewSpace,
    ShowDiff,
    Save,
    CloseDocument,
    OpenInEditor,
    CopySelection,
    RenameTab,
    RenameSpace,
    CloseTab,
    CloseSpace,
    FocusSpace(String),
    FocusAgent(String),
    FocusPaneToward(crate::requests::Direction),
    ResizePane(crate::requests::Direction),
    SwapPane(crate::requests::Direction),
    ToggleZoom,
    RenamePane,
    EditScrollback,
    /// Gives right clicks in the focused pane to its program, or to herdr.
    RightClickToProgram(bool),
    /// Moves the shown tab one place left or right.
    MoveTab(isize),
    /// Moves the shown space one place up or down.
    MoveSpace(isize),
    ReloadConfig,
    Help,
    Integrations,
    WhatsNew,
    FindInPane,
    /// The match of the last pane search before the one shown.
    FindPrevious,
    /// The shell prompt above (`false`) or below (`true`) the selection.
    JumpToPrompt(bool),
    /// The palette lists the space's files by name instead of actions.
    GoToFile,
    /// Selects what the command at the selection printed.
    SelectCommandOutput,
    ClearPane,
    /// Moves the shown space to the top of the list.
    MoveSpaceToTop,
    /// A custom command from the server's configuration.
    Custom(String),
    OpenPalette,
    GoTo,
    Worktrees,
    Previews,
    /// Serves a folder over HTTP for a browser.
    StartPreviewAt(String),
    Assist,
    /// Shows the clipboard memo's tab.
    OpenMemo,
    /// Puts the whole memo on the clipboard.
    CopyMemo,
    /// Draws the layout after the shown one.
    NextLayout,
    /// Draws the named layout.
    ChooseLayout(String),
    /// Runs a plugin view's menu action on one of its items.
    PluginViewAction {
        view: String,
        item_id: String,
        /// The view's revision when the menu opened.
        revision: u64,
        action: String,
    },
    /// Writes the shown layout to a file of the user's and draws that.
    CopyLayout,
    /// Edits the shown layout on screen, a copy of it unless it is a file.
    EditLayout,
    OpenSsh,
    OpenContainer,
    Settings,
    Paste,
    FileOpen(String),
    /// The menu of ways to open a file once, or, with `always`, to keep
    /// for its kind.
    FileOpenWith {
        path: String,
        always: bool,
    },
    /// Opens a file this way, and with `always` adds a rule for its kind.
    FileOpenAs {
        path: String,
        opener: crate::open_with::Opener,
        always: bool,
    },
    FileEditor(String),
    FilePreview(String),
    FileRename(String),
    FileTrash(String),
    FileDiff(String),
    /// Saves a file or folder of the space on this machine.
    FileDownload(String),
    /// Puts text on the clipboard.
    CopyText(String),
    /// Show another machine.
    SwitchMachine(usize),
    CloseFileTab(FileTab),
    /// Closes the file tabs `CloseScope` names around this one.
    CloseFileTabs(FileTab, CloseScope),
    /// Show another machine and focus one of its agents.
    FocusAgentOn(usize, String),
    PreviousTab,
    NextTab,
    /// The tab at this place, from 0.
    SwitchTab(usize),
    /// The space at this place in the list, from 0.
    SwitchSpace(usize),
    PreviousSpace,
    NextSpace,
    /// The next pane (`true`) or the one before.
    CyclePane(bool),
    LastPane,
}

impl PaletteCommand {
    /// Whether the command changes or reads the panes, so the terminals
    /// must be in view for it.
    pub fn acts_on_terminals(&self) -> bool {
        matches!(
            self,
            Self::NewTab
                | Self::SplitRight
                | Self::SplitDown
                | Self::ClosePane
                | Self::NewSpace
                | Self::CopySelection
                | Self::RenameTab
                | Self::RenameSpace
                | Self::CloseTab
                | Self::CloseSpace
                | Self::FocusSpace(_)
                | Self::FocusAgent(_)
                | Self::FocusPaneToward(_)
                | Self::ResizePane(_)
                | Self::SwapPane(_)
                | Self::ToggleZoom
                | Self::RenamePane
                | Self::EditScrollback
                | Self::MoveTab(_)
                | Self::MoveSpace(_)
                | Self::FindInPane
                | Self::FindPrevious
                | Self::JumpToPrompt(_)
                | Self::SelectCommandOutput
                | Self::ClearPane
                | Self::MoveSpaceToTop
                | Self::Custom(_)
                | Self::Paste
                | Self::FileEditor(_)
                | Self::SwitchMachine(_)
                | Self::FocusAgentOn(..)
                | Self::PreviousTab
                | Self::NextTab
                | Self::SwitchTab(_)
                | Self::SwitchSpace(_)
                | Self::PreviousSpace
                | Self::NextSpace
                | Self::CyclePane(_)
                | Self::LastPane
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteEntry {
    pub label: String,
    /// The key, or where the agent or space is.
    pub hint: String,
    pub command: PaletteCommand,
}

fn action(label: &str, hint: &str, command: PaletteCommand) -> PaletteEntry {
    PaletteEntry {
        label: label.to_owned(),
        hint: hint.to_owned(),
        command,
    }
}

/// Every palette entry: the window's actions with their keys, then the
/// agents of every space most urgent first, then the spaces. Why agents
/// across spaces here: it is the one list that ranks them all together.
pub fn palette_entries(snapshot: Option<&ClientShellSnapshot>) -> Vec<PaletteEntry> {
    use PaletteCommand::*;
    let mut entries = vec![
        action(
            "Switch between Spaces and Files",
            "Ctrl+Shift+E",
            ToggleLayer,
        ),
        action("Search the files of this space", "Ctrl+Shift+F", Search),
        action("Save the shown document", "Ctrl+S", Save),
        action(
            "Close the shown document or search",
            "Ctrl+Shift+W",
            CloseDocument,
        ),
        action(
            "Show the document's changes against HEAD",
            "Ctrl+Shift+D",
            ShowDiff,
        ),
        action("List the files again", "Ctrl+Shift+R", Refresh),
        action(
            "Open the selected file in the terminal's editor",
            "",
            OpenInEditor,
        ),
        action("New terminal tab", "Ctrl+Shift+T", NewTab),
        action("Split the focused pane right", "Ctrl+Shift+L", SplitRight),
        action("Split the focused pane down", "Ctrl+Shift+J", SplitDown),
        action("Close the focused pane", "Ctrl+Shift+X twice", ClosePane),
        action(
            "Copy the selected terminal text",
            "Ctrl+Shift+C",
            CopySelection,
        ),
        action("Clipboard memo", "", OpenMemo),
        action("Copy the memo", "Ctrl+S in the memo", CopyMemo),
        action("Rename the shown tab", "double-click the tab", RenameTab),
        action("Close the shown tab", "× on the tab", CloseTab),
        action("New space", "Ctrl+Shift+N", NewSpace),
        action("Rename this space", "✎ on the space", RenameSpace),
        action("Close this space", "× on the space", CloseSpace),
        action(
            "Focus the pane on the left",
            "Ctrl+Alt+←",
            FocusPaneToward(crate::requests::Direction::Left),
        ),
        action(
            "Focus the pane on the right",
            "Ctrl+Alt+→",
            FocusPaneToward(crate::requests::Direction::Right),
        ),
        action(
            "Focus the pane above",
            "Ctrl+Alt+↑",
            FocusPaneToward(crate::requests::Direction::Up),
        ),
        action(
            "Focus the pane below",
            "Ctrl+Alt+↓",
            FocusPaneToward(crate::requests::Direction::Down),
        ),
        action(
            "Grow the pane left",
            "Ctrl+Alt+Shift+←",
            ResizePane(crate::requests::Direction::Left),
        ),
        action(
            "Grow the pane right",
            "Ctrl+Alt+Shift+→",
            ResizePane(crate::requests::Direction::Right),
        ),
        action(
            "Grow the pane up",
            "Ctrl+Alt+Shift+↑",
            ResizePane(crate::requests::Direction::Up),
        ),
        action(
            "Grow the pane down",
            "Ctrl+Alt+Shift+↓",
            ResizePane(crate::requests::Direction::Down),
        ),
        action(
            "Swap the pane with the one on the left",
            "",
            SwapPane(crate::requests::Direction::Left),
        ),
        action(
            "Swap the pane with the one on the right",
            "",
            SwapPane(crate::requests::Direction::Right),
        ),
        action(
            "Swap the pane with the one above",
            "",
            SwapPane(crate::requests::Direction::Up),
        ),
        action(
            "Swap the pane with the one below",
            "",
            SwapPane(crate::requests::Direction::Down),
        ),
        action(
            "Zoom the pane over its tab, or back",
            "Ctrl+Shift+Z",
            ToggleZoom,
        ),
        action("Rename the focused pane", "", RenamePane),
        action(
            "Open the pane's scrollback in the editor",
            "",
            EditScrollback,
        ),
        action(
            "Give right clicks to the pane's program",
            "",
            RightClickToProgram(true),
        ),
        action("Give right clicks to herdr", "", RightClickToProgram(false)),
        action("Move the tab left", "", MoveTab(-1)),
        action("Move the tab right", "", MoveTab(1)),
        action("Move the space up", "", MoveSpace(-1)),
        action("Move the space down", "", MoveSpace(1)),
        action("Reload the server's configuration", "", ReloadConfig),
        action("Move the space to the top", "", MoveSpaceToTop),
        action("Find text in the focused pane", "", FindInPane),
        action("Find the previous match in the pane", "", FindPrevious),
        action("Go to a file by name", "", GoToFile),
        action("Jump to the previous prompt", "", JumpToPrompt(false)),
        action("Jump to the next prompt", "", JumpToPrompt(true)),
        action("Select the command's output", "", SelectCommandOutput),
        action("Clear the focused pane", "", ClearPane),
        action("Agent integrations", "", Integrations),
        action("What's new in this release", "", WhatsNew),
        action("Actions and keys", "F1", Help),
        action(
            "Go to an agent, with its request and result",
            "Ctrl+Shift+G",
            GoTo,
        ),
        action("Worktrees of this space", "", Worktrees),
        action("Previews served for a browser", "", Previews),
        action("Ask AI about the focused pane", "", Assist),
        action("Open a space on an ssh host", "", OpenSsh),
        action("Open a space in a container", "", OpenContainer),
        action("Settings", "", Settings),
    ];
    let Some(snapshot) = snapshot else {
        return entries;
    };
    entries.extend(snapshot.commands.iter().map(|command| {
        PaletteEntry {
            label: command
                .description
                .clone()
                .unwrap_or_else(|| command.command_id.clone()),
            hint: command.binding_label.clone(),
            command: Custom(command.command_id.clone()),
        }
    }));
    let space_label = |workspace_id: &str| {
        snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
            .map(|workspace| workspace.label.clone())
            .unwrap_or_default()
    };
    let mut agents = snapshot.agents.iter().collect::<Vec<_>>();
    agents.sort_by_key(|agent| {
        (
            std::cmp::Reverse(status_rank(agent.agent_status)),
            std::cmp::Reverse(agent.state_change_seq),
        )
    });
    entries.extend(agents.into_iter().map(|agent| {
        PaletteEntry {
            label: format!("Agent {}", agent_label(agent)),
            hint: format!(
                "{:?} · {}",
                agent.agent_status,
                space_label(&agent.workspace_id)
            )
            .to_lowercase(),
            command: FocusAgent(agent.pane_id.clone()),
        }
    }));
    entries.extend(snapshot.workspaces.iter().map(|workspace| PaletteEntry {
        label: format!("Space {}", workspace.label),
        hint: workspace.branch.clone().unwrap_or_default(),
        command: FocusSpace(workspace.workspace_id.clone()),
    }));
    entries
}

/// The palette entries of machines other than the shown one: each machine,
/// and its agents most urgent first. `machines` holds each machine's index,
/// name and snapshot.
pub fn machine_palette_entries(
    machines: &[(usize, String, Option<&ClientShellSnapshot>)],
    shown: usize,
) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    for (index, label, snapshot) in machines {
        if *index == shown {
            continue;
        }
        entries.push(PaletteEntry {
            label: format!("Machine {label}"),
            hint: String::new(),
            command: PaletteCommand::SwitchMachine(*index),
        });
        let Some(snapshot) = snapshot else {
            continue;
        };
        let mut agents = snapshot.agents.iter().collect::<Vec<_>>();
        agents.sort_by_key(|agent| {
            (
                std::cmp::Reverse(status_rank(agent.agent_status)),
                std::cmp::Reverse(agent.state_change_seq),
            )
        });
        entries.extend(agents.into_iter().map(|agent| PaletteEntry {
            label: format!("Agent {}", agent_label(agent)),
            hint: format!("{:?} · {label}", agent.agent_status).to_lowercase(),
            command: PaletteCommand::FocusAgentOn(*index, agent.pane_id.clone()),
        }));
    }
    entries
}

/// How well `query` matches `text`, ignoring case: its characters must
/// appear in order. A match at the start ranks first, then every typed word
/// starting a word of the text, then a match at a word's start, then any
/// other; `None` when they do not all appear.
fn palette_score(query: &str, text: &str) -> Option<u8> {
    let text = text.to_lowercase();
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    if text.starts_with(&query) {
        return Some(4);
    }
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).collect();
    if query
        .split_whitespace()
        .all(|typed| words.iter().any(|word| word.starts_with(typed)))
    {
        return Some(3);
    }
    if text
        .match_indices(&query)
        .any(|(at, _)| text[..at].ends_with(|c: char| !c.is_alphanumeric()))
    {
        return Some(2);
    }
    let mut chars = text.chars();
    query
        .chars()
        .all(|wanted| chars.any(|c| c == wanted))
        .then_some(1)
}

/// The entries matching `query`, best first, keeping their order within a
/// rank.
/// The layouts to switch to, after the entry that steps to the next one.
pub fn layout_palette_entries(
    choices: &[crate::layouts::store::Choice],
    chosen: &str,
) -> Vec<PaletteEntry> {
    let mut entries = vec![PaletteEntry {
        label: "Next layout".into(),
        hint: "Ctrl+Alt+L".into(),
        command: PaletteCommand::NextLayout,
    }];
    entries.push(PaletteEntry {
        label: "Copy this layout to edit".into(),
        hint: String::new(),
        command: PaletteCommand::CopyLayout,
    });
    entries.push(PaletteEntry {
        label: "Edit this layout on screen".into(),
        hint: String::new(),
        command: PaletteCommand::EditLayout,
    });
    entries.extend(choices.iter().map(|choice| PaletteEntry {
        label: format!("Layout: {}", choice.title),
        hint: if choice.name == chosen {
            "shown".into()
        } else if choice.from_plugin {
            "plugin".into()
        } else {
            String::new()
        },
        command: PaletteCommand::ChooseLayout(choice.name.clone()),
    }));
    entries
}

pub fn palette_filter<'a>(query: &str, entries: &'a [PaletteEntry]) -> Vec<&'a PaletteEntry> {
    let mut ranked = entries
        .iter()
        .filter_map(|entry| {
            let text = format!("{} {}", entry.label, entry.hint);
            palette_score(query, &text).map(|score| (score, entry))
        })
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    ranked.into_iter().map(|(_, entry)| entry).collect()
}

/// A notification shown in the window's corner for a while.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub title: String,
    pub body: Option<String>,
    /// The machine it came from and the pane it is about, for a click.
    pub machine: usize,
    pub pane_id: Option<String>,
    /// A file a click opens, where it lives, and with what: the editor after
    /// another way failed, or the system's app after the editor refused it.
    pub open: Option<(String, FileOrigin, ToastOpen)>,
    pub at: std::time::Instant,
}

/// What a notification's click opens its file with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastOpen {
    Editor,
    SystemApp,
}

/// The notifications on screen, newest first.
#[derive(Clone, Debug, Default)]
pub struct Toasts {
    pub shown: Vec<Toast>,
}

impl Toasts {
    /// How long a notification stays.
    pub const LIFE: std::time::Duration = std::time::Duration::from_secs(8);
    /// How many stay at once; older ones give way.
    pub const MAX: usize = 4;

    pub fn push(&mut self, toast: Toast) {
        self.shown.insert(0, toast);
        self.shown.truncate(Self::MAX);
    }

    /// Drops the ones shown long enough. Returns whether any went.
    pub fn expire(&mut self, now: std::time::Instant) -> bool {
        let before = self.shown.len();
        self.shown
            .retain(|toast| now.duration_since(toast.at) < Self::LIFE);
        self.shown.len() != before
    }
}

/// Closing that ends processes waits for a second press on the same thing
/// within a short time, so one stray click or chord never ends them.
#[derive(Clone, Debug, Default)]
pub struct CloseGuard {
    armed: Option<(String, std::time::Instant)>,
}

impl CloseGuard {
    /// Counts as the first press on `target`, so the next press closes it.
    /// Why apart from `press`: a choice from a menu already confirms, and
    /// must not undo a first press made just before with a key.
    pub fn arm(&mut self, target: &str, now: std::time::Instant) {
        self.armed = Some((target.to_owned(), now));
    }

    /// Whether this press on `target` confirms an earlier one; otherwise it
    /// becomes the first press.
    pub fn press(
        &mut self,
        target: &str,
        now: std::time::Instant,
        within: std::time::Duration,
    ) -> bool {
        let confirmed = self
            .armed
            .as_ref()
            .is_some_and(|(armed, at)| armed == target && now.duration_since(*at) <= within);
        self.armed = if confirmed {
            None
        } else {
            Some((target.to_owned(), now))
        };
        confirmed
    }
}

/// The most matches the search results list, each with its check box.
pub const SHOWN_MATCHES: usize = 500;

/// The most files one replacement may change, as `files.replace` allows.
const MAX_REPLACE_FILES: usize = 1000;

impl Search {
    /// The files a replacement of every match reads, each once. Why refused
    /// when truncated: the matches past the limit would stay as they were.
    pub fn replace_paths(&self) -> Result<Vec<String>, String> {
        if self.searching {
            return Err("wait for the search to finish".into());
        }
        if self.truncated {
            return Err("narrow the search; it stopped at the match limit".into());
        }
        // Why refused only with some left out: replacing every match needs
        // no box, but a choice made among the shown ones would still change
        // the unshown ones, which have no box to leave them out.
        if !self.omitted.is_empty() && self.matches.len() > SHOWN_MATCHES {
            return Err(format!(
                "narrow the search to at most {SHOWN_MATCHES} matches to leave some out"
            ));
        }
        let paths: BTreeSet<_> = self.chosen().map(|m| m.path.clone()).collect();
        if paths.is_empty() {
            return Err("nothing to replace".into());
        }
        if paths.len() > MAX_REPLACE_FILES {
            return Err(format!(
                "narrow the search to at most {MAX_REPLACE_FILES} files"
            ));
        }
        Ok(paths.into_iter().collect())
    }

    /// The matches a replacement changes.
    fn chosen(&self) -> impl Iterator<Item = &FileMatch> {
        self.matches
            .iter()
            .enumerate()
            .filter(|(index, _)| !self.omitted.contains(index))
            .map(|(_, found)| found)
    }

    /// One file's change, `None` when the replacement leaves it as it is.
    pub fn plan_file(
        &self,
        replacement: &str,
        path: &str,
        revision: &str,
        text: &str,
    ) -> Result<Option<Replacement>, String> {
        let found: Vec<_> = self.chosen().filter(|m| m.path == path).collect();
        if found.iter().any(|m| m.revision != revision) {
            return Err(format!("{path} changed; search again before replacing"));
        }
        let offsets: Vec<_> = found.iter().map(|m| (m.start, m.end)).collect();
        let after = herdr::api::replace::replaced_text(
            &self.conditions.replace_query(replacement),
            text,
            &offsets,
        )?;
        if after == text {
            return Ok(None);
        }
        let change = |text: String| FileChange {
            path: path.to_owned(),
            revision: revision.to_owned(),
            text,
        };
        Ok(Some(Replacement {
            lines: changed_lines(text, &after),
            before: change(text.to_owned()),
            after: change(after),
        }))
    }
}

/// One file of a replacement, as read and as it will be written.
#[derive(Clone, Debug, PartialEq)]
pub struct Replacement {
    pub before: FileChange,
    pub after: FileChange,
    /// (line number, old line, new line) for each line that differs.
    pub lines: Vec<(usize, Option<String>, Option<String>)>,
}

/// A replacement being prepared from the files it reads, then applied.
#[derive(Clone, Debug, Default)]
pub struct ReplacePlan {
    pub replacement: String,
    /// Files still being read.
    pub waiting: BTreeSet<String>,
    pub files: Vec<Replacement>,
    pub error: Option<String>,
    /// The search generation the plan follows; a newer search drops it.
    pub generation: u64,
}

impl ReplacePlan {
    pub fn ready(&self) -> bool {
        self.waiting.is_empty() && self.error.is_none()
    }

    /// Takes one file read for the plan. Why only a file still waited for:
    /// a preview started again under the same search generation, after
    /// matches were chosen again, still gets the earlier preview's replies,
    /// and taking them too would list a file twice.
    pub fn take_read(&mut self, search: &Search, path: &str, revision: &str, text: &str) {
        if !self.waiting.remove(path) {
            return;
        }
        match search.plan_file(&self.replacement, path, revision, text) {
            Ok(Some(file)) => self.files.push(file),
            Ok(None) => {}
            Err(error) => self.error = Some(error),
        }
    }
}

/// Lines that differ between two versions, compared by position as the
/// replacement keeps the line count unless the replacement holds newlines.
pub fn changed_lines(before: &str, after: &str) -> Vec<(usize, Option<String>, Option<String>)> {
    let old: Vec<_> = before.lines().collect();
    let new: Vec<_> = after.lines().collect();
    (0..old.len().max(new.len()))
        .filter(|&index| old.get(index) != new.get(index))
        .map(|index| {
            (
                index + 1,
                old.get(index).map(|line| (*line).to_owned()),
                new.get(index).map(|line| (*line).to_owned()),
            )
        })
        .collect()
}

/// What undoing an applied replacement writes: each original text against
/// the revision the replacement left, for the files it changed.
pub fn undo_changes(
    originals: &[FileChange],
    written: &[(String, Option<String>)],
) -> Vec<FileChange> {
    written
        .iter()
        .filter_map(|(path, revision)| {
            let revision = revision.clone()?;
            let original = originals.iter().find(|change| &change.path == path)?;
            Some(FileChange {
                path: path.clone(),
                revision,
                text: original.text.clone(),
            })
        })
        .collect()
}

/// The shown space's tabs in their order.
fn shown_tabs(snapshot: &ClientShellSnapshot) -> Vec<&herdr::protocol::ClientShellTab> {
    let mut tabs = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(&tab.workspace_id) == snapshot.focused_workspace_id.as_ref())
        .collect::<Vec<_>>();
    tabs.sort_by_key(|tab| tab.number);
    tabs
}

/// The id `delta` places from `current` in `ids`, wrapping around.
fn step_from(ids: &[&str], current: Option<&str>, delta: isize) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let at = current
        .and_then(|current| ids.iter().position(|id| *id == current))
        .unwrap_or(0) as isize;
    let next = (at + delta).rem_euclid(ids.len() as isize) as usize;
    Some(ids[next].to_owned())
}

pub fn tab_step(snapshot: &ClientShellSnapshot, delta: isize) -> Option<String> {
    let tabs = shown_tabs(snapshot);
    let ids = tabs
        .iter()
        .map(|tab| tab.tab_id.as_str())
        .collect::<Vec<_>>();
    step_from(&ids, snapshot.focused_tab_id.as_deref(), delta)
}

pub fn tab_at(snapshot: &ClientShellSnapshot, index: usize) -> Option<String> {
    shown_tabs(snapshot)
        .get(index)
        .map(|tab| tab.tab_id.clone())
}

pub fn space_step(snapshot: &ClientShellSnapshot, delta: isize) -> Option<String> {
    let ids = snapshot
        .workspaces
        .iter()
        .map(|workspace| workspace.workspace_id.as_str())
        .collect::<Vec<_>>();
    step_from(&ids, snapshot.focused_workspace_id.as_deref(), delta)
}

pub fn space_at(snapshot: &ClientShellSnapshot, index: usize) -> Option<String> {
    snapshot
        .workspaces
        .get(index)
        .map(|workspace| workspace.workspace_id.clone())
}

/// The pane `delta` places from the focused one within its tab.
pub fn pane_step(snapshot: &ClientShellSnapshot, delta: isize) -> Option<String> {
    let ids = snapshot
        .panes
        .iter()
        .filter(|pane| Some(&pane.tab_id) == snapshot.focused_tab_id.as_ref())
        .map(|pane| pane.pane_id.as_str())
        .collect::<Vec<_>>();
    step_from(&ids, snapshot.focused_pane_id.as_deref(), delta)
}

/// The window's whole state.
#[derive(Default)]
pub struct Model {
    /// The pane focused before the current one, for going back to it.
    pub previous_pane: Option<String>,
    /// The document a `:wq` closes once its save succeeds.
    close_after_save: Option<String>,
    /// A pane clicked whose focus the server has not reported yet.
    requested_focus: Option<String>,
    pub snapshot: Option<ClientShellSnapshot>,
    pub surface: Option<PaneSurfaceFrame>,
    pub layer: Layer,
    pub files: FilesTree,
    pub documents: Vec<Document>,
    pub main: Option<MainTab>,
    /// The memo has a tab. Why the text is not here: the memo's editor
    /// holds it, and keeps it while the tab is closed.
    pub memo_open: bool,
    pub search: Search,
    /// The switches the next search runs with; its text comes from the
    /// inputs.
    pub search_switches: SearchConditions,
    /// Files open in preview tabs, in the order they were opened.
    pub previews: Vec<String>,
    /// A replacement of the search's matches being prepared.
    pub replace: Option<ReplacePlan>,
    /// What undoes the last applied replacement.
    pub replace_undo: Vec<FileChange>,
    pub diffs: std::collections::HashMap<String, DiffView>,
    pub status: String,
}

impl Model {
    /// A fresh model for another machine, keeping what belongs to the
    /// window: the shown layer, and the search generation. Why the
    /// generation: the server keeps one latest generation per window and
    /// answers an older search as cancelled, so counting again from zero
    /// would empty every search after coming back.
    pub fn for_another_machine(&self) -> Model {
        Model {
            layer: self.layer,
            // Why kept: the memo belongs to the window, not to a machine.
            memo_open: self.memo_open,
            search: Search {
                generation: self.search.generation,
                ..Search::default()
            },
            search_switches: self.search_switches.clone(),
            ..Model::default()
        }
    }

    /// Leaves match `index` out of the replacement, or takes it back in.
    /// Why the prepared replacement is dropped: it was read with the old
    /// choice, and applying it would change what was just left out.
    pub fn toggle_match(&mut self, index: usize) {
        if !self.search.omitted.remove(&index) {
            self.search.omitted.insert(index);
        }
        self.replace = None;
    }

    pub fn main_tab(&self) -> MainTab {
        self.main.clone().unwrap_or(MainTab::Terminals)
    }

    /// Whether the shown tab takes the whole main area. Why a document and
    /// a preview do and the rest do not: reading or editing a file wants
    /// every column, while search results and a diff are read against the
    /// agent working beside them.
    pub fn covers_terminals(&self) -> bool {
        matches!(
            self.main_tab(),
            MainTab::Document(_) | MainTab::Preview(_) | MainTab::Memo
        )
    }

    pub fn open_memo(&mut self) {
        self.memo_open = true;
        self.main = Some(MainTab::Memo);
    }

    pub fn close_memo(&mut self) {
        self.memo_open = false;
        if self.main == Some(MainTab::Memo) {
            self.main = None;
        }
    }

    /// Shows the terminals again when a document covers them, so an action
    /// on a pane is seen to happen.
    pub fn reveal_terminals(&mut self) {
        if self.covers_terminals() {
            self.main = Some(MainTab::Terminals);
        }
    }

    pub fn document(&self, path: &str) -> Option<&Document> {
        self.documents.iter().find(|document| document.path == path)
    }

    /// Whether a read of `path` from `host` is for another file than the
    /// open document, which an earlier read from elsewhere opened.
    pub fn read_is_stale(&self, path: &str, host: &FileHost) -> bool {
        self.document(path)
            .and_then(|document| document.host.as_ref())
            .is_some_and(|recorded| recorded != host)
    }

    /// A reload of `path` from `host` was read. `asked` is the text the
    /// reader chose to drop; edits typed while the read ran are kept as a
    /// conflict instead, and a document opened again from elsewhere is
    /// another file.
    pub fn apply_reload(
        &mut self,
        path: &str,
        text: String,
        revision: String,
        asked: &str,
        host: &FileHost,
    ) {
        if self.read_is_stale(path, host) {
            return;
        }
        let Some(document) = self.document_mut(path) else {
            return;
        };
        if document.text == asked {
            document.apply_reload(text, revision);
        } else {
            document.apply_read(text, revision);
        }
    }

    /// A background reread of `path` from `host` was read. A document closed
    /// meanwhile stays closed, and one opened again from elsewhere is another
    /// file.
    pub fn apply_poll(&mut self, path: &str, text: String, revision: String, host: &FileHost) {
        if self.read_is_stale(path, host) {
            return;
        }
        if let Some(document) = self.document_mut(path) {
            document.apply_read(text, revision);
        }
    }

    /// Records where `path` was read from, once.
    pub fn remember_host(&mut self, path: &str, host: FileHost) {
        if let Some(document) = self.document_mut(path) {
            document.host.get_or_insert(host);
        }
    }

    /// Records the tree root `path` was opened under, once.
    pub fn remember_tree_root(&mut self, path: &str, root: Option<String>) {
        if let Some(document) = self.document_mut(path) {
            if document.tree_root.is_none() {
                document.tree_root = root;
            }
        }
    }

    /// The tree root a browser preview of `path` serves: the one it was
    /// opened under, else the shown tree's when it is that document's space.
    pub fn preview_tree_root(&self, path: &str) -> Option<&str> {
        let document = self.document(path);
        if let Some(root) = document.and_then(|document| document.tree_root.as_deref()) {
            return Some(root);
        }
        let same_space = document
            .and_then(|document| document.workspace_id.as_deref())
            .is_none_or(|space| self.files.workspace_id.as_deref() == Some(space));
        same_space.then_some(self.files.root.as_deref()).flatten()
    }

    pub fn document_mut(&mut self, path: &str) -> Option<&mut Document> {
        self.documents
            .iter_mut()
            .find(|document| document.path == path)
    }

    /// The focused space changed, or a first snapshot arrived. Returns the
    /// workspace whose files should now be listed: the files follow the space.
    /// The pane typing goes to. Why the clicked pane first: until the
    /// server reports its focus, the snapshot still names the old pane, and
    /// a command typed right after the click would run there.
    pub fn input_pane(&self) -> Option<String> {
        self.requested_focus.clone().or_else(|| {
            self.snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.focused_pane_id.clone())
        })
    }

    pub fn request_focus(&mut self, pane_id: &str) {
        self.requested_focus = Some(pane_id.to_owned());
    }

    /// The server refused to focus `pane_id`; typing goes where it focuses.
    pub fn focus_failed(&mut self, pane_id: &str) {
        if self.requested_focus.as_deref() == Some(pane_id) {
            self.requested_focus = None;
        }
    }

    pub fn apply_snapshot(&mut self, snapshot: ClientShellSnapshot) -> Option<String> {
        if let Some(requested) = self.requested_focus.as_deref() {
            let acknowledged = snapshot.focused_pane_id.as_deref() == Some(requested);
            let gone = !snapshot.panes.iter().any(|pane| pane.pane_id == requested);
            if acknowledged || gone {
                self.requested_focus = None;
            }
        }
        let before = self
            .snapshot
            .as_ref()
            .and_then(|old| old.focused_pane_id.clone());
        if before.is_some() && before != snapshot.focused_pane_id {
            self.previous_pane = before;
        }
        let focused = snapshot.focused_workspace_id.clone();
        self.snapshot = Some(snapshot);
        if focused.is_some() && self.files.workspace_id != focused {
            self.files.reset(focused.clone());
            return focused;
        }
        None
    }

    /// Opens `path` in the main area, or brings it forward. Returns whether
    /// it still has to be read.
    pub fn open_document(&mut self, path: &str) -> bool {
        self.main = Some(MainTab::Document(path.to_owned()));
        self.document(path).is_none()
    }

    /// The first read of `path` was refused, a binary file for one: shows
    /// `previous` again instead of a tab that would wait forever, and closes
    /// a preview of it opened with the read. A document already open keeps
    /// its tab. A previous tab closed meanwhile, or a
    /// document that never loaded, gives way to the terminals: `close_*`
    /// cannot close a tab no list holds.
    pub fn fail_open(&mut self, path: &str, previous: Option<MainTab>) {
        if self.document(path).is_some() {
            return;
        }
        let showing = matches!(
            &self.main,
            Some(MainTab::Document(open) | MainTab::Preview(open)) if open == path
        );
        // A preview asked for with the read has no text to draw.
        self.previews.retain(|open| open != path);
        if !showing {
            return;
        }
        self.main = previous.filter(|tab| match tab {
            MainTab::Document(earlier) => self.document(earlier).is_some(),
            MainTab::Preview(earlier) => self.previews.contains(earlier),
            MainTab::Diff(earlier) => self.diffs.contains_key(earlier),
            MainTab::Memo => self.memo_open,
            MainTab::Terminals | MainTab::Search => true,
        });
    }

    /// The documents to read again for changes made on disk: the unedited
    /// ones, with the revision each was read at.
    pub fn documents_to_poll(&self) -> Vec<(String, String, Option<String>, Option<FileHost>)> {
        self.documents
            .iter()
            .filter(|document| !document.revision.is_empty())
            .map(|document| {
                (
                    document.path.clone(),
                    document.revision.clone(),
                    document.workspace_id.clone(),
                    document.host.clone(),
                )
            })
            .collect()
    }

    /// The file tabs in bar order: documents, then previews.
    pub fn file_tabs(&self) -> Vec<FileTab> {
        self.documents
            .iter()
            .map(|document| FileTab::Document(document.path.clone()))
            .chain(self.previews.iter().cloned().map(FileTab::Preview))
            .collect()
    }

    /// Closes the file tabs `scope` names around `keep` and shows `keep`.
    /// Documents with unsaved edits stay open: one close for many tabs is
    /// too easy to give by mistake to drop edits without a second press.
    /// A kept preview keeps its own document too, since the preview draws
    /// that document's text.
    pub fn close_file_tabs(&mut self, keep: &FileTab, scope: CloseScope) -> ClosedTabs {
        let tabs = self.file_tabs();
        let Some(index) = tabs.iter().position(|tab| tab == keep) else {
            return ClosedTabs::default();
        };
        let mut closed = ClosedTabs::default();
        for (position, tab) in tabs.iter().enumerate() {
            let source_of_keep = matches!(
                (keep, tab),
                (FileTab::Preview(shown), FileTab::Document(path)) if shown == path
            );
            let taken = !source_of_keep
                && match scope {
                    CloseScope::Others => position != index,
                    CloseScope::Right => position > index,
                };
            if !taken {
                continue;
            }
            match tab {
                FileTab::Document(path) => {
                    if self.document(path).is_some_and(Document::dirty) {
                        closed.unsaved.push(path.clone());
                    } else {
                        self.documents.retain(|document| &document.path != path);
                        closed.documents.push(path.clone());
                    }
                }
                FileTab::Preview(path) => self.previews.retain(|open| open != path),
            }
        }
        self.main = Some(keep.main_tab());
        closed
    }

    /// Closes a document tab and shows its neighbour.
    /// Shows `path` in its preview tab, opening one when it has none.
    pub fn open_preview(&mut self, path: &str) {
        if !self.previews.iter().any(|open| open == path) {
            self.previews.push(path.to_owned());
        }
        self.main = Some(MainTab::Preview(path.to_owned()));
    }

    /// Closes `path`'s preview tab, showing the neighbouring preview, or
    /// the document it previewed, when it was the one shown.
    pub fn close_preview(&mut self, path: &str) {
        let Some(index) = self.previews.iter().position(|open| open == path) else {
            return;
        };
        self.previews.remove(index);
        if self.main == Some(MainTab::Preview(path.to_owned())) {
            self.main = self
                .previews
                .get(index.min(self.previews.len().saturating_sub(1)))
                .map(|open| MainTab::Preview(open.clone()))
                .or_else(|| {
                    self.document(path)
                        .map(|document| MainTab::Document(document.path.clone()))
                });
        }
    }

    /// Closes a document, but one with unsaved edits only on a second press
    /// within `within`. Returns whether it closed.
    pub fn close_document_guarded(
        &mut self,
        path: &str,
        guard: &mut CloseGuard,
        now: std::time::Instant,
        within: std::time::Duration,
    ) -> bool {
        let dirty = self.document(path).is_some_and(Document::dirty);
        if dirty && !guard.press(&format!("document:{path}"), now, within) {
            return false;
        }
        self.close_document(path);
        true
    }

    /// `:wq`: close `path` once the save under way succeeds.
    pub fn close_after_save(&mut self, path: &str) {
        self.close_after_save = Some(path.to_owned());
    }

    pub fn save_failed(&mut self, path: &str) {
        if self.close_after_save.as_deref() == Some(path) {
            self.close_after_save = None;
        }
    }

    /// After `path` saved: closes it when a `:wq` waited for that save and
    /// nothing was typed since. Returns whether it closed.
    pub fn saved_closes(&mut self, path: &str) -> bool {
        if self.close_after_save.as_deref() != Some(path) {
            return false;
        }
        self.close_after_save = None;
        if self.document(path).is_none_or(Document::dirty) {
            return false;
        }
        self.close_document(path);
        true
    }

    pub fn close_document(&mut self, path: &str) {
        let Some(index) = self.documents.iter().position(|d| d.path == path) else {
            return;
        };
        self.documents.remove(index);
        if self.main == Some(MainTab::Document(path.to_owned())) {
            self.main = self
                .documents
                .get(index.min(self.documents.len().saturating_sub(1)))
                .map(|document| MainTab::Document(document.path.clone()));
        }
    }

    /// A read answer for `path`, opened from `workspace_id` when new.
    pub fn apply_document(
        &mut self,
        path: String,
        text: String,
        revision: String,
        workspace_id: Option<String>,
    ) {
        match self.document_mut(&path) {
            Some(document) => document.apply_read(text, revision),
            None => self.documents.push(Document {
                workspace_id,
                ..Document::new(path, text, revision)
            }),
        }
    }
}

/// The files whose path holds every word of `query`, ignoring case: those
/// with the first word in their own name first, then shorter paths.
pub fn file_matches<'a>(entries: &'a [String], query: &str, limit: usize) -> Vec<&'a str> {
    let words = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    let mut found = entries
        .iter()
        .filter_map(|entry| {
            let lower = entry.to_lowercase();
            if !words.iter().all(|word| lower.contains(word.as_str())) {
                return None;
            }
            let name = lower.rsplit('/').next().unwrap_or(&lower);
            let in_name = words
                .first()
                .is_none_or(|word| name.contains(word.as_str()));
            Some((!in_name, entry.len(), entry.as_str()))
        })
        .collect::<Vec<_>>();
    found.sort_unstable();
    found
        .into_iter()
        .take(limit)
        .map(|(_, _, entry)| entry)
        .collect()
}

/// Whether a pressed key is the one a binding names. A symbol such as `+`
/// that the keyboard types with shift matches by the character it types,
/// since the binding names the character, not the key under it.
pub fn key_matches(binding: &herdr::DirectKey, pressed: &gpui::Keystroke) -> bool {
    let held = &pressed.modifiers;
    if held.control != binding.ctrl
        || held.alt != binding.alt
        || held.platform != binding.platform
        || held.function
    {
        return false;
    }
    if pressed.key.eq_ignore_ascii_case(&binding.key) && held.shift == binding.shift {
        return true;
    }
    let symbol = binding.key.chars().count() == 1
        && !binding.key.chars().all(char::is_alphanumeric)
        && !binding.shift;
    symbol && pressed.key_char.as_deref() == Some(binding.key.as_str())
}

/// The address a clicked link leaves to this window: the server answers
/// with it unless a plugin took the link. Why only these schemes: the text
/// comes from whatever a program printed, and another scheme could start
/// an arbitrary handler on this desktop. Why not `file`: the desktop's
/// shell runs what it names (an executable, or one on a remote share), and
/// the path is the server's anyway, not this desktop's.
pub fn link_to_open(result: &herdr::api::schema::ResponseResult) -> Option<String> {
    let herdr::api::schema::ResponseResult::PaneLinkActivated {
        url: Some(url),
        handled: false,
    } = result
    else {
        return None;
    };
    let scheme = url.split_once(':')?.0.to_ascii_lowercase();
    matches!(scheme.as_str(), "http" | "https" | "mailto").then(|| url.clone())
}

/// What a key does in the prefix sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrefixStep {
    /// Not part of a sequence: the key goes on as usual.
    Pass,
    /// The prefix: wait for the next key.
    Arm,
    /// The key after the prefix runs this command.
    Run(PaletteCommand),
    /// The key after the prefix names an action this window cannot do.
    Unsupported(herdr::KeybindAction),
    /// The prefix twice: send the prefix itself to the program.
    Literal,
    /// A key after the prefix that names nothing, or escape.
    Drop,
}

/// The window's command for a built-in action, or `None` for one only the
/// terminal client has (copy mode, resize mode, detach and the like).
pub fn command_for_action(action: herdr::KeybindAction) -> Option<PaletteCommand> {
    use crate::requests::Direction::{Down, Left, Right, Up};
    use herdr::KeybindAction as A;
    use PaletteCommand as C;
    Some(match action {
        A::NewWorkspace => C::NewSpace,
        A::NewWorktree | A::OpenWorktree | A::RemoveWorktree => C::Worktrees,
        A::OpenSshWorkspace => C::OpenSsh,
        A::OpenContainerWorkspace => C::OpenContainer,
        A::OpenFiles => C::ToggleLayer,
        A::AskAi => C::Assist,
        A::Memo => C::OpenMemo,
        A::RenameWorkspace => C::RenameSpace,
        A::CloseWorkspace => C::CloseSpace,
        A::SwitchWorkspace(index) => C::SwitchSpace(index),
        A::SwitchTab(index) => C::SwitchTab(index),
        A::WorkspacePicker | A::OpenNavigator => C::GoTo,
        A::PreviousWorkspace => C::PreviousSpace,
        A::NextWorkspace => C::NextSpace,
        A::NewTab => C::NewTab,
        A::RenameTab => C::RenameTab,
        A::PreviousTab => C::PreviousTab,
        A::NextTab => C::NextTab,
        A::MoveTabPrevious => C::MoveTab(-1),
        A::MoveTabNext => C::MoveTab(1),
        A::CloseTab => C::CloseTab,
        A::RenamePane => C::RenamePane,
        A::FocusPaneLeft => C::FocusPaneToward(Left),
        A::FocusPaneDown => C::FocusPaneToward(Down),
        A::FocusPaneUp => C::FocusPaneToward(Up),
        A::FocusPaneRight => C::FocusPaneToward(Right),
        A::SwapPaneLeft => C::SwapPane(Left),
        A::SwapPaneDown => C::SwapPane(Down),
        A::SwapPaneUp => C::SwapPane(Up),
        A::SwapPaneRight => C::SwapPane(Right),
        A::SplitVertical => C::SplitRight,
        A::SplitHorizontal => C::SplitDown,
        A::ClosePane => C::ClosePane,
        A::EditScrollback => C::EditScrollback,
        A::ClearPane => C::ClearPane,
        A::Zoom => C::ToggleZoom,
        A::ResizePaneLeft => C::ResizePane(Left),
        A::ResizePaneDown => C::ResizePane(Down),
        A::ResizePaneUp => C::ResizePane(Up),
        A::ResizePaneRight => C::ResizePane(Right),
        A::CyclePaneNext => C::CyclePane(true),
        A::CyclePanePrevious => C::CyclePane(false),
        A::LastPane => C::LastPane,
        A::Help => C::Help,
        A::Settings => C::Settings,
        A::ReloadConfig => C::ReloadConfig,
        A::CommandPalette => C::OpenPalette,
        A::FocusAgent(_)
        | A::PreviousAgent
        | A::NextAgent
        | A::CopyMode
        | A::EnterResizeMode
        | A::ToggleSidebar
        | A::OpenNotificationTarget
        | A::RecordPane
        | A::AgentSessions
        | A::CheckAssumptions
        | A::RunChecks
        | A::CheckResults
        | A::Detach => return None,
    })
}

fn pressed_key(pressed: &gpui::Keystroke) -> herdr::PressedKey<'_> {
    herdr::PressedKey {
        key: &pressed.key,
        key_char: pressed.key_char.as_deref(),
        ctrl: pressed.modifiers.control,
        alt: pressed.modifiers.alt,
        shift: pressed.modifiers.shift,
        platform: pressed.modifiers.platform,
    }
}

/// Where a key falls in the prefix sequence, `armed` after a prefix. The
/// order after the prefix follows the terminal client: built-in actions,
/// then custom commands, then the numbered ones.
pub fn prefix_step(
    armed: bool,
    snapshot: &ClientShellSnapshot,
    pressed: &gpui::Keystroke,
) -> PrefixStep {
    let profile = snapshot.server_keybindings_toml.as_deref();
    let is_prefix = herdr::prefix_keys(profile)
        .iter()
        .any(|key| key_matches(key, pressed));
    if !armed {
        return if is_prefix {
            PrefixStep::Arm
        } else {
            PrefixStep::Pass
        };
    }
    if is_prefix {
        return PrefixStep::Literal;
    }
    if pressed.key == "escape" {
        return PrefixStep::Drop;
    }
    let key = pressed_key(pressed);
    let run = |action: herdr::KeybindAction| match command_for_action(action) {
        Some(command) => PrefixStep::Run(command),
        None => PrefixStep::Unsupported(action),
    };
    if let Some(action) = herdr::prefix_action(profile, &key) {
        return run(action);
    }
    let custom = snapshot.commands.iter().find(|command| {
        command
            .binding_labels
            .iter()
            .filter_map(|label| herdr::prefix_key(label))
            .any(|binding| key_matches(&binding, pressed))
    });
    if let Some(command) = custom {
        return PrefixStep::Run(PaletteCommand::Custom(command.command_id.clone()));
    }
    herdr::prefix_indexed_action(profile, &key)
        .map(run)
        .unwrap_or(PrefixStep::Drop)
}

/// The custom command whose key, pressed without the prefix, this is.
pub fn custom_command_for(
    snapshot: &ClientShellSnapshot,
    pressed: &gpui::Keystroke,
) -> Option<String> {
    snapshot
        .commands
        .iter()
        .find(|command| {
            command
                .binding_labels
                .iter()
                .filter_map(|label| herdr::direct_key(label))
                .any(|binding| key_matches(&binding, pressed))
        })
        .map(|command| command.command_id.clone())
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use herdr::protocol::{ClientShellPane, ClientShellTab};

    pub(crate) fn workspace(id: &str, label: &str, focused: bool) -> ClientShellWorkspace {
        ClientShellWorkspace {
            workspace_id: id.into(),
            active_tab_id: format!("tab_{id}"),
            new_workspace_cwd: "/".into(),
            number: 1,
            label: label.into(),
            custom_label: false,
            branch: Some("main".into()),
            git_ahead_behind: None,
            tokens: Vec::new(),
            worktree: None,
            focused,
            agent_status: AgentStatus::Idle,
            pane_git: None,
            recording: None,
        }
    }

    pub(crate) fn agent(
        pane: &str,
        workspace: &str,
        name: &str,
        status: AgentStatus,
        seq: u64,
    ) -> ClientShellAgent {
        ClientShellAgent {
            pane_id: pane.into(),
            workspace_id: workspace.into(),
            tab_id: format!("tab_{workspace}"),
            name: Some(name.into()),
            display_agent: None,
            agent: None,
            title: None,
            terminal_title: None,
            terminal_title_stripped: None,
            agent_status: status,
            state_change_seq: seq,
            state_labels: Vec::new(),
            tokens: Vec::new(),
            focused: false,
        }
    }

    pub(crate) fn pane(id: &str, workspace: &str) -> ClientShellPane {
        ClientShellPane {
            pane_id: id.into(),
            workspace_id: workspace.into(),
            tab_id: format!("tab_{workspace}"),
            label: None,
            cwd: None,
            foreground_cwd: None,
            focused: true,
            right_click_passthrough: false,
            container: None,
            ssh_host: None,
            disconnected: None,
            recording: None,
        }
    }

    pub(crate) fn snapshot() -> ClientShellSnapshot {
        ClientShellSnapshot {
            boot_id: "boot".into(),
            revision: 1,
            config_diagnostic: None,
            product_announcement: None,
            update_available: None,
            update_install_command: String::new(),
            server_keybindings_toml: None,
            latest_release_notes_available: false,
            integration_updates_available: false,
            worktree_directory: String::new(),
            release_notes: None,
            focused_workspace_id: Some("a".into()),
            focused_tab_id: Some("tab_a".into()),
            focused_pane_id: Some("pa".into()),
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: String::new(),
            agent_view_label: None,
            agent_order: Vec::new(),
            workspaces: vec![workspace("a", "alpha", true), workspace("b", "beta", false)],
            tabs: ["a", "b"]
                .into_iter()
                .map(|id| ClientShellTab {
                    tab_id: format!("tab_{id}"),
                    workspace_id: id.into(),
                    number: 1,
                    label: "1".into(),
                    custom_label: false,
                    zoomed: false,
                    focused: id == "a",
                    agent_status: AgentStatus::Idle,
                })
                .collect(),
            panes: vec![pane("pa", "a"), pane("pb", "b")],
            agents: vec![
                agent("p1", "a", "first", AgentStatus::Idle, 1),
                agent("p2", "a", "second", AgentStatus::Blocked, 2),
                agent("p3", "b", "third", AgentStatus::Blocked, 3),
            ],
            commands: Vec::new(),
            agent_usage: Vec::new(),
            session_recording: None,
        }
    }

    pub(crate) fn entry(name: &str, kind: DirectoryEntryKind) -> DirectoryEntry {
        DirectoryEntry {
            name: name.into(),
            kind,
            target_kind: None,
            size: None,
            mtime: None,
            hidden: false,
            ignored: Some(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;

    fn found(path: &str, revision: &str, start: usize, end: usize) -> FileMatch {
        FileMatch {
            path: path.into(),
            revision: revision.into(),
            start,
            end,
            line: 1,
            text: String::new(),
            matched: String::new(),
            replacement: None,
            context: None,
        }
    }

    fn searched(matches: Vec<FileMatch>) -> Search {
        Search {
            conditions: SearchConditions {
                query: "foo".into(),
                ..SearchConditions::default()
            },
            matches,
            ..Search::default()
        }
    }

    #[test]
    fn stepping_through_tabs_spaces_and_panes_wraps_around_and_counts_from_one_place() {
        let mut snapshot = tests_support::snapshot();
        snapshot.tabs.push(herdr::protocol::ClientShellTab {
            tab_id: "tab_a2".into(),
            number: 2,
            focused: false,
            ..snapshot.tabs[0].clone()
        });
        snapshot.panes.push(tests_support::pane("pa2", "a"));
        assert_eq!(tab_step(&snapshot, 1).as_deref(), Some("tab_a2"));
        assert_eq!(tab_step(&snapshot, -1).as_deref(), Some("tab_a2"), "wraps");
        assert_eq!(tab_at(&snapshot, 1).as_deref(), Some("tab_a2"));
        assert_eq!(tab_at(&snapshot, 2), None, "only the shown space's tabs");
        assert_eq!(space_step(&snapshot, 1).as_deref(), Some("b"));
        assert_eq!(space_step(&snapshot, -1).as_deref(), Some("b"));
        assert_eq!(space_at(&snapshot, 0).as_deref(), Some("a"));
        assert_eq!(pane_step(&snapshot, 1).as_deref(), Some("pa2"));
        assert_eq!(pane_step(&snapshot, 2).as_deref(), Some("pa"));

        let mut model = Model::default();
        model.apply_snapshot(snapshot.clone());
        assert_eq!(model.previous_pane, None);
        snapshot.focused_pane_id = Some("pa2".into());
        model.apply_snapshot(snapshot);
        assert_eq!(model.previous_pane.as_deref(), Some("pa"));
    }

    #[test]
    fn write_and_quit_closes_only_after_its_save_succeeds_with_nothing_newer() {
        let mut model = Model::default();
        model
            .documents
            .push(Document::new("/a".into(), "one".into(), "r1".into()));
        model.main = Some(MainTab::Document("/a".into()));
        model.close_after_save("/a");
        assert!(!model.saved_closes("/b"), "another file's save");
        model.document_mut("/a").unwrap().text = "two".into();
        assert!(
            !model.saved_closes("/a"),
            "edits newer than the save keep the document open"
        );
        model.close_after_save("/a");
        model
            .document_mut("/a")
            .unwrap()
            .apply_saved("two".into(), "r2".into());
        assert!(model.saved_closes("/a"));
        assert!(model.document("/a").is_none());
        model.close_after_save("/a");
        model.save_failed("/a");
        assert!(!model.saved_closes("/a"), "a failed save forgets the close");
    }

    #[test]
    fn a_full_page_document_gives_way_when_the_terminals_are_acted_on() {
        use PaletteCommand as C;
        assert!(C::NewTab.acts_on_terminals());
        assert!(C::FocusPaneToward(crate::requests::Direction::Left).acts_on_terminals());
        assert!(C::Custom("x".into()).acts_on_terminals());
        assert!(!C::Save.acts_on_terminals());
        assert!(!C::ToggleLayer.acts_on_terminals());
        let mut model = Model {
            main: Some(MainTab::Document("a.rs".into())),
            ..Model::default()
        };
        assert!(model.covers_terminals());
        model.reveal_terminals();
        assert_eq!(model.main_tab(), MainTab::Terminals);
        model.main = Some(MainTab::Search);
        assert!(
            !model.covers_terminals(),
            "results stay beside the terminals"
        );
        model.reveal_terminals();
        assert_eq!(model.main_tab(), MainTab::Search);
    }

    #[test]
    fn a_clicked_link_opens_here_only_when_no_plugin_took_it_and_its_scheme_is_safe() {
        use herdr::api::schema::ResponseResult;
        let answer = |url: &str, handled| ResponseResult::PaneLinkActivated {
            url: Some(url.into()),
            handled,
        };
        assert_eq!(
            link_to_open(&answer("https://example.com/a", false)).as_deref(),
            Some("https://example.com/a")
        );
        assert_eq!(link_to_open(&answer("https://example.com", true)), None);
        assert_eq!(link_to_open(&answer("javascript:alert(1)", false)), None);
        assert_eq!(
            link_to_open(&answer("file://server/share/run.exe", false)),
            None,
            "a file link could start a program on this desktop"
        );
        assert_eq!(link_to_open(&answer("no scheme", false)), None);
        assert_eq!(
            link_to_open(&ResponseResult::PaneLinkActivated {
                url: None,
                handled: false
            }),
            None
        );
    }

    #[test]
    fn a_refused_first_read_shows_the_previous_tab_again() {
        let mut model = Model {
            main: Some(MainTab::Terminals),
            ..Model::default()
        };
        let previous = model.main.clone();

        assert!(model.open_document("/repo/app.bin"));
        model.fail_open("/repo/app.bin", previous);

        assert_eq!(model.main, Some(MainTab::Terminals));
        assert!(model.document("/repo/app.bin").is_none());
    }

    #[test]
    fn two_refused_first_reads_end_on_the_terminals() {
        let mut model = Model {
            main: Some(MainTab::Terminals),
            ..Model::default()
        };
        let before_a = model.main.clone();
        model.open_document("/repo/a.bin");
        let before_b = model.main.clone();
        model.open_document("/repo/b.bin");

        model.fail_open("/repo/a.bin", before_a);
        model.fail_open("/repo/b.bin", before_b);

        assert_eq!(model.main_tab(), MainTab::Terminals);
    }

    #[test]
    fn a_preview_asked_for_before_a_refused_first_read_closes() {
        let mut model = Model {
            main: Some(MainTab::Terminals),
            ..Model::default()
        };
        let previous = model.main.clone();
        assert!(model.open_document("/repo/big.patch"));
        model.open_preview("/repo/big.patch");
        model.fail_open("/repo/big.patch", previous);
        assert_eq!(model.main_tab(), MainTab::Terminals);
        assert!(model.previews.is_empty());
    }

    #[test]
    fn a_refused_first_read_closes_its_preview_even_when_not_shown() {
        let mut model = Model::default();
        let previous = model.main.clone();
        model.open_document("/repo/big.patch");
        model.open_preview("/repo/big.patch");
        model.open_preview("/repo/a.png");
        model.fail_open("/repo/big.patch", previous);
        assert_eq!(model.previews, ["/repo/a.png"]);
        assert_eq!(model.main, Some(MainTab::Preview("/repo/a.png".into())));
    }

    #[test]
    fn a_preview_closed_while_the_read_ran_is_not_restored() {
        let mut model = Model::default();
        model.open_preview("/repo/README.md");
        let previous = model.main.clone();
        model.open_document("/repo/app.bin");
        model.previews.clear();

        model.fail_open("/repo/app.bin", previous);

        assert_eq!(model.main_tab(), MainTab::Terminals);
    }

    #[test]
    fn a_refused_reread_keeps_the_open_document() {
        let mut model = Model::default();
        model.open_document("/repo/a.txt");
        model.apply_document("/repo/a.txt".into(), "a".into(), "r".into(), None);

        model.fail_open("/repo/a.txt", None);

        assert_eq!(model.main, Some(MainTab::Document("/repo/a.txt".into())));
    }

    #[test]
    fn the_memo_tab_covers_the_terminals_and_closing_it_shows_them_again() {
        let mut model = Model::default();
        model.open_memo();
        assert!(model.memo_open);
        assert_eq!(model.main_tab(), MainTab::Memo);
        assert!(model.covers_terminals());

        model.close_memo();
        assert!(!model.memo_open);
        assert_eq!(model.main_tab(), MainTab::Terminals);
    }

    #[test]
    fn closing_the_memo_from_another_tab_keeps_that_tab_shown() {
        let mut model = Model::default();
        model.open_memo();
        model.main = Some(MainTab::Search);
        model.close_memo();
        assert_eq!(model.main, Some(MainTab::Search));
    }

    #[test]
    fn the_memo_tab_stays_open_on_another_machine() {
        let mut model = Model::default();
        model.open_memo();
        assert!(model.for_another_machine().memo_open);
    }

    #[test]
    fn the_palette_opens_and_copies_the_memo() {
        let entries = palette_entries(None);
        for command in [PaletteCommand::OpenMemo, PaletteCommand::CopyMemo] {
            assert!(entries.iter().any(|entry| entry.command == command));
        }
    }

    #[test]
    fn the_palette_ranks_agents_across_spaces_after_the_actions() {
        let entries = palette_entries(Some(&snapshot()));
        let agents = entries
            .iter()
            .filter_map(|entry| match &entry.command {
                PaletteCommand::FocusAgent(pane) => Some(pane.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(agents, ["p3", "p2", "p1"], "blocked first, newest first");
        assert!(entries
            .iter()
            .any(|entry| entry.command == PaletteCommand::FocusSpace("b".into())));
        assert!(matches!(entries[0].command, PaletteCommand::ToggleLayer));
        assert!(entries
            .iter()
            .any(|entry| entry.command == PaletteCommand::ToggleZoom));
        for command in [
            PaletteCommand::GoToFile,
            PaletteCommand::JumpToPrompt(false),
            PaletteCommand::JumpToPrompt(true),
            PaletteCommand::SelectCommandOutput,
            PaletteCommand::ClearPane,
        ] {
            assert!(entries.iter().any(|entry| entry.command == command));
        }
        let mut with_command = snapshot();
        with_command
            .commands
            .push(herdr::protocol::ClientShellCommand {
                command_id: "deploy".into(),
                binding_label: "prefix+D".into(),
                binding_labels: Vec::new(),
                action: herdr::protocol::ClientShellCommandAction::Shell,
                description: Some("Deploy the app".into()),
            });
        assert!(palette_entries(Some(&with_command)).iter().any(|entry| {
            entry.command == PaletteCommand::Custom("deploy".into())
                && entry.label == "Deploy the app"
        }));
    }

    fn pressed(key: &str, key_char: Option<&str>, control: bool, shift: bool) -> gpui::Keystroke {
        gpui::Keystroke {
            modifiers: gpui::Modifiers {
                control,
                shift,
                ..Default::default()
            },
            key: key.into(),
            key_char: key_char.map(str::to_owned),
        }
    }

    #[test]
    fn another_machine_starts_fresh_but_keeps_the_layer_and_the_search_generation() {
        let mut model = Model {
            layer: Layer::Files,
            ..Model::default()
        };
        model.search.generation = 7;
        model.search.conditions.query = "fn".into();
        model.status = "old".into();
        let next = model.for_another_machine();
        assert_eq!(next.layer, Layer::Files);
        assert_eq!(
            next.search.generation, 7,
            "the server drops a search older than one it has seen"
        );
        assert!(next.search.conditions.query.is_empty());
        assert!(next.status.is_empty());
    }

    #[test]
    fn files_match_every_word_and_names_come_before_folders() {
        let entries: Vec<String> = [
            "src/app/render.rs",
            "docs/render/notes.md",
            "src/render.rs",
            "README.md",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            file_matches(&entries, "render", 10),
            ["src/render.rs", "src/app/render.rs", "docs/render/notes.md"]
        );
        assert_eq!(
            file_matches(&entries, "APP rend", 10),
            ["src/app/render.rs"]
        );
        assert_eq!(file_matches(&entries, "render", 1), ["src/render.rs"]);
        assert_eq!(
            file_matches(&entries, "", 2).len(),
            2,
            "no words lists the first files"
        );
    }

    #[test]
    fn the_prefix_runs_the_next_key_s_built_in_or_custom_action_and_twice_sends_itself() {
        use PaletteCommand as C;
        let mut with = snapshot();
        with.server_keybindings_toml = Some("[keys]\nprefix = \"ctrl+a\"\n".into());
        let ctrl_a = pressed("a", None, true, false);
        let key = |name: &'static str| pressed(name, Some(name), false, false);
        assert_eq!(prefix_step(false, &with, &ctrl_a), PrefixStep::Arm);
        assert_eq!(prefix_step(false, &with, &key("c")), PrefixStep::Pass);
        assert_eq!(
            prefix_step(true, &with, &key("c")),
            PrefixStep::Run(C::NewTab)
        );
        assert_eq!(
            prefix_step(true, &with, &key("v")),
            PrefixStep::Run(C::SplitRight)
        );
        assert_eq!(
            prefix_step(true, &with, &key("h")),
            PrefixStep::Run(C::FocusPaneToward(crate::requests::Direction::Left))
        );
        assert_eq!(
            prefix_step(true, &with, &key("3")),
            PrefixStep::Run(C::SwitchTab(2))
        );
        assert_eq!(
            prefix_step(true, &with, &key("q")),
            PrefixStep::Unsupported(herdr::KeybindAction::Detach),
            "an action this window has no way to do is said so, not typed"
        );
        with.commands.push(herdr::protocol::ClientShellCommand {
            command_id: "lazygit".into(),
            binding_label: "prefix+y".into(),
            binding_labels: vec!["prefix+y".into()],
            action: herdr::protocol::ClientShellCommandAction::Pane,
            description: None,
        });
        assert_eq!(
            prefix_step(true, &with, &key("y")),
            PrefixStep::Run(C::Custom("lazygit".into()))
        );
        assert_eq!(prefix_step(true, &with, &ctrl_a), PrefixStep::Literal);
        assert_eq!(prefix_step(true, &with, &key("escape")), PrefixStep::Drop);
        assert_eq!(prefix_step(true, &with, &key("u")), PrefixStep::Drop);
    }

    #[test]
    fn every_built_in_action_maps_to_a_command_or_is_named_unsupported() {
        use herdr::KeybindAction as A;
        assert_eq!(
            command_for_action(A::NewWorkspace),
            Some(PaletteCommand::NewSpace)
        );
        assert_eq!(
            command_for_action(A::SwitchWorkspace(0)),
            Some(PaletteCommand::SwitchSpace(0))
        );
        assert_eq!(command_for_action(A::CopyMode), None);
        assert_eq!(command_for_action(A::CheckAssumptions), None);
        assert_eq!(command_for_action(A::RunChecks), None);
        assert_eq!(command_for_action(A::CheckResults), None);
        assert_eq!(command_for_action(A::Memo), Some(PaletteCommand::OpenMemo));
    }

    #[test]
    fn a_custom_command_runs_from_its_direct_key_but_not_from_a_prefix_key() {
        let mut with = snapshot();
        for (id, labels) in [
            ("deploy", vec!["ctrl+shift+d"]),
            ("lint", vec!["prefix+l", "ctrl++"]),
        ] {
            with.commands.push(herdr::protocol::ClientShellCommand {
                command_id: id.into(),
                binding_label: labels.join(" / "),
                binding_labels: labels.into_iter().map(str::to_owned).collect(),
                action: herdr::protocol::ClientShellCommandAction::Shell,
                description: None,
            });
        }
        assert_eq!(
            custom_command_for(&with, &pressed("d", Some("D"), true, true)).as_deref(),
            Some("deploy")
        );
        assert_eq!(
            custom_command_for(&with, &pressed("d", Some("d"), true, false)),
            None
        );
        assert_eq!(
            custom_command_for(&with, &pressed("l", Some("l"), false, false)),
            None
        );
        assert_eq!(
            custom_command_for(&with, &pressed("=", Some("+"), true, true)).as_deref(),
            Some("lint"),
            "a symbol typed with shift matches by the character it types"
        );
    }

    #[test]
    fn the_palette_steps_copies_and_names_each_layout_marking_the_shown_one() {
        use crate::layouts::store::Choice;
        let choices = vec![
            Choice {
                name: "default".into(),
                title: "Herdr".into(),
                from_plugin: false,
            },
            Choice {
                name: "a.review".into(),
                title: "Review".into(),
                from_plugin: true,
            },
        ];
        let entries = layout_palette_entries(&choices, "default");
        let rows: Vec<_> = entries
            .iter()
            .map(|entry| {
                (
                    entry.label.as_str(),
                    entry.hint.as_str(),
                    entry.command.clone(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                ("Next layout", "Ctrl+Alt+L", PaletteCommand::NextLayout),
                ("Copy this layout to edit", "", PaletteCommand::CopyLayout),
                ("Edit this layout on screen", "", PaletteCommand::EditLayout),
                (
                    "Layout: Herdr",
                    "shown",
                    PaletteCommand::ChooseLayout("default".into())
                ),
                (
                    "Layout: Review",
                    "plugin",
                    PaletteCommand::ChooseLayout("a.review".into())
                ),
            ]
        );
    }

    #[test]
    fn the_palette_lists_other_machines_and_their_agents() {
        let other = snapshot();
        let machines = vec![
            (0, "local".to_owned(), None),
            (1, "build".to_owned(), Some(&other)),
            (2, "gpu".to_owned(), None),
        ];
        let entries = machine_palette_entries(&machines, 0);
        let commands = entries
            .iter()
            .map(|entry| &entry.command)
            .collect::<Vec<_>>();
        assert_eq!(commands[0], &PaletteCommand::SwitchMachine(1));
        assert_eq!(commands[1], &PaletteCommand::FocusAgentOn(1, "p3".into()));
        assert_eq!(commands.last(), Some(&&PaletteCommand::SwitchMachine(2)));
        assert!(entries
            .iter()
            .all(|entry| entry.command != PaletteCommand::SwitchMachine(0)));
        assert!(entries[1].hint.contains("build"));
    }

    #[test]
    fn the_palette_matches_in_order_and_ranks_starts_first() {
        let entries = vec![
            action(
                "Split the focused pane down",
                "Ctrl+Shift+J",
                PaletteCommand::SplitDown,
            ),
            action(
                "Space split-work",
                "",
                PaletteCommand::FocusSpace("w".into()),
            ),
            action("New space", "", PaletteCommand::NewSpace),
        ];
        let labels = |query: &str| {
            palette_filter(query, &entries)
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels("split"),
            ["Split the focused pane down", "Space split-work"]
        );
        assert_eq!(labels("nsp"), ["New space"]);
        assert_eq!(labels("split d")[0], "Split the focused pane down");
        assert_eq!(labels("SPACE"), ["Space split-work", "New space"]);
        assert_eq!(labels("").len(), 3);
        assert!(labels("zzz").is_empty());
    }

    fn opened(model: &mut Model, documents: &[&str], previews: &[&str]) {
        for path in documents {
            model
                .documents
                .push(Document::new((*path).into(), String::new(), String::new()));
        }
        for path in previews {
            model.open_preview(path);
        }
    }

    #[test]
    fn file_tabs_follow_the_bar_documents_first_then_previews() {
        let mut model = Model::default();
        opened(&mut model, &["/r/a.rs", "/r/b.rs"], &["/r/c.md"]);
        assert_eq!(
            model.file_tabs(),
            [
                FileTab::Document("/r/a.rs".into()),
                FileTab::Document("/r/b.rs".into()),
                FileTab::Preview("/r/c.md".into()),
            ]
        );
    }

    #[test]
    fn closing_the_others_keeps_only_the_clicked_tab_and_shows_it() {
        let mut model = Model::default();
        opened(
            &mut model,
            &["/r/a.rs", "/r/b.rs"],
            &["/r/c.md", "/r/d.png"],
        );
        model.main = Some(MainTab::Terminals);
        let closed = model.close_file_tabs(&FileTab::Preview("/r/c.md".into()), CloseScope::Others);
        assert_eq!(closed.documents, ["/r/a.rs", "/r/b.rs"]);
        assert!(closed.unsaved.is_empty());
        assert_eq!(model.file_tabs(), [FileTab::Preview("/r/c.md".into())]);
        assert_eq!(model.main_tab(), MainTab::Preview("/r/c.md".into()));
    }

    #[test]
    fn closing_to_the_right_spans_documents_and_previews_in_bar_order() {
        let mut model = Model::default();
        opened(&mut model, &["/r/a.rs", "/r/b.rs", "/r/c.rs"], &["/r/d.md"]);
        let closed = model.close_file_tabs(&FileTab::Document("/r/b.rs".into()), CloseScope::Right);
        assert_eq!(closed.documents, ["/r/c.rs"]);
        assert_eq!(
            model.file_tabs(),
            [
                FileTab::Document("/r/a.rs".into()),
                FileTab::Document("/r/b.rs".into()),
            ]
        );
        assert_eq!(model.main_tab(), MainTab::Document("/r/b.rs".into()));
    }

    #[test]
    fn closing_many_tabs_keeps_documents_with_unsaved_edits() {
        let mut model = Model::default();
        opened(&mut model, &["/r/a.rs", "/r/b.rs"], &["/r/c.md"]);
        model.documents[1].text = "edited".into();
        let closed = model.close_file_tabs(&FileTab::Document("/r/a.rs".into()), CloseScope::Right);
        assert_eq!(closed.unsaved, ["/r/b.rs"]);
        assert!(closed.documents.is_empty());
        assert_eq!(
            model.file_tabs(),
            [
                FileTab::Document("/r/a.rs".into()),
                FileTab::Document("/r/b.rs".into()),
            ]
        );
    }

    #[test]
    fn closing_others_from_a_preview_keeps_the_document_it_shows() {
        let mut model = Model::default();
        opened(&mut model, &["/r/a.md", "/r/b.rs"], &["/r/a.md"]);
        let closed = model.close_file_tabs(&FileTab::Preview("/r/a.md".into()), CloseScope::Others);
        assert_eq!(closed.documents, ["/r/b.rs"]);
        assert!(model.document("/r/a.md").is_some());
        assert_eq!(model.main_tab(), MainTab::Preview("/r/a.md".into()));
    }

    #[test]
    fn closing_around_a_tab_that_is_gone_changes_nothing() {
        let mut model = Model::default();
        opened(&mut model, &["/r/a.rs"], &["/r/c.md"]);
        let closed = model.close_file_tabs(&FileTab::Preview("/r/x.md".into()), CloseScope::Others);
        assert!(closed.documents.is_empty() && closed.unsaved.is_empty());
        assert_eq!(model.file_tabs().len(), 2);
    }

    #[test]
    fn a_preview_opens_once_in_its_own_tab_and_closing_shows_a_neighbour() {
        let mut model = Model::default();
        model.open_preview("/r/a.md");
        model.open_preview("/r/b.png");
        model.open_preview("/r/a.md");
        assert_eq!(model.previews, ["/r/a.md", "/r/b.png"]);
        assert_eq!(model.main_tab(), MainTab::Preview("/r/a.md".into()));

        model.close_preview("/r/a.md");
        assert_eq!(model.main_tab(), MainTab::Preview("/r/b.png".into()));
        model.documents.push(Document::new(
            "/r/b.png".into(),
            String::new(),
            String::new(),
        ));
        model.close_preview("/r/b.png");
        assert_eq!(
            model.main_tab(),
            MainTab::Document("/r/b.png".into()),
            "the last preview gives way to its document"
        );
        model.open_preview("/r/c.md");
        model.main = Some(MainTab::Terminals);
        model.close_preview("/r/c.md");
        assert_eq!(
            model.main_tab(),
            MainTab::Terminals,
            "a hidden preview leaves the view alone"
        );
    }

    #[test]
    fn notifications_stack_newest_first_and_leave_after_a_while() {
        let start = std::time::Instant::now();
        let toast = |title: &str, at| Toast {
            title: title.into(),
            body: None,
            machine: 0,
            pane_id: None,
            open: None,
            at,
        };
        let mut toasts = Toasts::default();
        for index in 0..6 {
            toasts.push(toast(&format!("t{index}"), start));
        }
        let titles = toasts
            .shown
            .iter()
            .map(|t| t.title.as_str())
            .collect::<Vec<_>>();
        assert_eq!(titles, ["t5", "t4", "t3", "t2"]);
        toasts.push(toast("late", start + Toasts::LIFE));
        assert!(!toasts.expire(start + Toasts::LIFE / 2));
        assert!(toasts.expire(start + Toasts::LIFE));
        assert_eq!(toasts.shown.len(), 1);
        assert_eq!(toasts.shown[0].title, "late");
    }

    #[test]
    fn a_folded_space_hides_its_agents_and_keeps_its_row() {
        let rows = space_rows(&snapshot());
        let folded = std::collections::HashSet::from(["a".to_owned()]);
        let labels = without_folded_agents(rows, &folded)
            .iter()
            .map(|row| match row {
                SpaceRow::Space { label, .. }
                | SpaceRow::Agent { label, .. }
                | SpaceRow::View { label } => label.clone(),
            })
            .collect::<Vec<_>>();
        assert_eq!(labels, ["alpha", "beta", "third"]);
    }

    #[test]
    fn closing_needs_a_second_press_on_the_same_target_in_time() {
        let mut guard = CloseGuard::default();
        let start = std::time::Instant::now();
        let within = std::time::Duration::from_secs(2);
        assert!(!guard.press("tab:t1", start, within));
        assert!(
            !guard.press("tab:t2", start, within),
            "another target starts over"
        );
        assert!(guard.press("tab:t2", start + within / 2, within));
        assert!(!guard.press("tab:t2", start + within, within), "used up");
        assert!(
            !guard.press("tab:t2", start + within * 3, within),
            "too late"
        );
        guard.press("pane:p1", start, within);
        guard.arm("pane:p1", start);
        assert!(
            guard.press("pane:p1", start, within),
            "an armed target closes on its press"
        );
    }

    #[test]
    fn a_replacement_reads_each_matched_file_once() {
        let search = searched(vec![
            found("/r/b", "1", 0, 3),
            found("/r/a", "1", 0, 3),
            found("/r/b", "1", 8, 11),
        ]);
        assert_eq!(search.replace_paths().unwrap(), ["/r/a", "/r/b"]);
    }

    #[test]
    fn a_truncated_or_running_search_cannot_be_replaced() {
        let mut search = searched(vec![found("/r/a", "1", 0, 3)]);
        search.truncated = true;
        assert!(search.replace_paths().is_err());
        search.truncated = false;
        search.searching = true;
        assert!(search.replace_paths().is_err());
        assert!(searched(Vec::new()).replace_paths().is_err());
    }

    #[test]
    fn a_file_plan_replaces_its_matches_and_lists_the_changed_lines() {
        let search = searched(vec![found("/r/a", "7", 4, 7)]);
        let plan = search
            .plan_file("bar", "/r/a", "7", "one\nfoo\nthree\n")
            .unwrap()
            .expect("a change");
        assert_eq!(plan.after.text, "one\nbar\nthree\n");
        assert_eq!(plan.after.revision, "7");
        assert_eq!(plan.before.text, "one\nfoo\nthree\n");
        assert_eq!(
            plan.lines,
            [(2, Some("foo".to_owned()), Some("bar".to_owned()))]
        );
    }

    #[test]
    fn a_left_out_match_stays_and_a_file_with_none_chosen_is_not_read() {
        let mut search = searched(vec![
            found("/r/a", "7", 0, 3),
            found("/r/a", "7", 4, 7),
            found("/r/b", "1", 0, 3),
        ]);
        search.omitted.insert(0);
        search.omitted.insert(2);
        assert_eq!(search.replace_paths().unwrap(), ["/r/a"]);
        let plan = search
            .plan_file("bar", "/r/a", "7", "foo foo")
            .unwrap()
            .expect("a change");
        assert_eq!(plan.after.text, "foo bar");
        search.omitted.insert(1);
        assert!(
            search.replace_paths().is_err(),
            "nothing is left to replace"
        );
    }

    #[test]
    fn a_file_read_twice_for_one_preview_is_listed_once() {
        let search = searched(vec![found("/r/a", "1", 0, 3)]);
        let mut plan = ReplacePlan {
            replacement: "bar".into(),
            waiting: ["/r/a".to_owned()].into(),
            ..ReplacePlan::default()
        };
        plan.take_read(&search, "/r/a", "1", "foo");
        plan.take_read(&search, "/r/a", "1", "foo");
        assert_eq!(plan.files.len(), 1);
        assert!(plan.ready());
    }

    #[test]
    fn leaving_matches_out_needs_every_match_shown() {
        let many: Vec<_> = (0..=SHOWN_MATCHES)
            .map(|index| found(&format!("/r/{index}"), "1", 0, 3))
            .collect();
        let mut search = searched(many);
        assert!(search.replace_paths().is_ok(), "every match is replaced");
        search.omitted.insert(0);
        assert!(search.replace_paths().is_err());
        search.matches.pop();
        assert!(search.replace_paths().is_ok());
    }

    #[test]
    fn a_replacement_finds_matches_under_the_conditions_they_were_found_with() {
        let mut search = searched(vec![found("/r/a", "7", 0, 3), found("/r/a", "7", 4, 7)]);
        search.conditions = SearchConditions {
            query: "f(o+)".into(),
            regex: true,
            case_sensitive: true,
            ..SearchConditions::default()
        };
        let plan = search
            .plan_file("b$1", "/r/a", "7", "foo foo Foo")
            .unwrap()
            .expect("a change");
        assert_eq!(plan.after.text, "boo boo Foo");
    }

    #[test]
    fn choosing_matches_again_drops_the_prepared_replacement() {
        let mut model = Model {
            search: searched(vec![found("/r/a", "7", 0, 3)]),
            replace: Some(ReplacePlan::default()),
            ..Model::default()
        };
        model.toggle_match(0);
        assert!(model.search.omitted.contains(&0));
        assert!(model.replace.is_none());
        model.replace = Some(ReplacePlan::default());
        model.toggle_match(0);
        assert!(model.search.omitted.is_empty());
        assert!(model.replace.is_none());
    }

    #[test]
    fn a_file_changed_since_the_search_is_refused() {
        let search = searched(vec![found("/r/a", "7", 0, 3)]);
        assert!(search.plan_file("x", "/r/a", "8", "foo").is_err());
        assert_eq!(search.plan_file("foo", "/r/a", "7", "foo").unwrap(), None);
    }

    #[test]
    fn undo_writes_the_originals_against_the_new_revisions() {
        let originals = vec![FileChange {
            path: "/r/a".into(),
            revision: "1".into(),
            text: "old".into(),
        }];
        let undo = undo_changes(
            &originals,
            &[("/r/a".into(), Some("2".into())), ("/r/b".into(), None)],
        );
        assert_eq!(
            undo,
            [FileChange {
                path: "/r/a".into(),
                revision: "2".into(),
                text: "old".into(),
            }]
        );
    }

    #[test]
    fn agents_are_listed_under_their_space_most_urgent_first() {
        let rows = space_rows(&snapshot());
        let labels = rows
            .iter()
            .map(|row| match row {
                SpaceRow::Space { label, .. }
                | SpaceRow::Agent { label, .. }
                | SpaceRow::View { label } => label.as_str(),
            })
            .collect::<Vec<_>>();
        assert_eq!(labels, ["alpha", "second", "first", "beta", "third"]);
    }

    #[test]
    fn an_agent_view_lists_its_agents_flat_in_its_order_with_their_space() {
        let mut projected = snapshot();
        projected.agent_view_label = Some("review".into());
        projected.agent_order = vec!["p3".into(), "p1".into()];
        let rows = space_rows(&projected);
        assert_eq!(
            rows[0],
            SpaceRow::View {
                label: "review".into()
            }
        );
        let agents = rows[1..]
            .iter()
            .map(|row| match row {
                SpaceRow::Agent { pane_id, tab, .. } => (pane_id.as_str(), tab.as_deref()),
                other => panic!("only agents follow the label: {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(agents, [("p3", Some("beta")), ("p1", Some("alpha"))]);
    }

    #[test]
    fn a_preview_serves_the_tree_root_the_document_was_opened_under() {
        let mut model = Model::default();
        model.files.workspace_id = Some("site".into());
        model.files.root = Some("/work/site".into());
        let page = "/work/site/pages/a.html";
        model.apply_document(page.into(), String::new(), "r".into(), Some("site".into()));
        model.remember_tree_root(page, Some("/work/site".into()));
        model.remember_tree_root(page, Some("/work".into()));
        model.files.workspace_id = Some("other".into());
        model.files.root = Some("/work".into());
        assert_eq!(
            model.preview_tree_root(page),
            Some("/work/site"),
            "the first root stays after a move to another space"
        );
        let older = "/work/site/b.html";
        model.apply_document(older.into(), String::new(), "r".into(), Some("site".into()));
        assert_eq!(
            model.preview_tree_root(older),
            None,
            "another space's tree is not this document's"
        );
        model.files.workspace_id = Some("site".into());
        assert_eq!(model.preview_tree_root(older), Some("/work"));
    }

    #[test]
    fn a_document_keeps_the_space_it_was_opened_from() {
        let mut model = Model::default();
        model.apply_document("/srv/a".into(), "x".into(), "r1".into(), Some("b".into()));
        model.apply_document("/srv/a".into(), "y".into(), "r2".into(), Some("a".into()));
        assert_eq!(
            model.documents[0].workspace_id.as_deref(),
            Some("b"),
            "a reread keeps the space"
        );
        assert_eq!(
            model.documents_to_poll(),
            [(
                "/srv/a".to_owned(),
                "r2".to_owned(),
                Some("b".to_owned()),
                None
            )]
        );
    }

    #[test]
    fn a_tab_is_named_only_when_its_space_has_several() {
        let rows = space_rows(&snapshot());
        assert!(rows
            .iter()
            .all(|row| !matches!(row, SpaceRow::Agent { tab: Some(_), .. })));
    }

    #[test]
    fn the_badge_counts_blocked_agents_outside_the_focused_space() {
        assert_eq!(blocked_elsewhere(&snapshot()), 1);
    }

    #[test]
    fn the_current_space_names_its_branch_or_its_location_off_the_host() {
        let mut projected = snapshot();
        let space = current_space(&projected).unwrap();
        assert_eq!(space.label, "alpha");
        assert_eq!(space.detail.as_deref(), Some("main"));
        assert!(!space.off_host);

        projected.panes[0].ssh_host = Some("buildbox".into());
        let space = current_space(&projected).unwrap();
        assert_eq!(space.detail.as_deref(), Some("⇢ buildbox"));
        assert!(space.off_host);
    }

    #[test]
    fn the_files_follow_the_focused_space() {
        let mut model = Model::default();
        assert_eq!(model.apply_snapshot(snapshot()), Some("a".into()));
        assert_eq!(
            model.apply_snapshot(snapshot()),
            None,
            "the same space lists once"
        );
        let mut moved = snapshot();
        moved.focused_workspace_id = Some("b".into());
        assert_eq!(model.apply_snapshot(moved), Some("b".into()));
        assert!(
            model.files.listings.is_empty(),
            "the old space's tree is dropped"
        );
    }

    #[test]
    fn the_tree_lists_open_folders_under_their_parent() {
        let mut tree = FilesTree::default();
        tree.apply_listing(
            "/repo",
            "/repo",
            vec![
                entry("src", DirectoryEntryKind::Dir),
                entry("README.md", DirectoryEntryKind::File),
            ],
        );
        assert_eq!(tree.toggle("/repo/src"), Some("/repo/src".into()));
        assert_eq!(tree.toggle("/repo/src"), None, "closing never lists");
        assert_eq!(
            tree.toggle("/repo/src"),
            None,
            "a pending listing is not asked twice"
        );
        tree.apply_listing(
            "/repo",
            "/repo/src",
            vec![entry("main.rs", DirectoryEntryKind::File)],
        );
        let rows = tree.rows();
        let names = rows
            .iter()
            .map(|row| (row.name.as_str(), row.depth))
            .collect::<Vec<_>>();
        assert_eq!(names, [("src", 0), ("main.rs", 1), ("README.md", 0)]);
        assert_eq!(tree.visible_directories(), ["/repo", "/repo/src"]);
    }

    #[test]
    fn arrow_keys_walk_the_visible_tree_and_left_climbs_to_the_parent() {
        let mut tree = FilesTree::default();
        tree.apply_listing(
            "/repo",
            "/repo",
            vec![
                entry("src", DirectoryEntryKind::Dir),
                entry("README.md", DirectoryEntryKind::File),
            ],
        );
        tree.step(1);
        assert_eq!(
            tree.selected.as_deref(),
            Some("/repo/src"),
            "the first step lands on the first row"
        );
        tree.toggle("/repo/src");
        tree.apply_listing(
            "/repo",
            "/repo/src",
            vec![entry("main.rs", DirectoryEntryKind::File)],
        );
        tree.step(1);
        assert_eq!(tree.selected.as_deref(), Some("/repo/src/main.rs"));
        tree.step(5);
        assert_eq!(
            tree.selected.as_deref(),
            Some("/repo/README.md"),
            "the last row stops the walk"
        );
        tree.step(-1);
        tree.collapse_or_parent();
        assert_eq!(tree.selected.as_deref(), Some("/repo/src"));
        tree.collapse_or_parent();
        assert!(
            !tree.expanded.contains("/repo/src"),
            "left on an open folder closes it"
        );
    }

    #[test]
    fn typing_after_a_click_goes_to_the_clicked_pane_until_the_server_focuses_it() {
        let mut model = Model::default();
        let mut shown = snapshot();
        shown.focused_pane_id = Some("pa".into());
        model.apply_snapshot(shown.clone());
        assert_eq!(model.input_pane().as_deref(), Some("pa"));
        model.request_focus("pb");
        model.apply_snapshot(shown.clone());
        assert_eq!(
            model.input_pane().as_deref(),
            Some("pb"),
            "a snapshot from before the focus still names the old pane"
        );
        shown.focused_pane_id = Some("pb".into());
        model.apply_snapshot(shown.clone());
        assert_eq!(model.input_pane().as_deref(), Some("pb"));
        shown.focused_pane_id = Some("pa".into());
        model.apply_snapshot(shown.clone());
        assert_eq!(
            model.input_pane().as_deref(),
            Some("pa"),
            "once acknowledged, the server's focus leads again"
        );
        model.request_focus("pb");
        model.focus_failed("pb");
        assert_eq!(model.input_pane().as_deref(), Some("pa"));
    }

    #[test]
    fn an_edited_document_closes_only_on_a_second_press_and_an_unedited_one_at_once() {
        let mut model = Model::default();
        let mut guard = CloseGuard::default();
        let now = std::time::Instant::now();
        let within = std::time::Duration::from_secs(2);
        for path in ["/a", "/b"] {
            model
                .documents
                .push(Document::new(path.into(), "text".into(), "r1".into()));
        }
        model.documents[0].text = "edited".into();
        assert!(model.close_document_guarded("/b", &mut guard, now, within));
        assert!(!model.close_document_guarded("/a", &mut guard, now, within));
        assert!(
            model.document("/a").is_some(),
            "the edits stay after the first press"
        );
        assert!(model.close_document_guarded("/a", &mut guard, now, within));
        assert!(model.document("/a").is_none());
    }

    #[test]
    fn an_unedited_document_follows_the_disk_and_an_edited_one_keeps_its_text() {
        let mut document = Document::new("/r/a.txt".into(), "one".into(), "r1".into());
        document.apply_read("two".into(), "r2".into());
        assert_eq!(document.text, "two");
        document.text = "mine".into();
        document.apply_read("three".into(), "r3".into());
        assert_eq!(document.text, "mine");
        assert!(document.conflict);
        assert_eq!(
            document.revision, "r2",
            "a save must still name the revision it edited"
        );
    }

    #[test]
    fn porcelain_codes_read_as_one_change_each() {
        assert_eq!(change_of(" M"), Some(Change::Modified));
        assert_eq!(change_of("M "), Some(Change::Modified));
        assert_eq!(change_of("??"), Some(Change::Added));
        assert_eq!(change_of("A "), Some(Change::Added));
        assert_eq!(change_of(" D"), Some(Change::Deleted));
        assert_eq!(change_of("UU"), Some(Change::Conflicted));
        assert_eq!(change_of("  "), None);
    }

    #[test]
    fn a_closed_folder_shows_that_it_holds_changes() {
        let mut tree = FilesTree::default();
        tree.apply_listing(
            "/repo",
            "/repo",
            vec![
                entry("src", DirectoryEntryKind::Dir),
                entry("README.md", DirectoryEntryKind::File),
            ],
        );
        tree.apply_git([("/repo/src/deep/main.rs".to_owned(), " M".to_owned())]);
        let rows = tree.rows();
        assert_eq!(
            tree.row_change(&rows[0]),
            Some(Change::Modified),
            "src holds a change"
        );
        assert_eq!(tree.row_change(&rows[1]), None);
        tree.apply_git([("/repo/README.md".to_owned(), "??".to_owned())]);
        let rows = tree.rows();
        assert_eq!(
            tree.row_change(&rows[0]),
            None,
            "a new status replaces the old one"
        );
        assert_eq!(tree.row_change(&rows[1]), Some(Change::Added));
    }

    #[test]
    fn diff_lines_are_told_apart_by_their_prefix() {
        assert_eq!(diff_line("+++ b/a"), DiffLine::Header);
        assert_eq!(diff_line("+added"), DiffLine::Added);
        assert_eq!(diff_line("-removed"), DiffLine::Removed);
        assert_eq!(diff_line("@@ -1 +1 @@"), DiffLine::Hunk);
        assert_eq!(diff_line(" same"), DiffLine::Context);
    }

    #[test]
    fn images_are_known_by_their_extension() {
        assert!(is_image("/r/logo.PNG"));
        assert!(is_image("/r/a.svg"));
        assert!(!is_image("/r/main.rs"));
        assert!(!is_image("/r/png"));
    }

    #[test]
    fn only_read_documents_are_polled() {
        let mut model = Model::default();
        model.apply_document("/a".into(), "x".into(), "r1".into(), None);
        model
            .documents
            .push(Document::new("/b".into(), String::new(), String::new()));
        assert_eq!(
            model.documents_to_poll(),
            [("/a".to_owned(), "r1".to_owned(), None, None)]
        );
    }

    #[test]
    fn a_reload_replaces_unsaved_edits_only_once_it_is_read() {
        let mut document = Document::new("/a".into(), "disk".into(), "r1".into());
        document.text = "mine".into();
        document.apply_read("theirs".into(), "r2".into());
        assert!(document.conflict);
        assert_eq!(document.text, "mine", "a conflict keeps the edits");
        document.apply_reload("theirs".into(), "r2".into());
        assert_eq!(document.text, "theirs");
        assert_eq!(document.saved, "theirs");
        assert_eq!(document.revision, "r2");
        assert!(!document.conflict);
        assert!(!document.dirty());
    }

    #[test]
    fn a_reload_keeps_edits_typed_while_it_was_read() {
        let mut model = Model::default();
        model.apply_document("/a".into(), "disk".into(), "r1".into(), None);
        model.document_mut("/a").unwrap().text = "asked away".into();
        model.document_mut("/a").unwrap().text = "typed after".into();
        model.apply_reload(
            "/a",
            "theirs".into(),
            "r2".into(),
            "asked away",
            &FileHost::Local,
        );
        let document = model.document("/a").unwrap();
        assert_eq!(document.text, "typed after");
        assert!(document.conflict);
        model.apply_reload(
            "/a",
            "theirs".into(),
            "r2".into(),
            "typed after",
            &FileHost::Local,
        );
        let document = model.document("/a").unwrap();
        assert_eq!(document.text, "theirs");
        assert!(!document.conflict);
    }

    #[test]
    fn a_reload_from_another_host_than_the_reopened_document_s_is_dropped() {
        let mut model = Model::default();
        model.apply_document("/srv/a".into(), "x".into(), "r1".into(), None);
        model.remember_host("/srv/a", FileHost::Local);
        let container = FileHost::Pane("pc".into());
        model.apply_reload("/srv/a", "theirs".into(), "r2".into(), "x", &container);
        assert_eq!(model.document("/srv/a").unwrap().text, "x");
    }

    #[test]
    fn a_poll_answer_applies_only_to_the_document_it_was_asked_for() {
        let mut model = Model::default();
        let container = FileHost::Pane("pc".into());
        model.apply_poll("/srv/a", "x".into(), "r1".into(), &container);
        assert!(
            model.document("/srv/a").is_none(),
            "a closed document stays closed"
        );
        model.apply_document("/srv/a".into(), "x".into(), "r1".into(), None);
        model.remember_host("/srv/a", FileHost::Local);
        model.apply_poll("/srv/a", "y".into(), "r2".into(), &container);
        assert_eq!(
            model.document("/srv/a").unwrap().text,
            "x",
            "another host's file"
        );
        model.apply_poll("/srv/a", "y".into(), "r2".into(), &FileHost::Local);
        assert_eq!(model.document("/srv/a").unwrap().text, "y");
    }

    #[test]
    fn a_read_from_another_host_than_the_document_s_is_stale() {
        let mut model = Model::default();
        let container = FileHost::Pane("pc".into());
        assert!(
            !model.read_is_stale("/srv/a", &FileHost::Local),
            "not open yet"
        );
        model.apply_document("/srv/a".into(), "x".into(), "r1".into(), None);
        model.remember_host("/srv/a", container.clone());
        assert!(!model.read_is_stale("/srv/a", &container));
        assert!(model.read_is_stale("/srv/a", &FileHost::Local));
    }

    #[test]
    fn a_document_remembers_the_first_host_it_was_read_from() {
        let mut model = Model::default();
        model.apply_document("/srv/a".into(), "x".into(), "r1".into(), Some("b".into()));
        model.remember_host("/srv/a", FileHost::Pane("pc".into()));
        model.remember_host("/srv/a", FileHost::Local);
        assert_eq!(
            model.document("/srv/a").and_then(|d| d.host.clone()),
            Some(FileHost::Pane("pc".into()))
        );
        assert_eq!(
            model.documents_to_poll()[0].3,
            Some(FileHost::Pane("pc".into()))
        );
    }

    #[test]
    fn closing_the_shown_document_shows_its_neighbour() {
        let mut model = Model::default();
        for path in ["/a", "/b", "/c"] {
            model.open_document(path);
            model.apply_document(path.into(), String::new(), "r".into(), None);
        }
        model.close_document("/c");
        assert_eq!(model.main_tab(), MainTab::Document("/b".into()));
        model.close_document("/a");
        assert_eq!(model.main_tab(), MainTab::Document("/b".into()));
    }

    #[test]
    fn browser_preview_root_serves_the_tree_root_or_the_file_folder() {
        assert_eq!(
            browser_preview_root(Some("/r"), "/r/site/index.html").as_deref(),
            Some("/r")
        );
        assert_eq!(
            browser_preview_root(Some("/r/"), "/r/index.html").as_deref(),
            Some("/r/")
        );
        assert_eq!(
            browser_preview_root(Some("/r"), "/rx/index.html").as_deref(),
            Some("/rx")
        );
        assert_eq!(
            browser_preview_root(None, "/tmp/a.html").as_deref(),
            Some("/tmp")
        );
        assert_eq!(browser_preview_root(None, "/a.html").as_deref(), Some("/"));
        assert_eq!(
            browser_preview_root(Some(r"C:\work"), r"C:\work\site\a.html").as_deref(),
            Some(r"C:\work")
        );
        assert_eq!(browser_preview_root(None, "a.html"), None);
        assert_eq!(
            browser_preview_root(None, r"/tmp/page\draft.html").as_deref(),
            Some("/tmp"),
            "a backslash in a POSIX name is part of the name"
        );
        assert_eq!(
            browser_preview_root(Some("/r"), r"/r\x.html").as_deref(),
            Some("/"),
            "a sibling whose name starts with a backslash is not under the root"
        );
        assert_eq!(
            browser_preview_root(None, r"\\host\share\a.html").as_deref(),
            Some(r"\\host\share")
        );
        assert_eq!(
            browser_preview_root(None, "C:/page.html").as_deref(),
            Some("C:/"),
            "a drive's root keeps its separator, or it names the drive's current folder"
        );
        assert_eq!(
            browser_preview_root(None, r"C:\page.html").as_deref(),
            Some(r"C:\")
        );
    }

    #[test]
    fn preview_kind_comes_from_the_file_name() {
        assert_eq!(preview_kind("/r/a.PNG"), Some(PreviewKind::Image));
        assert_eq!(preview_kind("/r/README.md"), Some(PreviewKind::Markdown));
        assert_eq!(
            preview_kind("/r/notes.Markdown"),
            Some(PreviewKind::Markdown)
        );
        assert_eq!(preview_kind("/r/fix.diff"), Some(PreviewKind::Diff));
        assert_eq!(preview_kind("/r/0001-fix.PATCH"), Some(PreviewKind::Diff));
        assert_eq!(preview_kind(r"C:\r\fix.patch"), Some(PreviewKind::Diff));
        assert_eq!(preview_kind("/r/site/index.html"), Some(PreviewKind::Html));
        assert_eq!(preview_kind("/r/site/PAGE.HTM"), Some(PreviewKind::Html));
        assert_eq!(preview_kind("/r/site/html"), None);
        assert_eq!(preview_kind("/r/main.rs"), None);
        assert_eq!(preview_kind("/r/Makefile"), None);
        assert_eq!(preview_kind("/r.md/Makefile"), None);
        assert_eq!(preview_kind("/r/diff"), None);
        assert_eq!(preview_kind("/r/data.CSV"), Some(PreviewKind::Csv));
        assert_eq!(preview_kind("/r/data.tsv"), Some(PreviewKind::Tsv));
        assert_eq!(PreviewKind::Csv.delimiter(), Some(','));
        assert_eq!(PreviewKind::Tsv.delimiter(), Some('\t'));
        assert_eq!(PreviewKind::Diff.delimiter(), None);
        assert!(!PreviewKind::Csv.opens_directly());
        assert_eq!(preview_kind("/r/package.json"), Some(PreviewKind::Json));
        assert_eq!(preview_kind("/r/log.JSONL"), Some(PreviewKind::JsonLines));
        assert_eq!(preview_kind("/r/log.ndjson"), Some(PreviewKind::JsonLines));
        assert_eq!(preview_kind("/r/build.log"), Some(PreviewKind::Ansi));
        assert_eq!(preview_kind("/r/test.OUT"), Some(PreviewKind::Ansi));
        assert_eq!(preview_kind("/r/run.ansi"), Some(PreviewKind::Ansi));
        assert_eq!(preview_kind("/r/pane.cast"), Some(PreviewKind::Cast));
        assert_eq!(
            preview_kind("/r/pane.1000.cast.gz"),
            Some(PreviewKind::CastGz)
        );
        assert_eq!(preview_kind("/r/a.gz"), None);
        assert!(PreviewKind::CastGz.opens_directly());
        assert!(!PreviewKind::Cast.opens_directly());
        assert_eq!(preview_kind("/r/a.ipynb"), Some(PreviewKind::Notebook));
        assert!(PreviewKind::Image.opens_directly());
        assert!(!PreviewKind::Markdown.opens_directly());
        assert!(!PreviewKind::Diff.opens_directly());
        assert!(!PreviewKind::Html.opens_directly());
        assert!(PreviewKind::Diff.draws_in_tab());
        assert!(!PreviewKind::Html.draws_in_tab());
    }

    const SMALL: TextLimits = TextLimits {
        lines: 3,
        bytes: 10,
    };

    #[test]
    fn preview_text_stops_at_a_line_end_within_the_limits() {
        assert_eq!(preview_text("a\nb", SMALL), ("a\nb", false));
        let (shown, cut) = preview_text("x\nx\nx\nx\nx\n", SMALL);
        assert!(cut);
        assert_eq!(shown, "x\nx\nx\n");
        assert_eq!(preview_text("yyyyyyyyyyy\nrest", SMALL), ("", true));
    }

    #[test]
    fn only_markdown_keeps_the_limits_of_a_preview_laid_out_whole() {
        assert_eq!(text_limits("/r/a.md"), LAID_OUT);
        assert_eq!(text_limits("/r/notes"), LAID_OUT);
        for path in [
            "/r/a.diff",
            "/r/a.log",
            "/r/a.json",
            "/r/a.csv",
            "/r/a.ipynb",
        ] {
            assert_eq!(text_limits(path), LISTED, "{path}");
        }
        assert_eq!(LISTED.lines, 1_000_000);
        assert!(LISTED.bytes > crate_server_read_limit());
        assert_eq!(
            LAID_OUT,
            TextLimits {
                lines: 50_000,
                bytes: 1024 * 1024
            }
        );
    }

    /// The most text the server reads, which a byte limit at or past it
    /// never cuts.
    fn crate_server_read_limit() -> usize {
        8 * 1024 * 1024
    }

    #[test]
    fn a_row_past_its_character_limit_ends_in_an_ellipsis() {
        assert_eq!(clip_row("abc", 3), "abc");
        assert_eq!(clip_row("abcd", 3), "abc…");
        assert_eq!(clip_row("日本語です", 2), "日本…");
        assert_eq!(ROW_MAX_CHARS, 10_000);
    }

    #[test]
    fn the_limits_read_as_words_without_a_byte_limit_that_never_cuts() {
        assert_eq!(LAID_OUT.describe(), "50000 lines or 1 MiB");
        assert_eq!(LISTED.describe(), "1000000 lines");
    }

    #[test]
    fn a_preview_text_is_kept_until_its_source_changes() {
        let many = "x\n".repeat(4);
        let preview = PreviewText::new(&many, SMALL);
        assert!(preview.truncated);
        assert_eq!(preview.lines.len(), 3);
        assert_eq!(preview.shown.len(), 6);
        assert!(preview.is_of(&many));
        assert!(!preview.is_of("x\n"));
        let small = PreviewText::new("a\nlongest\nb", LAID_OUT);
        assert!(!small.truncated);
        assert_eq!(small.widest, 1);
        let wide = PreviewText::new("abcdefgh\n日本語の行", LAID_OUT);
        assert_eq!(wide.widest, 1, "full-width characters take two columns");
        assert_eq!(small.shown.as_ref(), "a\nlongest\nb");
        assert_eq!(&small.shown[small.lines[2].clone()], "b");
    }

    #[test]
    fn preview_lines_are_the_ranges_of_the_shown_lines_without_their_ends() {
        let text = "a\r\n\nbc";
        let (lines, cut) = preview_lines(text, SMALL);
        assert!(!cut);
        assert_eq!(
            lines
                .iter()
                .map(|line| &text[line.clone()])
                .collect::<Vec<_>>(),
            ["a", "", "bc"]
        );
        assert_eq!(preview_lines("", SMALL), (Vec::new(), false));
        let (lines, cut) = preview_lines("x\nx\nx\nx\n", SMALL);
        assert!(cut);
        assert_eq!(lines.len(), 3);
    }
}
