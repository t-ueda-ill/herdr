//! What the window asks the server, as endpoint methods. Each function
//! decides between the host methods and the pane methods that reach into an
//! ssh host or a container, from what the snapshot says about the space.

use herdr::api::schema::DirectoryEntry;
use herdr::api::schema::{
    DirectoryListParams, FileChange, FileCollision, FileDiffParams, FileOperation,
    FileReadBytesParams, FileReadParams, FilesGitStatusParams, FilesOperateParams,
    FilesReplaceParams, Method, PaneDirectoryListParams, PaneFileReadParams, PaneFileWriteParams,
    PaneScrollParams, PaneTarget, ResponseResult, TabTarget, WorkspaceTarget,
};
use herdr::api::search::SearchConditions;
use herdr::protocol::{ClientShellSnapshot, PaneSurfacePane};

use crate::model::FileHost;

fn active_pane<'a>(
    snapshot: &'a ClientShellSnapshot,
    workspace_id: &str,
) -> Option<&'a herdr::protocol::ClientShellPane> {
    let workspace = snapshot
        .workspaces
        .iter()
        .find(|w| w.workspace_id == workspace_id)?;
    snapshot
        .panes
        .iter()
        .filter(|pane| pane.workspace_id == workspace_id && pane.tab_id == workspace.active_tab_id)
        .max_by_key(|pane| pane.focused)
}

/// The pane a space acts through: the focused pane of its active tab.
pub fn space_pane(snapshot: &ClientShellSnapshot, workspace_id: &str) -> Option<String> {
    active_pane(snapshot, workspace_id).map(|pane| pane.pane_id.clone())
}

/// The pane whose environment holds a space's files when that is not the
/// server's host.
pub fn off_host_pane(snapshot: &ClientShellSnapshot, workspace_id: &str) -> Option<String> {
    active_pane(snapshot, workspace_id)
        .filter(|pane| pane.ssh_host.is_some() || pane.container.is_some())
        .map(|pane| pane.pane_id.clone())
}

/// Every file name under `path`, or the space's root when `None`, from
/// Git's index of the work tree.
pub fn index_directory(
    snapshot: &ClientShellSnapshot,
    workspace_id: &str,
    path: Option<String>,
) -> Method {
    match off_host_pane(snapshot, workspace_id) {
        Some(pane_id) => Method::PaneDirectoryIndex(herdr::api::schema::PaneDirectoryIndexParams {
            pane_id,
            path,
            trust_repository: false,
        }),
        None => Method::DirectoryIndex(herdr::api::schema::DirectoryIndexParams {
            workspace_id: Some(workspace_id.to_owned()),
            pane_id: None,
            path,
            trust_repository: false,
        }),
    }
}

/// Lists `path`, or the space's root when `None`.
pub fn list_directory(
    snapshot: &ClientShellSnapshot,
    workspace_id: &str,
    path: Option<String>,
) -> Method {
    match off_host_pane(snapshot, workspace_id) {
        Some(pane_id) => Method::PaneDirectoryList(PaneDirectoryListParams {
            pane_id,
            path,
            trust_repository: false,
        }),
        None => Method::DirectoryList(DirectoryListParams {
            workspace_id: Some(workspace_id.to_owned()),
            pane_id: None,
            path,
            trust_repository: false,
        }),
    }
}

/// Where a space's files are reached now: through its active pane when that
/// runs in an ssh host or a container.
pub fn file_host(snapshot: &ClientShellSnapshot, workspace_id: &str) -> FileHost {
    off_host_pane(snapshot, workspace_id).map_or(FileHost::Local, FileHost::Pane)
}

/// Where a document's requests go: where it was read from, or the space's
/// current host before that is recorded. Why a recorded pane is kept even
/// when the snapshot no longer lists it: a pane moved to another space
/// answers to its old id, and the server refuses a closed one, where the
/// host would serve another file at the same path.
pub fn document_host(
    snapshot: &ClientShellSnapshot,
    recorded: Option<&FileHost>,
    workspace_id: &str,
) -> FileHost {
    recorded
        .cloned()
        .unwrap_or_else(|| file_host(snapshot, workspace_id))
}

/// Whether the files tree, showing `tree_workspace`, shows the files of
/// `host` in `workspace`, so selecting a path of theirs there is right.
pub fn tree_holds(
    snapshot: &ClientShellSnapshot,
    tree_workspace: Option<&str>,
    workspace: &str,
    host: &FileHost,
) -> bool {
    tree_workspace == Some(workspace) && file_host(snapshot, workspace) == *host
}

/// A name for where `host` keeps its files that stays the same while the
/// pane does not: the ssh alias or container behind it, else the pane's id.
/// Why not the pane's id alone: two panes can reach one host, and one
/// pane id can later lead to another.
pub fn host_name(snapshot: &ClientShellSnapshot, host: &FileHost) -> String {
    let FileHost::Pane(pane_id) = host else {
        return "host".into();
    };
    let pane = snapshot.panes.iter().find(|pane| pane.pane_id == *pane_id);
    // Why both: a container on an ssh host names its host too, and the
    // host's own files are another place.
    match pane.map(|pane| (&pane.ssh_host, &pane.container)) {
        Some((Some(alias), Some(container))) => format!("ssh {alias} container {container}"),
        Some((Some(alias), None)) => format!("ssh {alias}"),
        Some((None, Some(container))) => format!("container {container}"),
        _ => format!("pane {pane_id}"),
    }
}

/// Whether the snapshot lists `host`'s pane under the id it was recorded by.
pub fn host_listed(snapshot: &ClientShellSnapshot, host: &FileHost) -> bool {
    match host {
        FileHost::Pane(pane_id) => snapshot.panes.iter().any(|pane| pane.pane_id == *pane_id),
        FileHost::Local => true,
    }
}

pub fn read_file_at(host: &FileHost, path: &str, revision: Option<String>) -> Method {
    match host {
        FileHost::Pane(pane_id) => Method::PaneFileRead(PaneFileReadParams {
            pane_id: pane_id.clone(),
            path: path.to_owned(),
            revision,
            poll: false,
        }),
        FileHost::Local => Method::FileRead(FileReadParams {
            path: path.to_owned(),
            revision,
        }),
    }
}

/// Writes `text` over the revision it was edited from; the server refuses a
/// file that changed since, so an agent's edit is never overwritten. A file
/// in an ssh host or a container is written through the pane at `host`.
pub fn save_file_at(host: &FileHost, path: &str, revision: &str, text: &str) -> Method {
    match host {
        FileHost::Pane(pane_id) => Method::PaneFileWrite(PaneFileWriteParams {
            pane_id: pane_id.clone(),
            path: path.to_owned(),
            revision: revision.to_owned(),
            text: text.to_owned(),
        }),
        FileHost::Local => Method::FilesReplace(FilesReplaceParams {
            changes: vec![FileChange {
                path: path.to_owned(),
                revision: revision.to_owned(),
                text: text.to_owned(),
            }],
        }),
    }
}

/// The revision a save answer reports for `path`, or why it was refused.
pub fn saved_revision(path: &str, result: ResponseResult) -> Result<String, String> {
    match result {
        ResponseResult::FilesChanged { outcomes } => {
            let outcome = outcomes
                .into_iter()
                .find(|outcome| outcome.path == path)
                .ok_or_else(|| "the server did not report the file".to_owned())?;
            match outcome.error {
                Some(error) => Err(error),
                None => Ok(outcome.revision.unwrap_or_default()),
            }
        }
        ResponseResult::PaneFileWritten(written) => Ok(written.revision),
        _ => Err("unexpected answer to a save".into()),
    }
}

pub fn git_status(root: &str) -> Method {
    Method::FilesGitStatus(FilesGitStatusParams {
        root: root.to_owned(),
    })
}

pub fn diff(path: &str) -> Method {
    Method::FileDiff(FileDiffParams {
        path: path.to_owned(),
    })
}

pub fn read_bytes(path: &str) -> Method {
    Method::FileReadBytes(FileReadBytesParams {
        path: path.to_owned(),
    })
}

/// This window's search key; a newer generation under it supersedes the
/// older search on the server.
pub fn search_id() -> String {
    format!("gpui-{}", std::process::id())
}

pub fn search(root: &str, conditions: &SearchConditions, generation: u64) -> Method {
    Method::FilesSearch(conditions.params(root, search_id(), generation))
}

/// Supersedes this window's searches older than `generation` without
/// starting another.
pub fn cancel_search(generation: u64) -> Method {
    Method::FilesCancel(herdr::api::schema::FilesCancelParams {
        search_id: search_id(),
        generation,
    })
}

pub fn operate(
    operation: FileOperation,
    paths: Vec<String>,
    destination: Option<String>,
) -> Method {
    Method::FilesOperate(FilesOperateParams {
        operation,
        paths,
        destination,
        collision: FileCollision::Skip,
        confirmed: true,
    })
}

pub fn focus_workspace(workspace_id: &str) -> Method {
    Method::WorkspaceFocus(WorkspaceTarget {
        workspace_id: workspace_id.to_owned(),
    })
}

pub fn focus_pane(pane_id: &str) -> Method {
    Method::PaneFocus(PaneTarget {
        pane_id: pane_id.to_owned(),
    })
}

pub fn focus_tab(tab_id: &str) -> Method {
    Method::TabFocus(TabTarget {
        tab_id: tab_id.to_owned(),
    })
}

/// A method from its API name and JSON parameters. Why through JSON: the
/// layout methods carry many optional fields with server-side defaults,
/// which this leaves to the schema instead of spelling each one here.
fn method(name: &str, params: serde_json::Value) -> Option<Method> {
    serde_json::from_value::<herdr::api::schema::Request>(serde_json::json!({
        "id": "",
        "method": name,
        "params": params,
    }))
    .ok()
    .map(|request| request.method)
}

/// A new terminal tab in a space, focused. `inherit` opens it where the
/// space's focused pane runs, such as on its ssh host or in its container.
pub fn new_tab(workspace_id: &str, inherit: bool) -> Option<Method> {
    method(
        if inherit {
            "tab.create_inherit"
        } else {
            "tab.create"
        },
        serde_json::json!({ "workspace_id": workspace_id, "focus": true }),
    )
}

/// Splits a pane to the right or below, focusing the new pane. `inherit`
/// opens the new pane where the split one runs.
pub fn split(pane_id: &str, down: bool, inherit: bool) -> Option<Method> {
    method(
        if inherit {
            "pane.split_inherit"
        } else {
            "pane.split"
        },
        serde_json::json!({
            "target_pane_id": pane_id,
            "direction": if down { "down" } else { "right" },
            "focus": true,
        }),
    )
}

pub fn close_pane(pane_id: &str) -> Option<Method> {
    method("pane.close", serde_json::json!({ "pane_id": pane_id }))
}

/// A neighbour of a pane, as the layout methods name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// Focuses the pane beside the focused one.
pub fn focus_direction(direction: Direction) -> Option<Method> {
    method(
        "pane.focus_direction",
        serde_json::json!({ "direction": direction.name() }),
    )
}

/// Moves the focused pane's edge toward `direction`.
pub fn resize_pane(direction: Direction) -> Option<Method> {
    method(
        "pane.resize",
        serde_json::json!({ "direction": direction.name() }),
    )
}

/// Swaps the focused pane with its neighbour.
pub fn swap_pane(direction: Direction) -> Option<Method> {
    method(
        "pane.swap",
        serde_json::json!({ "direction": direction.name() }),
    )
}

/// Zooms the focused pane over its tab, or back.
pub fn toggle_zoom() -> Option<Method> {
    method("pane.zoom", serde_json::json!({ "mode": "toggle" }))
}

pub fn rename_pane(pane_id: &str, label: &str) -> Option<Method> {
    let label = (!label.is_empty()).then_some(label);
    method(
        "pane.rename",
        serde_json::json!({ "pane_id": pane_id, "label": label }),
    )
}

/// Opens a pane's scrollback in `$EDITOR`.
pub fn edit_scrollback(pane_id: &str) -> Option<Method> {
    method(
        "pane.edit_scrollback",
        serde_json::json!({ "pane_id": pane_id }),
    )
}

/// Who gets a right click in a pane: the program there, or herdr.
pub fn right_click_to_program(pane_id: &str, program: bool) -> Option<Method> {
    method(
        "pane.input.set",
        serde_json::json!({
            "pane_id": pane_id,
            "right_click": if program { "pane" } else { "herdr" },
        }),
    )
}

/// Opens the link under a viewport cell of a pane.
pub fn activate_link(pane_id: &str, col: u16, viewport_row: u16) -> Option<Method> {
    method(
        "pane.link.activate",
        serde_json::json!({ "pane_id": pane_id, "col": col, "viewport_row": viewport_row }),
    )
}

/// The link regions at a viewport cell, for the content the pointer saw.
pub fn resolve_link(
    pane_id: &str,
    col: u16,
    viewport_row: u16,
    content_revision: u64,
    offset_from_bottom: Option<u64>,
) -> Option<Method> {
    method(
        "pane.link.resolve",
        serde_json::json!({
            "pane_id": pane_id,
            "col": col,
            "viewport_row": viewport_row,
            "content_revision": content_revision,
            "offset_from_bottom": offset_from_bottom,
        }),
    )
}

pub fn move_tab(tab_id: &str, insert_index: usize) -> Option<Method> {
    method(
        "tab.move",
        serde_json::json!({ "tab_id": tab_id, "insert_index": insert_index }),
    )
}

pub fn move_space(workspace_id: &str, insert_index: usize) -> Option<Method> {
    method(
        "workspace.move",
        serde_json::json!({ "workspace_id": workspace_id, "insert_index": insert_index }),
    )
}

/// Moves spaces together, before another space or to the end.
pub fn move_spaces(workspace_ids: &[String], before: Option<&str>) -> Option<Method> {
    method(
        "workspace.move_block",
        serde_json::json!({ "workspace_ids": workspace_ids, "before_workspace_id": before }),
    )
}

pub fn reload_config() -> Option<Method> {
    method("server.reload_config", serde_json::json!({}))
}

/// Runs a custom command from the configuration where the reader is.
pub fn invoke_command(
    command_id: &str,
    workspace_id: Option<&str>,
    tab_id: Option<&str>,
    pane_id: Option<&str>,
) -> Option<Method> {
    method(
        "command.invoke",
        serde_json::json!({
            "command_id": command_id,
            "workspace_id": workspace_id,
            "tab_id": tab_id,
            "pane_id": pane_id,
        }),
    )
}

pub fn list_integrations() -> Option<Method> {
    method("integration.list", serde_json::json!({}))
}

pub fn install_integration(target: &str) -> Option<Method> {
    method(
        "integration.install",
        serde_json::json!({ "target": target }),
    )
}

pub fn dismiss_announcement(id: &str, version: &str) -> Option<Method> {
    method(
        "product_announcement.dismiss",
        serde_json::json!({ "id": id, "version": version }),
    )
}

pub fn dismiss_release_notes(version: &str) -> Option<Method> {
    method(
        "release_notes.dismiss",
        serde_json::json!({ "version": version }),
    )
}

/// The word around a point of a pane, from its start to its end: two
/// motions, to the word's start and then to its end.
pub fn word_motion(
    pane_id: &str,
    row: u32,
    col: u16,
    forward: bool,
    content_revision: u64,
) -> Option<Method> {
    method(
        "pane.copy_motion",
        serde_json::json!({
            "pane_id": pane_id,
            "cursor": { "row": row, "col": col },
            "motion": if forward { "next_word_end" } else { "previous_word_start" },
            "content_revision": content_revision,
        }),
    )
}

/// The shell prompt above or below a point of a pane.
pub fn prompt_motion(
    pane_id: &str,
    from: (u32, u16),
    forward: bool,
    content_revision: u64,
) -> Option<Method> {
    method(
        "pane.prompt_motion",
        serde_json::json!({
            "pane_id": pane_id,
            "cursor": { "row": from.0, "col": from.1 },
            "direction": if forward { "next" } else { "previous" },
            "content_revision": content_revision,
        }),
    )
}

/// The rows a command printed, for the command at or above a point.
pub fn command_output(pane_id: &str, from: (u32, u16), content_revision: u64) -> Option<Method> {
    method(
        "pane.command_output_range",
        serde_json::json!({
            "pane_id": pane_id,
            "cursor": { "row": from.0, "col": from.1 },
            "content_revision": content_revision,
        }),
    )
}

/// Clears a pane's screen and scrollback.
pub fn clear_pane(pane_id: &str) -> Option<Method> {
    method("pane.clear", serde_json::json!({ "pane_id": pane_id }))
}

/// Finds `query` in a pane's text from a point, toward the end or start.
pub fn search_pane(
    pane_id: &str,
    query: &str,
    from: (u32, u16),
    forward: bool,
    content_revision: u64,
) -> Option<Method> {
    method(
        "pane.copy_search",
        serde_json::json!({
            "pane_id": pane_id,
            "query": query,
            "cursor": { "row": from.0, "col": from.1 },
            "direction": if forward { "forward" } else { "backward" },
            "content_revision": content_revision,
        }),
    )
}

pub fn worktree_list(workspace_id: &str) -> Option<Method> {
    method(
        "worktree.list",
        serde_json::json!({ "workspace_id": workspace_id }),
    )
}

/// A new branch checked out in a new worktree, opened as a focused space.
pub fn worktree_create(workspace_id: &str, branch: &str) -> Option<Method> {
    method(
        "worktree.create",
        serde_json::json!({ "workspace_id": workspace_id, "branch": branch, "focus": true }),
    )
}

/// An existing worktree opened as a focused space.
pub fn worktree_open(workspace_id: &str, path: &str) -> Option<Method> {
    method(
        "worktree.open",
        serde_json::json!({ "workspace_id": workspace_id, "path": path, "focus": true }),
    )
}

/// Removes the worktree a space shows, and closes the space.
pub fn worktree_remove(workspace_id: &str, force: bool) -> Option<Method> {
    method(
        "worktree.remove",
        serde_json::json!({ "workspace_id": workspace_id, "force": force }),
    )
}

pub fn preview_list() -> Option<Method> {
    method("preview.list", serde_json::json!({}))
}

/// Serves `root` over HTTP for a browser, through a pane when it runs off
/// the host. With `entry`, an absolute path under `root`, the returned URL
/// opens that file instead of the root's index.
pub fn preview_start(root: &str, entry: Option<&str>, pane_id: Option<&str>) -> Option<Method> {
    method(
        "preview.start",
        serde_json::json!({ "root": root, "entry": entry, "pane_id": pane_id }),
    )
}

pub fn preview_stop(preview_id: &str) -> Option<Method> {
    method(
        "preview.stop",
        serde_json::json!({ "preview_id": preview_id }),
    )
}

pub fn assist_products() -> Option<Method> {
    method("assist.products", serde_json::json!({}))
}

pub fn assist_list() -> Option<Method> {
    method("assist.list", serde_json::json!({}))
}

/// Opens an assisting agent beside a pane, with the pane's output.
pub fn assist_start(pane_id: &str, product: &serde_json::Value) -> Option<Method> {
    method(
        "assist.start",
        serde_json::json!({ "pane_id": pane_id, "product": product, "focus": true }),
    )
}

pub fn ssh_hosts() -> Option<Method> {
    method("ssh.hosts", serde_json::json!({}))
}

/// A new focused space whose shell runs on an ssh host.
pub fn ssh_open(host: &str) -> Option<Method> {
    method(
        "ssh.open",
        serde_json::json!({ "host": host, "target": { "workspace": { "focus": true } } }),
    )
}

/// Running containers, here or on an ssh host.
pub fn container_list(host: Option<&str>) -> Option<Method> {
    match host {
        Some(host) => method("ssh.container.list", serde_json::json!({ "host": host })),
        None => method("container.list", serde_json::json!({})),
    }
}

/// A new focused space whose shell runs in a container, here or on an ssh
/// host.
pub fn container_open(host: Option<&str>, container: &str) -> Option<Method> {
    let target = serde_json::json!({ "workspace": { "focus": true } });
    match host {
        Some(host) => method(
            "ssh.container.open",
            serde_json::json!({ "host": host, "container": container, "target": target }),
        ),
        None => method(
            "container.open",
            serde_json::json!({ "container": container, "target": target }),
        ),
    }
}

pub fn task_list() -> Option<Method> {
    method("task.list", serde_json::json!({}))
}

pub fn task_result(task_id: &str) -> Option<Method> {
    method("task.result", serde_json::json!({ "task_id": task_id }))
}

/// A pane's recent output as plain text.
pub fn pane_recent(pane_id: &str, lines: u32) -> Option<Method> {
    method(
        "pane.read",
        serde_json::json!({
            "pane_id": pane_id,
            "source": "recent",
            "lines": lines,
            "strip_ansi": true,
        }),
    )
}

/// What the server knows of one path: on the host, or through the pane of
/// the ssh host or container it was read through.
pub fn stat(host: &FileHost, path: &str) -> Option<Method> {
    match host {
        FileHost::Pane(pane_id) => method(
            "pane.file.stat",
            serde_json::json!({ "pane_id": pane_id, "path": path }),
        ),
        FileHost::Local => method("files.stat", serde_json::json!({ "path": path })),
    }
}

/// Starts or stops the pane surface stream of a connection.
pub fn surface_active(active: bool) -> Option<Method> {
    method(
        "client_shell.surface.set",
        serde_json::json!({ "active": active }),
    )
}

pub fn rename_tab(tab_id: &str, label: &str) -> Option<Method> {
    method(
        "tab.rename",
        serde_json::json!({ "tab_id": tab_id, "label": label }),
    )
}

pub fn close_tab(tab_id: &str) -> Option<Method> {
    method("tab.close", serde_json::json!({ "tab_id": tab_id }))
}

pub fn rename_space(workspace_id: &str, label: &str) -> Option<Method> {
    method(
        "workspace.rename",
        serde_json::json!({ "workspace_id": workspace_id, "label": label }),
    )
}

/// Closes one space, never the group it may belong to.
pub fn close_space(workspace_id: &str) -> Option<Method> {
    method(
        "workspace.close",
        serde_json::json!({ "workspace_id": workspace_id }),
    )
}

/// Opens a file in `$EDITOR` over a space's active pane. Why two methods:
/// the server opens host files itself, and reaches into an ssh host or a
/// container only through the pane's own shell.
pub fn open_in_editor(
    snapshot: &ClientShellSnapshot,
    workspace_id: &str,
    path: &str,
    line: Option<usize>,
) -> Option<Method> {
    let pane_id = space_pane(snapshot, workspace_id)?;
    let mut params = serde_json::json!({ "pane_id": pane_id, "path": path, "mode": "editor" });
    if let Some(line) = line.filter(|line| *line > 0) {
        params["line"] = serde_json::json!(line);
    }
    let name = if off_host_pane(snapshot, workspace_id).is_some() {
        "pane.directory.open_file"
    } else {
        "pane.open_file"
    };
    method(name, params)
}

/// `argv` run on `path` where it was read from (`host`), with `{file}` and
/// `{line}` filled in by the server, and the method's name to check it is
/// offered. A host file runs over the space's pane.
pub fn open_file_with(
    snapshot: &ClientShellSnapshot,
    workspace_id: &str,
    host: &FileHost,
    path: &str,
    line: Option<usize>,
    argv: &[String],
) -> Option<(&'static str, Method)> {
    let (name, pane_id) = match host {
        FileHost::Pane(pane_id) => ("pane.directory.open_file_with", pane_id.clone()),
        FileHost::Local => ("pane.open_file_with", space_pane(snapshot, workspace_id)?),
    };
    let mut params = serde_json::json!({ "pane_id": pane_id, "path": path, "argv": argv });
    if let Some(line) = line.filter(|line| *line > 0) {
        params["line"] = serde_json::json!(line);
    }
    Some((name, method(name, params)?))
}

/// A new space in `cwd`, focused.
pub fn new_space(cwd: &str) -> Option<Method> {
    method(
        "workspace.create",
        serde_json::json!({ "cwd": cwd, "focus": true }),
    )
}

/// A listing answer of either kind as (root, path, entries).
pub fn listing(result: ResponseResult) -> Option<(String, String, Vec<DirectoryEntry>)> {
    match result {
        ResponseResult::DirectoryList {
            root,
            path,
            entries,
            ..
        } => Some((root, path, entries)),
        ResponseResult::PaneDirectoryList(listing) => {
            Some((listing.root, listing.path, listing.entries))
        }
        _ => None,
    }
}

/// A file answer of either kind as (path, text, revision); `None` text when
/// the file did not change since `revision`.
pub fn document(result: ResponseResult) -> Option<(String, Option<String>, String)> {
    let document = match result {
        ResponseResult::FileDocument { document } => document,
        ResponseResult::PaneFileDocument(content) => content.document,
        _ => return None,
    };
    let text = (!document.unchanged).then_some(document.text);
    Some((document.path, text, document.revision))
}

/// Endpoint requests waiting their turn. Why one at a time: the server
/// takes one command per connection and refuses another while it runs.
#[derive(Default)]
pub struct RequestQueue {
    queued: std::collections::VecDeque<(String, Method)>,
    in_flight: Option<(String, std::time::Instant)>,
}

impl RequestQueue {
    pub fn push(&mut self, id: String, method: Method) {
        self.queued.push_back((id, method));
    }

    /// The request to send now, if none is waiting for its answer.
    pub fn next(&mut self, now: std::time::Instant) -> Option<(String, Method)> {
        if self.in_flight.is_some() {
            return None;
        }
        let (id, method) = self.queued.pop_front()?;
        self.in_flight = Some((id.clone(), now));
        Some((id, method))
    }

    /// The answer to `id` arrived. Returns whether it was the one in flight.
    pub fn finish(&mut self, id: &str) -> bool {
        if self
            .in_flight
            .as_ref()
            .is_some_and(|(current, _)| current == id)
        {
            self.in_flight = None;
            return true;
        }
        false
    }

    /// Gives up on a request unanswered after `timeout`, so one lost answer
    /// does not stop every later request. Returns its id.
    pub fn expire(
        &mut self,
        now: std::time::Instant,
        timeout: std::time::Duration,
    ) -> Option<String> {
        let (id, since) = self.in_flight.as_ref()?;
        if now.duration_since(*since) < timeout {
            return None;
        }
        let id = id.clone();
        self.in_flight = None;
        Some(id)
    }

    pub fn is_idle(&self) -> bool {
        self.in_flight.is_none() && self.queued.is_empty()
    }

    /// Drops everything, as after the connection closes.
    pub fn clear(&mut self) {
        self.queued.clear();
        self.in_flight = None;
    }
}

/// The pane at a surface cell.
pub fn pane_at(panes: &[PaneSurfacePane], column: u16, row: u16) -> Option<&PaneSurfacePane> {
    panes.iter().find(|pane| {
        let rect = pane.inner_rect;
        column >= rect.x
            && column < rect.x + rect.width
            && row >= rect.y
            && row < rect.y + rect.height
    })
}

/// The pane a mouse event goes to, with its pane-relative cell. A press
/// goes to the mouse-reporting pane under the pointer; the rest of the
/// gesture goes to the pane captured at the press, clamped to its edge.
/// Why captured: a program that saw the press must see its release, and a
/// neighbour must not get a drag without a press.
pub fn pointer_target<'a>(
    panes: &'a [PaneSurfacePane],
    captured: Option<&str>,
    column: u16,
    row: u16,
    kind: herdr::protocol::ClientMouseKind,
) -> Option<(&'a PaneSurfacePane, u16, u16)> {
    use herdr::protocol::ClientMouseKind;
    let pane = match (kind, captured) {
        (ClientMouseKind::Down(_), _) | (_, None) => {
            pane_at(panes, column, row).filter(|pane| pane.mouse_reporting)?
        }
        (_, Some(captured)) => panes.iter().find(|pane| pane.pane_id == captured)?,
    };
    if captured.is_none() && !matches!(kind, ClientMouseKind::Down(_)) {
        return None;
    }
    let inner = pane.inner_rect;
    let col = column
        .saturating_sub(inner.x)
        .min(inner.width.saturating_sub(1));
    let row = row
        .saturating_sub(inner.y)
        .min(inner.height.saturating_sub(1));
    Some((pane, col, row))
}

/// What a wheel step over a pane does.
#[derive(Debug, PartialEq)]
pub enum Wheel {
    /// The application asked for the mouse: send it the wheel.
    Forward,
    /// Scroll the pane's history to this offset from the bottom.
    Scroll(Box<Method>),
    /// Already at the end the wheel points to.
    Nothing,
}

const WHEEL_LINES: u64 = 3;

pub fn wheel(pane: &PaneSurfacePane, up: bool) -> Wheel {
    if pane.mouse_reporting || pane.alternate_screen_active {
        return Wheel::Forward;
    }
    let Some(scroll) = pane.scroll else {
        return Wheel::Nothing;
    };
    let offset = if up {
        (scroll.offset_from_bottom + WHEEL_LINES).min(scroll.max_offset_from_bottom)
    } else {
        scroll.offset_from_bottom.saturating_sub(WHEEL_LINES)
    };
    if offset == scroll.offset_from_bottom {
        return Wheel::Nothing;
    }
    Wheel::Scroll(Box::new(Method::PaneScroll(PaneScrollParams {
        pane_id: pane.pane_id.clone(),
        offset_from_bottom: offset,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::protocol::{PaneSurfaceScrollMetrics, SurfaceRect};

    #[test]
    fn prompt_jumps_command_output_and_clearing_name_the_pane_and_point() {
        let Some(Method::PanePromptMotion(params)) = prompt_motion("p1", (7, 2), false, 5) else {
            panic!("a prompt motion");
        };
        assert_eq!((params.cursor.row, params.cursor.col), (7, 2));
        assert_eq!(
            params.direction,
            herdr::api::schema::PanePromptDirection::Previous
        );
        assert_eq!(params.content_revision, Some(5));
        let Some(Method::PaneCommandOutputRange(params)) = command_output("p1", (7, 0), 5) else {
            panic!("a command output range");
        };
        assert_eq!(params.pane_id, "p1");
        assert!(
            matches!(clear_pane("p1"), Some(Method::PaneClear(target)) if target.pane_id == "p1")
        );
    }

    #[test]
    fn a_search_is_cancelled_by_its_own_id_and_generation() {
        let Method::FilesCancel(params) = cancel_search(7) else {
            panic!("a files.cancel");
        };
        assert_eq!(params.search_id, search_id());
        assert_eq!(params.generation, 7);
        let conditions = SearchConditions {
            query: "q".into(),
            regex: true,
            ..SearchConditions::default()
        };
        let Method::FilesSearch(started) = search("/r", &conditions, 7) else {
            panic!("a files.search");
        };
        assert_eq!(started.search_id, search_id());
        assert!(started.regex, "the search runs with its switches");
    }

    #[test]
    fn a_link_is_resolved_at_the_cell_and_content_the_pointer_saw() {
        let Some(Method::PaneLinkResolve(params)) = resolve_link("p1", 4, 2, 6, Some(10)) else {
            panic!("a pane.link.resolve");
        };
        assert_eq!((params.col, params.viewport_row), (4, 2));
        assert_eq!(params.content_revision, Some(6));
        assert_eq!(params.offset_from_bottom, Some(10));
    }

    #[test]
    fn a_mouse_gesture_stays_with_the_pane_it_started_in() {
        use herdr::protocol::{ClientMouseButton, ClientMouseKind};
        let panes = [
            surface_pane("left", 0, true, None),
            surface_pane("right", 10, true, None),
        ];
        let left = ClientMouseButton::Left;
        let (pane, col, row) =
            pointer_target(&panes, None, 3, 2, ClientMouseKind::Down(left)).unwrap();
        assert_eq!((pane.pane_id.as_str(), col, row), ("left", 3, 2));
        let (pane, col, row) =
            pointer_target(&panes, Some("left"), 15, 2, ClientMouseKind::Drag(left)).unwrap();
        assert_eq!(
            (pane.pane_id.as_str(), col, row),
            ("left", 9, 2),
            "a drag into the neighbour stays at the captured pane's edge"
        );
        let (pane, ..) =
            pointer_target(&panes, Some("left"), 15, 2, ClientMouseKind::Up(left)).unwrap();
        assert_eq!(pane.pane_id, "left");
        assert!(pointer_target(&panes, None, 15, 2, ClientMouseKind::Drag(left)).is_none());
    }

    #[test]
    fn a_new_tab_or_split_opens_where_the_focused_pane_runs_when_the_server_can() {
        assert!(matches!(
            new_tab("w1", true),
            Some(Method::TabCreateInherit(_))
        ));
        assert!(matches!(new_tab("w1", false), Some(Method::TabCreate(_))));
        let Some(Method::PaneSplitInherit(params)) = split("p1", true, true) else {
            panic!("an inheriting split");
        };
        assert_eq!(params.target_pane_id.as_deref(), Some("p1"));
        assert!(matches!(
            split("p1", false, false),
            Some(Method::PaneSplit(_))
        ));
    }

    fn surface_pane(
        id: &str,
        x: u16,
        reporting: bool,
        scroll: Option<(u64, u64)>,
    ) -> PaneSurfacePane {
        let rect = SurfaceRect {
            x,
            y: 0,
            width: 10,
            height: 5,
        };
        PaneSurfacePane {
            pane_id: id.into(),
            content_revision: 0,
            rect,
            inner_rect: rect,
            scrollbar_rect: None,
            scroll: scroll.map(|(offset, max)| PaneSurfaceScrollMetrics {
                offset_from_bottom: offset,
                max_offset_from_bottom: max,
                viewport_rows: 5,
            }),
            focused: false,
            mouse_reporting: reporting,
            sgr_pixel_mouse: false,
            alternate_screen_active: false,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    #[test]
    fn a_host_space_lists_through_the_host_and_an_ssh_space_through_its_pane() {
        let mut snapshot = crate::model::tests_support::snapshot();
        assert!(matches!(
            list_directory(&snapshot, "a", None),
            Method::DirectoryList(params) if params.workspace_id.as_deref() == Some("a")
        ));
        snapshot.panes[0].ssh_host = Some("buildbox".into());
        assert!(matches!(
            list_directory(&snapshot, "a", Some("/srv".into())),
            Method::PaneDirectoryList(params) if params.pane_id == "pa" && params.path.as_deref() == Some("/srv")
        ));
        assert!(matches!(
            read_file_at(&file_host(&snapshot, "a"), "/srv/x", None),
            Method::PaneFileRead(params) if params.pane_id == "pa"
        ));
    }

    #[test]
    fn a_host_space_indexes_through_the_host_and_an_ssh_space_through_its_pane() {
        let mut snapshot = crate::model::tests_support::snapshot();
        assert!(matches!(
            index_directory(&snapshot, "a", Some("/r".into())),
            Method::DirectoryIndex(params) if params.workspace_id.as_deref() == Some("a") && params.path.as_deref() == Some("/r")
        ));
        snapshot.panes[0].ssh_host = Some("buildbox".into());
        assert!(matches!(
            index_directory(&snapshot, "a", None),
            Method::PaneDirectoryIndex(params) if params.pane_id == "pa"
        ));
    }

    #[test]
    fn a_space_acts_through_its_active_pane_wherever_it_runs() {
        let mut snapshot = crate::model::tests_support::snapshot();
        assert_eq!(space_pane(&snapshot, "a").as_deref(), Some("pa"));
        assert_eq!(off_host_pane(&snapshot, "a"), None);
        snapshot.panes[0].container = Some("app".into());
        assert_eq!(off_host_pane(&snapshot, "a").as_deref(), Some("pa"));
        assert_eq!(space_pane(&snapshot, "missing"), None);
    }

    #[test]
    fn a_save_names_the_revision_it_was_edited_from_and_goes_through_an_off_host_pane() {
        let mut snapshot = crate::model::tests_support::snapshot();
        let Method::FilesReplace(params) =
            save_file_at(&file_host(&snapshot, "a"), "/r/a", "rev7", "text")
        else {
            panic!("a host save replaces the file");
        };
        assert_eq!(params.changes[0].revision, "rev7");
        snapshot.panes[0].container = Some("app".into());
        let Method::PaneFileWrite(params) =
            save_file_at(&file_host(&snapshot, "a"), "/srv/a", "cksum:1:2", "text")
        else {
            panic!("a container save writes through the pane");
        };
        assert_eq!(params.pane_id, "pa");
        assert_eq!(params.revision, "cksum:1:2");
    }

    #[test]
    fn a_document_stays_with_the_pane_it_was_opened_through() {
        use crate::model::FileHost;
        let mut snapshot = crate::model::tests_support::snapshot();
        let container = FileHost::Pane("pa".into());
        assert_eq!(
            document_host(&snapshot, Some(&container), "a"),
            container,
            "the active pane being local does not move the file"
        );
        snapshot.panes[0].container = Some("app".into());
        assert_eq!(
            document_host(&snapshot, Some(&FileHost::Local), "a"),
            FileHost::Local,
            "the active pane moving off-host does not move the file"
        );
        assert_eq!(
            document_host(&snapshot, None, "a"),
            container,
            "a document read before it was recorded follows the space"
        );
        assert!(host_listed(&snapshot, &container));
        assert!(host_listed(&snapshot, &FileHost::Local));
        snapshot.panes.clear();
        assert_eq!(
            document_host(&snapshot, Some(&container), "a"),
            container,
            "a pane gone from the snapshot is asked for still: one moved to \
             another space answers to its old id, and a closed one is refused \
             by the server rather than replaced by the host"
        );
        assert!(!host_listed(&snapshot, &container));
    }

    #[test]
    fn requests_go_to_the_host_they_are_given() {
        use crate::model::FileHost;
        let pane = FileHost::Pane("pc".into());
        assert!(matches!(
            read_file_at(&pane, "/srv/a", Some("r1".into())),
            Method::PaneFileRead(params) if params.pane_id == "pc" && params.revision.as_deref() == Some("r1")
        ));
        assert!(matches!(
            read_file_at(&FileHost::Local, "/r/a", None),
            Method::FileRead(params) if params.path == "/r/a"
        ));
        assert!(matches!(
            save_file_at(&pane, "/srv/a", "r1", "t"),
            Method::PaneFileWrite(params) if params.pane_id == "pc"
        ));
        assert!(matches!(
            save_file_at(&FileHost::Local, "/r/a", "r1", "t"),
            Method::FilesReplace(_)
        ));
    }

    #[test]
    fn a_save_answer_yields_the_new_revision_or_the_refusal() {
        use herdr::api::schema::FileOutcome;
        let outcome = |error: Option<&str>| ResponseResult::FilesChanged {
            outcomes: vec![FileOutcome {
                path: "/r/a".into(),
                destination: None,
                error: error.map(str::to_owned),
                revision: Some("rev8".into()),
            }],
        };
        assert_eq!(saved_revision("/r/a", outcome(None)), Ok("rev8".into()));
        assert_eq!(
            saved_revision("/r/a", outcome(Some("changed"))),
            Err("changed".into())
        );
    }

    #[test]
    fn layout_actions_build_their_methods_with_focus() {
        assert!(
            matches!(new_tab("w1", false), Some(Method::TabCreate(params)) if params.workspace_id.as_deref() == Some("w1") && params.focus)
        );
        assert!(
            matches!(split("p1", true, false), Some(Method::PaneSplit(params)) if params.target_pane_id.as_deref() == Some("p1") && params.direction == herdr::api::schema::SplitDirection::Down && params.focus)
        );
        assert!(
            matches!(split("p1", false, false), Some(Method::PaneSplit(params)) if params.direction == herdr::api::schema::SplitDirection::Right)
        );
        assert!(
            matches!(close_pane("p1"), Some(Method::PaneClose(target)) if target.pane_id == "p1")
        );
        assert!(
            matches!(new_space("/repo"), Some(Method::WorkspaceCreate(params)) if params.cwd.as_deref() == Some("/repo") && params.focus)
        );
    }

    #[test]
    fn layout_and_pane_methods_carry_their_targets() {
        use herdr::api::schema::PaneDirection;
        assert!(
            matches!(focus_direction(Direction::Left), Some(Method::PaneFocusDirection(p)) if p.direction == PaneDirection::Left)
        );
        assert!(
            matches!(resize_pane(Direction::Down), Some(Method::PaneResize(p)) if p.direction == PaneDirection::Down)
        );
        assert!(
            matches!(swap_pane(Direction::Right), Some(Method::PaneSwap(p)) if p.direction == Some(PaneDirection::Right))
        );
        assert!(matches!(toggle_zoom(), Some(Method::PaneZoom(_))));
        assert!(
            matches!(rename_pane("p1", ""), Some(Method::PaneRename(p)) if p.pane_id == "p1" && p.label.is_none())
        );
        assert!(
            matches!(edit_scrollback("p1"), Some(Method::PaneEditScrollback(t)) if t.pane_id == "p1")
        );
        assert!(matches!(
            right_click_to_program("p1", true),
            Some(Method::PaneInputSet(_))
        ));
        assert!(
            matches!(activate_link("p1", 3, 4), Some(Method::PaneLinkActivate(p)) if p.col == 3 && p.viewport_row == 4)
        );
        assert!(
            matches!(move_tab("t1", 2), Some(Method::TabMove(p)) if p.tab_id == "t1" && p.insert_index == 2)
        );
        assert!(
            matches!(move_space("w1", 0), Some(Method::WorkspaceMove(p)) if p.workspace_id == "w1")
        );
        assert!(
            matches!(move_spaces(&["w1".into()], Some("w2")), Some(Method::WorkspaceMoveBlock(p)) if p.before_workspace_id.as_deref() == Some("w2"))
        );
        assert!(matches!(
            reload_config(),
            Some(Method::ServerReloadConfig(_))
        ));
        assert!(
            matches!(invoke_command("c1", Some("w1"), None, Some("p1")), Some(Method::CommandInvoke(p)) if p.command_id == "c1" && p.pane_id.as_deref() == Some("p1"))
        );
        assert!(matches!(
            list_integrations(),
            Some(Method::IntegrationList(_))
        ));
        assert!(matches!(
            install_integration("claude"),
            Some(Method::IntegrationInstall(_))
        ));
        assert!(matches!(
            dismiss_announcement("a", "1"),
            Some(Method::ProductAnnouncementDismiss(_))
        ));
        assert!(matches!(
            dismiss_release_notes("1.0"),
            Some(Method::ReleaseNotesDismiss(_))
        ));
        assert!(
            matches!(word_motion("p1", 5, 2, true, 7), Some(Method::PaneCopyMotion(p)) if p.cursor.row == 5 && p.content_revision == Some(7))
        );
        assert!(
            matches!(search_pane("p1", "err", (9, 0), false, 7), Some(Method::PaneCopySearch(p)) if p.query == "err" && p.content_revision == 7)
        );
    }

    #[test]
    fn picker_methods_carry_their_targets() {
        assert!(
            matches!(worktree_list("w1"), Some(Method::WorktreeList(p)) if p.workspace_id.as_deref() == Some("w1"))
        );
        assert!(
            matches!(worktree_create("w1", "feat"), Some(Method::WorktreeCreate(p)) if p.branch.as_deref() == Some("feat") && p.focus)
        );
        assert!(
            matches!(worktree_open("w1", "/r/wt"), Some(Method::WorktreeOpen(p)) if p.path.as_deref() == Some("/r/wt"))
        );
        assert!(
            matches!(worktree_remove("w2", true), Some(Method::WorktreeRemove(p)) if p.force && p.workspace_id == "w2")
        );
        assert!(matches!(preview_list(), Some(Method::PreviewList(_))));
        assert!(
            matches!(preview_start("/r/site", None, None), Some(Method::PreviewStart(p)) if p.root == "/r/site" && p.entry.is_none())
        );
        assert!(
            matches!(preview_start("/r", Some("/r/site/index.html"), Some("p1")), Some(Method::PreviewStart(p)) if p.root == "/r" && p.entry.as_deref() == Some("/r/site/index.html") && p.pane_id.as_deref() == Some("p1"))
        );
        assert!(
            matches!(preview_stop("pv1"), Some(Method::PreviewStop(p)) if p.preview_id == "pv1")
        );
        assert!(matches!(assist_products(), Some(Method::AssistProducts(_))));
        assert!(matches!(assist_list(), Some(Method::AssistList(_))));
        assert!(
            matches!(assist_start("p1", &serde_json::json!("claude")), Some(Method::AssistStart(p)) if p.pane_id == "p1")
        );
        assert!(matches!(ssh_hosts(), Some(Method::SshHosts(_))));
        assert!(matches!(ssh_open("devbox"), Some(Method::SshOpen(p)) if p.host == "devbox"));
        assert!(matches!(
            container_list(None),
            Some(Method::ContainerList(_))
        ));
        assert!(
            matches!(container_list(Some("devbox")), Some(Method::SshContainerList(p)) if p.host == "devbox")
        );
        assert!(
            matches!(container_open(None, "app"), Some(Method::ContainerOpen(p)) if p.container == "app")
        );
        assert!(
            matches!(container_open(Some("devbox"), "app"), Some(Method::SshContainerOpen(p)) if p.host == "devbox")
        );
        assert!(matches!(task_list(), Some(Method::TaskList(_))));
        assert!(matches!(task_result("t1"), Some(Method::TaskResult(p)) if p.task_id == "t1"));
        assert!(
            matches!(pane_recent("p1", 40), Some(Method::PaneRead(p)) if p.pane_id == "p1" && p.lines == Some(40))
        );
    }

    #[test]
    fn a_host_is_named_by_the_ssh_alias_or_container_behind_its_pane() {
        let mut snapshot = crate::model::tests_support::snapshot();
        let pane = FileHost::Pane("pa".into());
        snapshot.panes[0].ssh_host = Some("buildbox".into());
        assert_eq!(host_name(&snapshot, &pane), "ssh buildbox");
        snapshot.panes[0].ssh_host = None;
        snapshot.panes[0].container = Some("docker://api".into());
        assert_eq!(host_name(&snapshot, &pane), "container docker://api");
        snapshot.panes[0].ssh_host = Some("buildbox".into());
        assert_eq!(
            host_name(&snapshot, &pane),
            "ssh buildbox container docker://api"
        );
        assert_eq!(
            host_name(&snapshot, &FileHost::Pane("gone".into())),
            "pane gone"
        );
        assert_eq!(host_name(&snapshot, &FileHost::Local), "host");
    }

    #[test]
    fn the_tree_holds_a_file_only_from_its_own_space_and_host() {
        let snapshot = crate::model::tests_support::snapshot();
        let here = file_host(&snapshot, "a");
        assert!(tree_holds(&snapshot, Some("a"), "a", &here));
        assert!(!tree_holds(&snapshot, Some("b"), "a", &here));
        assert!(!tree_holds(&snapshot, None, "a", &here));
        assert!(!tree_holds(
            &snapshot,
            Some("a"),
            "a",
            &FileHost::Pane("elsewhere".into())
        ));
    }

    #[test]
    fn a_path_is_stated_where_it_was_read_from() {
        assert!(
            matches!(stat(&FileHost::Local, "/r/x"), Some(Method::FileStat(p)) if p.path == "/r/x")
        );
        assert!(
            matches!(stat(&FileHost::Pane("pb".into()), "/srv/x"), Some(Method::PaneFileStat(p)) if p.pane_id == "pb" && p.path == "/srv/x")
        );
    }

    #[test]
    fn a_hidden_machine_stops_its_surface_stream() {
        assert!(
            matches!(surface_active(false), Some(Method::ClientShellSurfaceSet(params)) if !params.active)
        );
        assert!(
            matches!(surface_active(true), Some(Method::ClientShellSurfaceSet(params)) if params.active)
        );
    }

    #[test]
    fn tabs_and_spaces_are_renamed_and_closed_by_id() {
        assert!(
            matches!(rename_tab("t1", "build"), Some(Method::TabRename(params)) if params.tab_id == "t1" && params.label == "build")
        );
        assert!(matches!(close_tab("t1"), Some(Method::TabClose(target)) if target.tab_id == "t1"));
        assert!(
            matches!(rename_space("w1", "api"), Some(Method::WorkspaceRename(params)) if params.workspace_id == "w1" && params.label == "api")
        );
        assert!(
            matches!(close_space("w1"), Some(Method::WorkspaceClose(params)) if params.workspace_id == "w1" && !params.close_group)
        );
    }

    #[test]
    fn a_file_opens_in_the_spaces_editor_through_the_host_or_its_pane() {
        let mut snapshot = crate::model::tests_support::snapshot();
        let Some(Method::PaneOpenFile(params)) =
            open_in_editor(&snapshot, "a", "/repo/src/main.rs", Some(12))
        else {
            panic!("a host space opens through pane.open_file");
        };
        assert_eq!(params.pane_id.as_deref(), Some("pa"));
        assert_eq!(params.path, "/repo/src/main.rs");
        assert_eq!(params.line.map(|line| line.get()), Some(12));
        assert_eq!(params.mode, herdr::api::schema::OpenFileMode::Editor);

        snapshot.panes[0].ssh_host = Some("buildbox".into());
        let Some(Method::PaneDirectoryOpenFile(params)) =
            open_in_editor(&snapshot, "a", "/srv/a", None)
        else {
            panic!("an ssh space opens through its pane");
        };
        assert_eq!(params.pane_id, "pa");
        assert_eq!(params.line, None);
        assert!(open_in_editor(&snapshot, "missing", "/a", None).is_none());
    }

    #[test]
    fn a_command_runs_on_a_file_where_it_was_read_from() {
        let mut snapshot = crate::model::tests_support::snapshot();
        let argv = vec!["vd".to_owned(), "{file}".to_owned()];
        // Why an ssh pane in front: a host file keeps going to the host
        // after the space's pane moved off it.
        snapshot.panes[0].ssh_host = Some("buildbox".into());
        let Some(("pane.open_file_with", Method::PaneOpenFileWith(params))) = open_file_with(
            &snapshot,
            "a",
            &FileHost::Local,
            "/repo/a.tsv",
            Some(3),
            &argv,
        ) else {
            panic!("a host file runs through pane.open_file_with");
        };
        assert_eq!(params.pane_id.as_deref(), Some("pa"));
        assert_eq!(params.line.map(|line| line.get()), Some(3));
        assert_eq!(params.argv, argv);

        snapshot.panes[0].ssh_host = None;
        let host = FileHost::Pane("pb".into());
        let Some(("pane.directory.open_file_with", Method::PaneDirectoryOpenFileWith(params))) =
            open_file_with(&snapshot, "a", &host, "/srv/a.tsv", None, &argv)
        else {
            panic!("an off-host file runs through the pane it was read through");
        };
        assert_eq!(params.pane_id, "pb");
        assert_eq!(params.line, None);
    }

    #[test]
    fn requests_go_out_one_at_a_time_in_order() {
        let now = std::time::Instant::now();
        let mut queue = RequestQueue::default();
        queue.push("r1".into(), focus_tab("t1"));
        queue.push("r2".into(), focus_tab("t2"));
        assert_eq!(queue.next(now).map(|(id, _)| id).as_deref(), Some("r1"));
        assert!(queue.next(now).is_none(), "r2 waits for r1's answer");
        assert!(
            !queue.finish("r2"),
            "an answer to another request does not free the lane"
        );
        assert!(queue.finish("r1"));
        assert_eq!(queue.next(now).map(|(id, _)| id).as_deref(), Some("r2"));
        assert!(queue.finish("r2"));
        assert!(queue.is_idle());
    }

    #[test]
    fn an_unanswered_request_is_given_up_after_the_timeout() {
        let start = std::time::Instant::now();
        let timeout = std::time::Duration::from_secs(30);
        let mut queue = RequestQueue::default();
        queue.push("lost".into(), focus_tab("t1"));
        queue.push("next".into(), focus_tab("t2"));
        queue.next(start);
        assert_eq!(
            queue.expire(start + std::time::Duration::from_secs(5), timeout),
            None
        );
        assert_eq!(
            queue.expire(start + timeout, timeout).as_deref(),
            Some("lost")
        );
        assert_eq!(
            queue.next(start + timeout).map(|(id, _)| id).as_deref(),
            Some("next")
        );
    }

    #[test]
    fn the_cell_under_the_pointer_names_its_pane() {
        let panes = [
            surface_pane("left", 0, false, None),
            surface_pane("right", 11, false, None),
        ];
        assert_eq!(
            pane_at(&panes, 3, 2).map(|p| p.pane_id.as_str()),
            Some("left")
        );
        assert_eq!(
            pane_at(&panes, 12, 2).map(|p| p.pane_id.as_str()),
            Some("right")
        );
        assert!(pane_at(&panes, 10, 2).is_none(), "the border between them");
    }

    #[test]
    fn the_wheel_scrolls_history_unless_the_application_wants_the_mouse() {
        assert_eq!(
            wheel(&surface_pane("p", 0, true, Some((0, 50))), true),
            Wheel::Forward
        );
        assert!(matches!(
            wheel(&surface_pane("p", 0, false, Some((0, 50))), true),
            Wheel::Scroll(method)
                if matches!(&*method, Method::PaneScroll(params) if params.offset_from_bottom == 3)
        ));
        assert!(matches!(
            wheel(&surface_pane("p", 0, false, Some((49, 50))), true),
            Wheel::Scroll(method)
                if matches!(&*method, Method::PaneScroll(params) if params.offset_from_bottom == 50)
        ));
        assert_eq!(
            wheel(&surface_pane("p", 0, false, Some((0, 50))), false),
            Wheel::Nothing
        );
    }
}
