//! Starting and stopping a recording from the client: the space menu's
//! dialog, the `record_pane` shortcut and the stop confirmation.

use crossterm::event::{MouseButton, MouseEventKind};

use super::*;
use crate::api::schema::{
    Method, RecordingStartParams, RecordingStopParams, RecordingTarget, ResponseResult,
};

/// The folder the dialog offers before anything started a recording.
pub(super) const DEFAULT_RECORDING_DIR: &str = "~/herdr-logs";

/// A folder and input choice that started a recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecordingChoice {
    pub(super) dir: String,
    pub(super) input: bool,
}

/// [`RecordingChoice`] as the preferences file keeps it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(super) struct SavedRecordingChoice {
    /// The ssh profile of a remote server; absent for the local server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) profile_id: Option<String>,
    pub(super) dir: String,
    #[serde(default)]
    pub(super) input: bool,
}

pub(super) fn load_choices(
    saved: Vec<SavedRecordingChoice>,
) -> HashMap<ClientEndpointId, RecordingChoice> {
    saved
        .into_iter()
        .filter_map(|saved| {
            let endpoint_id = match saved.profile_id {
                None => ClientEndpointId::Local,
                Some(profile_id) => ClientEndpointId::Ssh(
                    crate::client::endpoint::ProfileId::parse(profile_id).ok()?,
                ),
            };
            Some((
                endpoint_id,
                RecordingChoice {
                    dir: saved.dir,
                    input: saved.input,
                },
            ))
        })
        .collect()
}

pub(super) fn saved_choices(
    choices: &HashMap<ClientEndpointId, RecordingChoice>,
) -> Vec<SavedRecordingChoice> {
    let mut saved: Vec<_> = choices
        .iter()
        .map(|(endpoint_id, choice)| SavedRecordingChoice {
            profile_id: match endpoint_id {
                ClientEndpointId::Local => None,
                ClientEndpointId::Ssh(profile_id) => Some(profile_id.to_string()),
            },
            dir: choice.dir.clone(),
            input: choice.input,
        })
        .collect();
    // Why sort: the file is rewritten often and must not churn.
    saved.sort_by(|left, right| left.profile_id.cmp(&right.profile_id));
    saved
}

#[derive(Debug)]
pub(super) struct ClientRecordingOverlay {
    pub(super) target: RecordingTarget,
    pub(super) title: String,
    pub(super) folder: TextEditor,
    pub(super) input: bool,
    pub(super) error: Option<String>,
    pub(super) starting: bool,
}

#[derive(Debug)]
pub(super) struct ClientRecordingStopOverlay {
    pub(super) target: RecordingTarget,
    pub(super) title: String,
    pub(super) detail: String,
}

impl ClientShellState {
    fn session_records_every_pane(&self) -> bool {
        self.snapshot
            .as_deref()
            .is_some_and(|snapshot| snapshot.session_recording.is_some())
    }

    fn recording_choice(&self) -> Option<&RecordingChoice> {
        self.recording_choices.get(&self.active_endpoint_id)
    }

    /// "record <name>", with the machine for a remote server: the folder is
    /// a path on that machine.
    fn recording_title(&self, name: &str) -> String {
        if self.active_endpoint_id.is_local() {
            format!("record {name}")
        } else {
            format!("record {name} on {}", self.active_endpoint_label())
        }
    }

    fn workspace_label(&self, workspace_id: &str) -> Option<String> {
        self.snapshot.as_deref().and_then(|snapshot| {
            snapshot
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == workspace_id)
                .map(|workspace| workspace.label.clone())
        })
    }

    pub(super) fn open_recording_dialog(&mut self, target: RecordingTarget) {
        let name = match &target {
            RecordingTarget::Workspace { workspace_id } => {
                let Some(label) = self.workspace_label(workspace_id) else {
                    return;
                };
                label
            }
            RecordingTarget::Pane { .. } => "pane".to_owned(),
        };
        let choice = self.recording_choice().cloned();
        let title = self.recording_title(&name);
        self.overlay = Some(ClientShellOverlay::RecordingStart(ClientRecordingOverlay {
            target,
            title,
            folder: TextEditor::new(
                choice
                    .as_ref()
                    .map_or(DEFAULT_RECORDING_DIR, |choice| choice.dir.as_str()),
                false,
            ),
            input: choice.is_some_and(|choice| choice.input),
            error: None,
            starting: false,
        }));
    }

    pub(super) fn open_recording_stop(&mut self, target: RecordingTarget) {
        let (title, detail) = match &target {
            RecordingTarget::Workspace { workspace_id } => {
                let Some(label) = self.workspace_label(workspace_id) else {
                    return;
                };
                (
                    format!("stop recording {label}?"),
                    "Its panes stop writing; the files stay.".to_owned(),
                )
            }
            RecordingTarget::Pane { .. } => (
                "stop recording this pane?".to_owned(),
                "The pane stops writing; the file stays.".to_owned(),
            ),
        };
        self.overlay = Some(ClientShellOverlay::RecordingStop(
            ClientRecordingStopOverlay {
                target,
                title,
                detail,
            },
        ));
    }

    /// `record_pane`: start the focused pane in the last folder at once, or
    /// ask to stop it when it already records.
    pub(super) fn record_focused_pane(&mut self, outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        if self.session_records_every_pane() {
            self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                "recording:session",
                "Recording every pane",
                "This session records all panes (herdr --log).",
            );
            return;
        }
        let Some((pane_id, recording)) = self.snapshot.as_deref().and_then(|snapshot| {
            let pane_id = snapshot.focused_pane_id.as_ref()?;
            let pane = snapshot
                .panes
                .iter()
                .find(|pane| &pane.pane_id == pane_id)?;
            Some((pane_id.clone(), pane.recording.is_some()))
        }) else {
            return;
        };
        let target = RecordingTarget::Pane { pane_id };
        if recording {
            self.open_recording_stop(target);
            return;
        }
        let Some(choice) = self.recording_choice().cloned() else {
            self.open_recording_dialog(target);
            return;
        };
        self.push_endpoint_method_with_kind(
            Method::RecordingStart(RecordingStartParams {
                target,
                dir: choice.dir.clone(),
                input: choice.input,
            }),
            PendingEndpointKind::RecordingStart {
                remember: choice,
                quick: true,
            },
            outcome,
        );
    }

    pub(super) fn submit_recording_dialog(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::RecordingStart(dialog)) = self.overlay.as_mut() else {
            return;
        };
        if dialog.starting {
            return;
        }
        outcome.repaint = true;
        let dir = dialog.folder.as_str().trim().to_owned();
        if dir.is_empty() {
            dialog.error = Some("folder is required".to_owned());
            return;
        }
        dialog.folder.trim_and_accept();
        dialog.starting = true;
        dialog.error = None;
        let choice = RecordingChoice {
            dir: dir.clone(),
            input: dialog.input,
        };
        let method = Method::RecordingStart(RecordingStartParams {
            target: dialog.target.clone(),
            dir,
            input: dialog.input,
        });
        if !self.push_endpoint_method_with_kind(
            method,
            PendingEndpointKind::RecordingStart {
                remember: choice,
                quick: false,
            },
            outcome,
        ) {
            if let Some(ClientShellOverlay::RecordingStart(dialog)) = self.overlay.as_mut() {
                dialog.starting = false;
            }
        }
    }

    pub(super) fn accept_recording_stop(&mut self, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::RecordingStop(confirm)) = self.overlay.take() else {
            return;
        };
        outcome.repaint = true;
        self.push_endpoint_method(
            Method::RecordingStop(RecordingStopParams {
                target: confirm.target,
            }),
            outcome,
        );
    }

    pub(super) fn handle_recording_endpoint_result(
        &mut self,
        remember: RecordingChoice,
        quick: bool,
        result: Result<ResponseResult, ClientShellEndpointError>,
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let dialog_open = matches!(self.overlay, Some(ClientShellOverlay::RecordingStart(_)));
        match result {
            Ok(_) => {
                if !quick && dialog_open {
                    self.overlay = None;
                }
                if quick {
                    self.push_endpoint_notice(
                        ClientEndpointNoticeKind::Recording,
                        "recording:started",
                        "Recording pane",
                        format!("Writing into {}", remember.dir),
                    );
                }
                let endpoint_id = self.active_endpoint_id.clone();
                if self.recording_choices.get(&endpoint_id) != Some(&remember) {
                    self.recording_choices.insert(endpoint_id, remember);
                    self.persist_chrome_preferences(outcome);
                }
            }
            // The endpoint notice already says why it failed; the dialog
            // keeps the reason next to the folder too.
            Err(error) => {
                if let Some(ClientShellOverlay::RecordingStart(dialog)) = self.overlay.as_mut() {
                    dialog.starting = false;
                    dialog.error = Some(error.message);
                }
            }
        }
    }

    pub(super) fn insert_recording_overlay_text(&mut self, text: &str) -> bool {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::RecordingStart(dialog)) if !dialog.starting => {
                if dialog.folder.insert(text) {
                    dialog.error = None;
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn toggle_recording_input(&mut self) {
        if let Some(ClientShellOverlay::RecordingStart(dialog)) = self.overlay.as_mut() {
            if !dialog.starting {
                dialog.input = !dialog.input;
            }
        }
    }

    pub(super) fn route_recording_overlay_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) -> bool {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::RecordingStop(_)) => {
                match key.code {
                    KeyCode::Enter => self.accept_recording_stop(outcome),
                    KeyCode::Esc => {
                        self.overlay = None;
                        outcome.repaint = true;
                    }
                    _ => {}
                }
                true
            }
            Some(ClientShellOverlay::RecordingStart(dialog)) => {
                outcome.repaint = true;
                match key.code {
                    KeyCode::Esc if !dialog.starting => self.overlay = None,
                    KeyCode::Enter => self.submit_recording_dialog(outcome),
                    // Why Tab: every printable key goes to the folder.
                    KeyCode::Tab | KeyCode::BackTab => self.toggle_recording_input(),
                    _ if !dialog.starting && dialog.folder.handle_key(key) == Some(true) => {
                        dialog.error = None;
                    }
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn route_recording_mouse(
        &mut self,
        kind: MouseEventKind,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        if !matches!(
            self.overlay,
            Some(ClientShellOverlay::RecordingStart(_) | ClientShellOverlay::RecordingStop(_))
        ) {
            return false;
        }
        if kind != MouseEventKind::Down(MouseButton::Left) {
            return true;
        }
        outcome.repaint = true;
        let starting = matches!(
            self.overlay,
            Some(ClientShellOverlay::RecordingStart(ClientRecordingOverlay {
                starting: true,
                ..
            }))
        );
        if super::contains(self.hits.overlay_primary, point) {
            match self.overlay {
                Some(ClientShellOverlay::RecordingStart(_)) => {
                    self.submit_recording_dialog(outcome)
                }
                _ => self.accept_recording_stop(outcome),
            }
        } else if super::contains(self.hits.overlay_secondary, point) {
            self.toggle_recording_input();
        } else if super::contains(self.hits.overlay_cancel, point) && !starting {
            // Why not close on a click outside: it would drop a typed folder.
            self.overlay = None;
        }
        true
    }
}
