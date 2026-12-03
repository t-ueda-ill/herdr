use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::api::schema::{ErrorResponse, PaneOpenEditorParams, ResponseResult, SuccessResponse};
use crate::app::App;
use crate::events::AppEvent;
use crate::workspace::Workspace;

static EDITED: Mutex<Option<PathBuf>> = Mutex::new(None);

fn recording_editor(path: &Path) -> std::io::Result<Vec<String>> {
    *EDITED.lock().unwrap() = Some(path.to_path_buf());
    Ok(vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()])
}

fn unsupported_editor(_path: &Path) -> std::io::Result<Vec<String>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no editor here",
    ))
}

/// Two panes in one tab; the first is focused and the tab is not zoomed.
fn app_with_two_panes() -> (App, crate::layout::PaneId, String, String) {
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        &crate::config::Config::default(),
        crate::app::AppPolicy::TEST,
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    let mut workspace = Workspace::test_new("editor");
    let focused = workspace.tabs[0].root_pane;
    let other = workspace.test_split(ratatui::layout::Direction::Horizontal);
    workspace.tabs[0].layout.focus_pane(focused);
    app.state.workspaces = vec![workspace];
    app.state.ensure_test_terminals();
    app.state.active = Some(0);
    app.state.selected = 0;
    app.state.mode = crate::app::Mode::Terminal;
    for pane in [focused, other] {
        app.state.insert_test_runtime(
            pane,
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(20, 5, 1000, b""),
        );
    }
    let focused_id = app.public_pane_id(0, focused).unwrap();
    let other_id = app.public_pane_id(0, other).unwrap();
    (app, focused, focused_id, other_id)
}

fn params(pane_id: Option<String>, path: &str) -> PaneOpenEditorParams {
    PaneOpenEditorParams {
        workspace_id: None,
        pane_id,
        path: path.into(),
    }
}

fn error_code(response: &str) -> String {
    serde_json::from_str::<ErrorResponse>(response)
        .unwrap_or_else(|err| panic!("expected error ({err}): {response}"))
        .error
        .code
}

fn file_in_temp_dir(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("herdr-open-editor-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("notes.md");
    std::fs::write(&file, "notes").unwrap();
    (dir, file)
}

#[tokio::test]
async fn open_editor_rejects_directories_relative_paths_and_stale_targets() {
    let (mut app, _, focused_id, other_id) = app_with_two_panes();
    let (dir, file) = file_in_temp_dir("reject");
    let file = file.display().to_string();

    for (params, code) in [
        (params(None, "notes.md"), "invalid_params"),
        (params(None, "../notes.md"), "invalid_params"),
        (
            params(Some(focused_id), &dir.display().to_string()),
            "invalid_params",
        ),
        (params(Some(other_id), &file), "stale_pane_target"),
        (params(Some("w404:p1".into()), &file), "pane_not_found"),
    ] {
        let response = app.handle_pane_open_editor_with("edit".into(), params, recording_editor);
        assert_eq!(error_code(&response), code);
    }
    assert!(app.overlay_panes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn open_editor_refuses_a_focused_pane_that_failed_to_restore() {
    let (mut app, focused, focused_id, _) = app_with_two_panes();
    let (dir, file) = file_in_temp_dir("not-live");
    let terminal_id = app.state.workspaces[0]
        .terminal_id(focused)
        .unwrap()
        .clone();
    app.state
        .terminals
        .get_mut(&terminal_id)
        .unwrap()
        .restore_error = Some("gone".into());

    let response = app.handle_pane_open_editor_with(
        "edit".into(),
        params(Some(focused_id), &file.display().to_string()),
        recording_editor,
    );

    assert_eq!(error_code(&response), "pane_not_live");
    assert!(app.overlay_panes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn open_editor_reports_an_unsupported_platform() {
    let (mut app, _, _, _) = app_with_two_panes();
    let (dir, file) = file_in_temp_dir("unsupported");

    let response = app.handle_pane_open_editor_with(
        "edit".into(),
        params(None, &file.display().to_string()),
        unsupported_editor,
    );

    assert_eq!(error_code(&response), "platform_unsupported");
    assert!(app.overlay_panes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn open_editor_zooms_an_overlay_pane_that_closes_back_to_the_previous_focus() {
    let (mut app, focused, _, _) = app_with_two_panes();
    let (dir, _) = file_in_temp_dir("overlay");
    // A file that does not exist yet is accepted: the editor creates it.
    let new_file = dir.join("new.md");

    let response = app.handle_pane_open_editor_with(
        "edit".into(),
        params(None, &new_file.display().to_string()),
        recording_editor,
    );

    let success: SuccessResponse = serde_json::from_str(&response)
        .unwrap_or_else(|err| panic!("expected success ({err}): {response}"));
    let ResponseResult::PaneInfo { pane } = success.result else {
        panic!("expected pane info: {response}");
    };
    assert!(pane.focused);
    assert_eq!(EDITED.lock().unwrap().as_deref(), Some(new_file.as_path()));
    let (_, editor_pane) = app.parse_pane_id(&pane.pane_id).unwrap();
    let overlay = app.overlay_panes.get(&editor_pane).expect("overlay pane");
    assert_eq!(overlay.previous_focus, focused);
    assert!(!overlay.previous_zoomed);
    assert!(overlay.temp_files.is_empty());
    let tab = &app.state.workspaces[0].tabs[0];
    assert!(tab.zoomed);
    assert_eq!(tab.layout.focused(), editor_pane);

    app.handle_internal_event(AppEvent::PaneDied {
        pane_id: editor_pane,
        exit_reason: crate::platform::ChildExitReason::Exited,
        exit_code: None,
    });

    let tab = &app.state.workspaces[0].tabs[0];
    assert_eq!(tab.layout.focused(), focused);
    assert!(!tab.zoomed);
    assert!(app.overlay_panes.is_empty());
    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
    let _ = std::fs::remove_dir_all(dir);
}

static OPENED: Mutex<Option<(PathBuf, Option<u32>, crate::api::schema::OpenFileMode)>> =
    Mutex::new(None);

fn recording_opener(
    path: &Path,
    line: Option<std::num::NonZeroU32>,
    mode: crate::api::schema::OpenFileMode,
) -> std::io::Result<Vec<String>> {
    *OPENED.lock().unwrap() = Some((path.to_path_buf(), line.map(|line| line.get()), mode));
    Ok(vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()])
}

fn open_params(
    path: &Path,
    line: Option<u32>,
    mode: crate::api::schema::OpenFileMode,
) -> crate::api::schema::PaneOpenFileParams {
    crate::api::schema::PaneOpenFileParams {
        path: path.display().to_string(),
        line: line.and_then(std::num::NonZeroU32::new),
        mode,
        ..Default::default()
    }
}

#[tokio::test]
async fn open_file_passes_the_line_and_mode_and_opens_an_overlay() {
    use crate::api::schema::OpenFileMode;
    let (mut app, focused, _, _) = app_with_two_panes();
    let (dir, file) = file_in_temp_dir("open-file");

    let response = app.handle_pane_open_file_with(
        "open".into(),
        open_params(&file, Some(7), OpenFileMode::Pager),
        recording_opener,
    );

    let success: SuccessResponse = serde_json::from_str(&response)
        .unwrap_or_else(|err| panic!("expected success ({err}): {response}"));
    let ResponseResult::PaneInfo { pane } = success.result else {
        panic!("expected pane info: {response}");
    };
    assert_eq!(
        *OPENED.lock().unwrap(),
        Some((file.clone(), Some(7), OpenFileMode::Pager))
    );
    let (_, overlay) = app.parse_pane_id(&pane.pane_id).unwrap();
    assert_eq!(app.overlay_panes[&overlay].previous_focus, focused);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn open_file_needs_an_existing_file_only_for_the_pager() {
    use crate::api::schema::OpenFileMode;
    let (mut app, _, _, _) = app_with_two_panes();
    let (dir, _) = file_in_temp_dir("open-missing");
    let missing = dir.join("missing.md");

    let pager = app.handle_pane_open_file_with(
        "open".into(),
        open_params(&missing, None, OpenFileMode::Pager),
        recording_opener,
    );
    let directory = app.handle_pane_open_file_with(
        "open".into(),
        open_params(&dir, None, OpenFileMode::Editor),
        recording_opener,
    );

    assert_eq!(error_code(&pager), "not_found");
    assert_eq!(error_code(&directory), "invalid_params");
    assert!(app.overlay_panes.is_empty());
    let editor = app.handle_pane_open_file_with(
        "open".into(),
        open_params(&missing, None, OpenFileMode::Editor),
        recording_opener,
    );
    assert!(
        serde_json::from_str::<SuccessResponse>(&editor).is_ok(),
        "{editor}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn open_file_with_runs_the_clients_program_and_refuses_an_empty_one() {
    let (mut app, focused, _, _) = app_with_two_panes();
    let (dir, file) = file_in_temp_dir("open-file-with");
    let with = |argv: Vec<String>| crate::api::schema::PaneOpenFileWithParams {
        path: file.display().to_string(),
        line: std::num::NonZeroU32::new(4),
        argv,
        ..Default::default()
    };

    let empty = app.handle_pane_open_file_with_argv("open".into(), with(Vec::new()));
    let directory = app.handle_pane_open_file_with_argv(
        "open".into(),
        crate::api::schema::PaneOpenFileWithParams {
            path: dir.display().to_string(),
            ..with(vec!["/bin/sh".into()])
        },
    );
    assert_eq!(error_code(&empty), "invalid_params");
    assert_eq!(error_code(&directory), "invalid_params");
    assert!(app.overlay_panes.is_empty());

    let response = app.handle_pane_open_file_with_argv(
        "open".into(),
        with(vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()]),
    );
    let success: SuccessResponse = serde_json::from_str(&response)
        .unwrap_or_else(|err| panic!("expected success ({err}): {response}"));
    let ResponseResult::PaneInfo { pane } = success.result else {
        panic!("expected pane info: {response}");
    };
    let (_, overlay) = app.parse_pane_id(&pane.pane_id).unwrap();
    assert_eq!(app.overlay_panes[&overlay].previous_focus, focused);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn file_with_argv_fills_in_the_file_and_line() {
    let argv = vec!["code".into(), "--goto".into(), "{file}:{line}".into()];
    assert_eq!(
        crate::api::schema::file_with_argv(&argv, "/a b.rs", std::num::NonZeroU32::new(9)),
        ["code", "--goto", "/a b.rs:9"]
    );
    assert_eq!(
        crate::api::schema::file_with_argv(&argv, "/a.rs", None),
        ["code", "--goto", "/a.rs:1"]
    );
    assert_eq!(
        crate::api::schema::file_with_argv(&argv, "/r-{line}.tsv", None),
        ["code", "--goto", "/r-{line}.tsv:1"],
        "a path is passed as it is written"
    );
}

/// Runs a pager request through its worker and the event it sends back,
/// as the server does.
async fn open_in_pager(app: &mut App, path: &Path) -> String {
    let (respond_to, response_rx) = std::sync::mpsc::channel();
    let request = crate::api::schema::Request {
        id: "open".into(),
        method: crate::api::schema::Method::PaneOpenFile(open_params(
            path,
            None,
            crate::api::schema::OpenFileMode::Pager,
        )),
    };
    assert!(app.handle_deferred_host_pager_request(request, respond_to));
    let event = tokio::time::timeout(std::time::Duration::from_secs(10), app.event_rx.recv())
        .await
        .expect("the probe should finish")
        .expect("an event");
    let AppEvent::HostPagerProbed(result) = event else {
        panic!("unexpected event: {event:?}");
    };
    app.handle_host_pager_probed_with(*result, recording_opener);
    response_rx.try_recv().expect("answered")
}

#[tokio::test]
async fn the_pager_refuses_a_binary_file_but_the_editor_opens_it() {
    use crate::api::schema::OpenFileMode;
    let (mut app, _, _, _) = app_with_two_panes();
    let (dir, _) = file_in_temp_dir("open-binary");
    let binary = dir.join("image.bin");
    std::fs::write(&binary, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").unwrap();

    let pager = open_in_pager(&mut app, &binary).await;

    assert_eq!(error_code(&pager), "binary_file");
    assert!(app.overlay_panes.is_empty());
    let editor = app.handle_pane_open_file_with(
        "open".into(),
        open_params(&binary, None, OpenFileMode::Editor),
        recording_opener,
    );
    assert!(
        serde_json::from_str::<SuccessResponse>(&editor).is_ok(),
        "{editor}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_pager_shows_text_that_is_not_utf8() {
    let (mut app, _, _, _) = app_with_two_panes();
    let (dir, _) = file_in_temp_dir("open-sjis");
    let sjis = dir.join("sjis.txt");
    std::fs::write(&sjis, b"\x82\xa0\x82\xa2\n").unwrap();

    let pager = open_in_pager(&mut app, &sjis).await;

    assert!(
        serde_json::from_str::<SuccessResponse>(&pager).is_ok(),
        "{pager}"
    );
    assert_eq!(app.overlay_panes.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_pager_check_answers_for_a_fifo_instead_of_waiting_for_a_writer() {
    let (mut app, _, _, _) = app_with_two_panes();
    let (dir, _) = file_in_temp_dir("open-fifo");
    let fifo = dir.join("pipe");
    let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

    let pager = open_in_pager(&mut app, &fifo).await;

    assert!(
        serde_json::from_str::<SuccessResponse>(&pager).is_ok(),
        "{pager}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_pager_request_naming_no_pane_keeps_the_pane_focused_when_it_was_sent() {
    let (mut app, _, _, other_id) = app_with_two_panes();
    let (dir, file) = file_in_temp_dir("open-pinned");
    let (respond_to, response_rx) = std::sync::mpsc::channel();
    let request = crate::api::schema::Request {
        id: "open".into(),
        method: crate::api::schema::Method::PaneOpenFile(open_params(
            &file,
            None,
            crate::api::schema::OpenFileMode::Pager,
        )),
    };
    assert!(app.handle_deferred_host_pager_request(request, respond_to));
    let event = tokio::time::timeout(std::time::Duration::from_secs(10), app.event_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let (_, other) = app.parse_pane_id(&other_id).unwrap();
    app.state.workspaces[0].tabs[0].layout.focus_pane(other);
    let AppEvent::HostPagerProbed(result) = event else {
        panic!("unexpected event");
    };

    assert!(!app.handle_host_pager_probed_with(*result, recording_opener));

    assert_eq!(
        error_code(&response_rx.try_recv().unwrap()),
        "stale_pane_target"
    );
    assert!(app.overlay_panes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_pager_rechecks_focus_after_the_probe() {
    let (mut app, _, _, other_id) = app_with_two_panes();
    let (dir, file) = file_in_temp_dir("open-refocus");
    let (respond_to, response_rx) = std::sync::mpsc::channel();
    let mut params = open_params(&file, None, crate::api::schema::OpenFileMode::Pager);
    params.pane_id = Some(
        app.public_pane_id(0, app.state.workspaces[0].tabs[0].root_pane)
            .unwrap(),
    );
    let request = crate::api::schema::Request {
        id: "open".into(),
        method: crate::api::schema::Method::PaneOpenFile(params),
    };
    assert!(app.handle_deferred_host_pager_request(request, respond_to));
    let event = tokio::time::timeout(std::time::Duration::from_secs(10), app.event_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let (_, other) = app.parse_pane_id(&other_id).unwrap();
    app.state.workspaces[0].tabs[0].layout.focus_pane(other);
    let AppEvent::HostPagerProbed(result) = event else {
        panic!("unexpected event");
    };

    assert!(!app.handle_host_pager_probed_with(*result, recording_opener));

    assert_eq!(
        error_code(&response_rx.try_recv().unwrap()),
        "stale_pane_target"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn open_file_rejects_line_zero_as_invalid_params() {
    let decoded = serde_json::from_value::<crate::api::schema::PaneOpenFileParams>(
        serde_json::json!({"path": "/a", "line": 0}),
    );
    assert!(decoded.is_err());
    let defaulted = serde_json::from_value::<crate::api::schema::PaneOpenFileParams>(
        serde_json::json!({"path": "/a"}),
    )
    .unwrap();
    assert_eq!(defaulted.mode, crate::api::schema::OpenFileMode::Editor);
}
