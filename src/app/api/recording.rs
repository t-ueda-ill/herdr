//! `recording.start` and `recording.stop`: record a space or a pane while
//! the server runs.

use crate::api::schema::{
    RecordingStartParams, RecordingStopParams, RecordingTarget, ResponseResult,
};
use crate::app::App;
use crate::recording::RecordingSettings;

use super::responses::{encode_error, encode_success};

impl App {
    pub(super) fn handle_recording_start(
        &mut self,
        id: String,
        params: RecordingStartParams,
    ) -> String {
        if let Err(refusal) = session_log_allows(crate::recording::session_recording()) {
            return refusal.encode(id);
        }
        let settings = match recording_settings(&params) {
            Ok(settings) => settings,
            Err(message) => return encode_error(id, "invalid_params", message),
        };
        let applied = match &params.target {
            RecordingTarget::Workspace { workspace_id } => self
                .parse_workspace_id(workspace_id)
                .map(|ws_idx| (ws_idx, None)),
            RecordingTarget::Pane { pane_id } => {
                self.parse_pane_id(pane_id).and_then(|(ws_idx, pane)| {
                    let terminal_id = self.state.workspaces[ws_idx].terminal_id(pane)?;
                    Some((ws_idx, Some(terminal_id.clone())))
                })
            }
        };
        let Some((ws_idx, terminal_id)) = applied else {
            return target_not_found(id, &params.target);
        };
        // Why refuse instead of ok: the pane keeps its own folder and input
        // choice, so ok would tell the caller its `dir` and `input` apply.
        if let Some(recording) = terminal_id
            .as_ref()
            .and_then(|terminal_id| self.state.terminals.get(terminal_id))
            .and_then(|terminal| terminal.recording.as_ref())
        {
            return encode_error(
                id,
                "already_recording",
                format!("the pane already records into {}", recording.dir.display()),
            );
        }
        // Why check the folder here: the writer reports a bad folder only on
        // the pane, after the dialog closed.
        if let Err(message) = crate::recording::prepare(&settings) {
            return encode_error(id, "recording_unavailable", message);
        }
        match terminal_id {
            None => self.state.start_space_recording(ws_idx, settings),
            Some(terminal_id) => self.state.start_terminal_recording(&terminal_id, settings),
        }
        self.sync_pane_recordings();
        encode_success(id, ResponseResult::Ok {})
    }

    pub(super) fn handle_recording_stop(
        &mut self,
        id: String,
        params: RecordingStopParams,
    ) -> String {
        // Why refuse a stop too: answering ok would tell the caller that
        // output or typed input no longer reaches the disk while it does.
        if let Err(refusal) = session_log_allows(crate::recording::session_recording()) {
            return refusal.encode(id);
        }
        match &params.target {
            RecordingTarget::Workspace { workspace_id } => {
                let Some(ws_idx) = self.parse_workspace_id(workspace_id) else {
                    return target_not_found(id, &params.target);
                };
                self.state.stop_space_recording(ws_idx);
            }
            RecordingTarget::Pane { pane_id } => {
                let Some(terminal_id) = self.parse_pane_id(pane_id).and_then(|(ws_idx, pane)| {
                    self.state.workspaces[ws_idx].terminal_id(pane).cloned()
                }) else {
                    return target_not_found(id, &params.target);
                };
                self.state.set_terminal_recording(&terminal_id, None);
                // Why mark it decided: a pane split in the same batch is not
                // known yet, and the sync would hand it the space's choice.
                self.recording_known.insert(terminal_id);
            }
        }
        self.sync_pane_recordings();
        encode_success(id, ResponseResult::Ok {})
    }
}

struct SessionLogRefusal;

impl SessionLogRefusal {
    fn encode(self, id: String) -> String {
        encode_error(
            id,
            "session_recording",
            "this session records every pane (herdr --log)",
        )
    }
}

/// Under `--log` every pane already records, and that choice changes only at
/// launch, so neither method may act on one space or pane.
fn session_log_allows(session: Option<RecordingSettings>) -> Result<(), SessionLogRefusal> {
    match session {
        Some(_) => Err(SessionLogRefusal),
        None => Ok(()),
    }
}

/// The folder as the server will use it. Why only absolute paths after `~`:
/// the server runs in another folder than the client that typed the path.
fn recording_settings(params: &RecordingStartParams) -> Result<RecordingSettings, String> {
    let raw = params.dir.trim();
    if raw.is_empty() {
        return Err("recording needs a folder".into());
    }
    let dir = crate::worktree::expand_tilde_path(raw);
    if !dir.is_absolute() {
        return Err(format!(
            "{raw}: use an absolute path or one that starts with ~"
        ));
    }
    if dir.exists() && !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    Ok(RecordingSettings {
        dir,
        input: params.input,
    })
}

fn target_not_found(id: String, target: &RecordingTarget) -> String {
    match target {
        RecordingTarget::Workspace { workspace_id } => encode_error(
            id,
            "workspace_not_found",
            format!("workspace {workspace_id} not found"),
        ),
        RecordingTarget::Pane { pane_id } => {
            encode_error(id, "pane_not_found", format!("pane {pane_id} not found"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

    fn app() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("a"), Workspace::test_new("b")];
        app.state.ensure_test_terminals();
        app
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("herdr-recording-api-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn root_terminal(app: &App, ws_idx: usize) -> &crate::terminal::TerminalState {
        let tab = &app.state.workspaces[ws_idx].tabs[0];
        &app.state.terminals[tab.terminal_id(tab.root_pane).unwrap()]
    }

    fn response(text: &str) -> serde_json::Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn starting_a_space_records_it_and_stopping_it_clears_it() {
        let mut app = app();
        let dir = temp_dir("space");
        let workspace_id = app.public_workspace_id(0);
        let target = RecordingTarget::Workspace { workspace_id };

        let started = response(&app.handle_recording_start(
            "1".into(),
            RecordingStartParams {
                target: target.clone(),
                dir: dir.display().to_string(),
                input: true,
            },
        ));

        assert!(started.get("error").is_none(), "{started}");
        let expected = RecordingSettings {
            dir: dir.clone(),
            input: true,
        };
        assert_eq!(app.state.workspaces[0].recording.as_ref(), Some(&expected));
        assert_eq!(root_terminal(&app, 0).recording.as_ref(), Some(&expected));
        assert!(root_terminal(&app, 1).recording.is_none());
        assert!(dir.join(crate::recording::session_folder_name()).is_dir());

        let stopped =
            response(&app.handle_recording_stop("2".into(), RecordingStopParams { target }));

        assert!(stopped.get("error").is_none(), "{stopped}");
        assert!(app.state.workspaces[0].recording.is_none());
        assert!(root_terminal(&app, 0).recording.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stopping_a_pane_split_in_the_same_batch_keeps_it_stopped() {
        let mut app = app();
        let dir = temp_dir("batch");
        let workspace_id = app.public_workspace_id(0);
        app.handle_recording_start(
            "1".into(),
            RecordingStartParams {
                target: RecordingTarget::Workspace { workspace_id },
                dir: dir.display().to_string(),
                input: true,
            },
        );
        app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        app.state.ensure_test_terminals();
        let split = app.state.workspaces[0].tabs[0]
            .layout
            .pane_ids()
            .into_iter()
            .find(|pane| *pane != app.state.workspaces[0].tabs[0].root_pane)
            .unwrap();
        let pane_id = app.public_pane_id(0, split).unwrap();

        app.handle_recording_stop(
            "2".into(),
            RecordingStopParams {
                target: RecordingTarget::Pane { pane_id },
            },
        );

        let tab = &app.state.workspaces[0].tabs[0];
        let split_terminal = tab.terminal_id(split).unwrap();
        assert!(app.state.terminals[split_terminal].recording.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn starting_a_pane_records_only_that_pane() {
        let mut app = app();
        let dir = temp_dir("pane");
        let pane = app.state.workspaces[1].tabs[0].root_pane;
        let pane_id = app.public_pane_id(1, pane).unwrap();

        let started = response(&app.handle_recording_start(
            "1".into(),
            RecordingStartParams {
                target: RecordingTarget::Pane { pane_id },
                dir: dir.display().to_string(),
                input: false,
            },
        ));

        assert!(started.get("error").is_none(), "{started}");
        assert!(app.state.workspaces[1].recording.is_none());
        assert!(root_terminal(&app, 1).recording.is_some());
        assert!(root_terminal(&app, 0).recording.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn starting_a_pane_that_already_records_is_refused_and_keeps_its_folder() {
        let mut app = app();
        let first = temp_dir("first");
        let pane = app.state.workspaces[0].tabs[0].root_pane;
        let pane_id = app.public_pane_id(0, pane).unwrap();
        let start = |dir: &std::path::Path| RecordingStartParams {
            target: RecordingTarget::Pane {
                pane_id: pane_id.clone(),
            },
            dir: dir.display().to_string(),
            input: false,
        };
        app.handle_recording_start("1".into(), start(&first));

        let refused = response(&app.handle_recording_start("2".into(), start(&temp_dir("second"))));

        assert_eq!(refused["error"]["code"], "already_recording");
        assert_eq!(
            root_terminal(&app, 0)
                .recording
                .as_ref()
                .map(|r| r.dir.clone()),
            Some(first.clone())
        );
        let _ = std::fs::remove_dir_all(first);
    }

    #[test]
    fn a_relative_folder_is_refused_because_the_server_runs_elsewhere() {
        let mut app = app();
        let workspace_id = app.public_workspace_id(0);

        let refused = response(&app.handle_recording_start(
            "1".into(),
            RecordingStartParams {
                target: RecordingTarget::Workspace { workspace_id },
                dir: "logs".into(),
                input: false,
            },
        ));

        assert_eq!(refused["error"]["code"], "invalid_params");
        assert!(app.state.workspaces[0].recording.is_none());
    }

    #[test]
    fn a_folder_that_cannot_take_files_is_refused_before_anything_records() {
        let mut app = app();
        let root = temp_dir("blocked");
        std::fs::create_dir_all(&root).unwrap();
        let blocker = root.join("file");
        std::fs::write(&blocker, b"").unwrap();
        let workspace_id = app.public_workspace_id(0);

        let refused = response(&app.handle_recording_start(
            "1".into(),
            RecordingStartParams {
                target: RecordingTarget::Workspace { workspace_id },
                dir: blocker.join("below").display().to_string(),
                input: false,
            },
        ));

        assert_eq!(refused["error"]["code"], "recording_unavailable");
        assert!(app.state.workspaces[0].recording.is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn under_log_both_start_and_stop_are_refused_as_session_recording() {
        let session = RecordingSettings {
            dir: "/logs".into(),
            input: false,
        };

        let refusal =
            session_log_allows(Some(session)).map_err(|refusal| refusal.encode("1".into()));

        assert_eq!(
            response(&refusal.unwrap_err())["error"]["code"],
            "session_recording"
        );
        assert!(session_log_allows(None).is_ok());
    }

    #[test]
    fn an_unknown_space_is_reported_as_not_found() {
        let mut app = app();

        let refused = response(&app.handle_recording_stop(
            "1".into(),
            RecordingStopParams {
                target: RecordingTarget::Workspace {
                    workspace_id: "w_missing".into(),
                },
            },
        ));

        assert_eq!(refused["error"]["code"], "workspace_not_found");
    }
}
