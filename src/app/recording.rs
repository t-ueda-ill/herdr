//! Recording started while the server runs (`recording.start`): which panes
//! should record, kept as data on workspaces and terminals so it survives a
//! restart, and applied to the pane runtimes.
//!
//! Why apart from `--log`: that choice records every pane for the whole
//! session and lives in `pane-log.json`; this one is per space or pane.

use std::collections::HashSet;

use crate::recording::RecordingSettings;
use crate::terminal::TerminalId;

use super::state::AppState;
use super::App;

/// What a pane needs to open its recording file.
pub(crate) struct RecordingOpen<'a> {
    pub pane: u32,
    pub space: String,
    pub cols: u16,
    pub rows: u16,
    pub settings: &'a RecordingSettings,
}

impl App {
    /// Makes each pane runtime record exactly when its terminal asks for it.
    /// Cheap when nothing records: it walks the panes only.
    pub(crate) fn sync_pane_recordings(&mut self) {
        let render_dirty = self.render_dirty.clone();
        let render_notify = self.render_notify.clone();
        self.sync_pane_recordings_with(|open| {
            let render_dirty = render_dirty.clone();
            let render_notify = render_notify.clone();
            crate::recording::open_pane(
                open.pane,
                &open.space,
                open.cols,
                open.rows,
                Some(open.settings),
                move || {
                    render_dirty.request_generic();
                    render_notify.notify_one();
                },
            )
        });
    }

    /// Whether a pane may record differently from what its terminal asks:
    /// the session changed, or a runtime was added or replaced since the last
    /// sync. Why the runtime count: restored off-host panes, respawned shells
    /// and resumed agents get a new runtime without changing the session.
    pub(crate) fn recording_sync_due(&self) -> bool {
        self.state.session_dirty
            || self.terminal_runtimes.generation() != self.recording_runtime_generation
    }

    /// Marks every restored terminal as decided, so a pane the user stopped
    /// inside a recording space is not taken for a new pane and started again.
    ///
    /// Under `--log` (`session_log`) the saved space and pane choices are
    /// dropped: every pane records into the session folder already, and
    /// `recording.stop` refuses there, so nothing could clear them later.
    pub(crate) fn remember_restored_recordings(&mut self, session_log: bool) {
        if session_log {
            for ws in &mut self.state.workspaces {
                ws.recording = None;
            }
            for terminal in self.state.terminals.values_mut() {
                terminal.recording = None;
            }
        }
        self.recording_known = self.state.terminals.keys().cloned().collect();
    }

    pub(crate) fn sync_pane_recordings_with(
        &mut self,
        open: impl Fn(RecordingOpen<'_>) -> Option<crate::recording::PaneRecorder>,
    ) {
        self.recording_runtime_generation = self.terminal_runtimes.generation();
        // Why skip under --log: every pane already records into the session
        // folder, and its recorder must not be swapped out.
        if crate::recording::session_recording().is_some() {
            return;
        }
        self.state.adopt_space_recordings(&mut self.recording_known);
        for ws in &self.state.workspaces {
            let label = ws.recording_label();
            for tab in &ws.tabs {
                for (pane_id, pane) in &tab.panes {
                    let id = &pane.attached_terminal_id;
                    let (Some(terminal), Some(runtime)) =
                        (self.state.terminals.get(id), self.terminal_runtimes.get(id))
                    else {
                        continue;
                    };
                    match (&terminal.recording, runtime.is_recording()) {
                        (Some(settings), false) => {
                            let space = crate::recording::SpaceSource {
                                container: terminal
                                    .container
                                    .as_ref()
                                    .map(|c| c.canonical.as_str()),
                                ssh: terminal.ssh.as_ref().map(|s| s.canonical.as_str()),
                                label: Some(&label),
                            }
                            .name(&terminal.cwd);
                            runtime.start_recording(|cols, rows| {
                                open(RecordingOpen {
                                    pane: pane_id.raw(),
                                    space,
                                    cols,
                                    rows,
                                    settings,
                                })
                            });
                        }
                        (None, true) => {
                            runtime.stop_recording();
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

impl AppState {
    /// Terminals shown in workspace `ws_idx`, over all its tabs.
    fn workspace_terminal_ids(&self, ws_idx: usize) -> Vec<TerminalId> {
        self.workspaces
            .get(ws_idx)
            .map(|ws| {
                ws.tabs
                    .iter()
                    .flat_map(|tab| {
                        tab.panes
                            .values()
                            .map(|pane| pane.attached_terminal_id.clone())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Records the space and every pane in it now and later.
    pub(crate) fn start_space_recording(&mut self, ws_idx: usize, settings: RecordingSettings) {
        let Some(ws) = self.workspaces.get_mut(ws_idx) else {
            return;
        };
        ws.recording = Some(settings.clone());
        // Why keep a pane that already records: its file goes on with its
        // own folder and input choice, and the saved choice must match it.
        for id in self.workspace_terminal_ids(ws_idx) {
            if let Some(terminal) = self.terminals.get_mut(&id) {
                terminal.recording.get_or_insert_with(|| settings.clone());
            }
        }
        self.mark_session_dirty();
    }

    /// Stops the space and every pane in it, including panes started alone.
    pub(crate) fn stop_space_recording(&mut self, ws_idx: usize) {
        let Some(ws) = self.workspaces.get_mut(ws_idx) else {
            return;
        };
        ws.recording = None;
        for id in self.workspace_terminal_ids(ws_idx) {
            if let Some(terminal) = self.terminals.get_mut(&id) {
                terminal.recording = None;
            }
        }
        self.mark_session_dirty();
    }

    /// Starts one pane; a pane that already records keeps its choice, as in
    /// [`Self::start_space_recording`].
    pub(crate) fn start_terminal_recording(
        &mut self,
        terminal_id: &TerminalId,
        settings: RecordingSettings,
    ) {
        if let Some(terminal) = self.terminals.get_mut(terminal_id) {
            if terminal.recording.is_none() {
                terminal.recording = Some(settings);
                self.mark_session_dirty();
            }
        }
    }

    /// Starts or stops one pane. The space keeps its own choice, so a stopped
    /// pane in a recording space stays stopped while new panes still record.
    pub(crate) fn set_terminal_recording(
        &mut self,
        terminal_id: &TerminalId,
        settings: Option<RecordingSettings>,
    ) {
        if let Some(terminal) = self.terminals.get_mut(terminal_id) {
            terminal.recording = settings;
            self.mark_session_dirty();
        }
    }

    /// Gives panes that appeared since the last call the choice of the space
    /// they are in. `known` holds the terminals already decided.
    ///
    /// Why only new terminals: a pane the user stopped inside a recording
    /// space must not start again on the next pass.
    pub(crate) fn adopt_space_recordings(&mut self, known: &mut HashSet<TerminalId>) {
        for ws_idx in 0..self.workspaces.len() {
            let space = self.workspaces[ws_idx].recording.clone();
            for id in self.workspace_terminal_ids(ws_idx) {
                if !known.insert(id.clone()) {
                    continue;
                }
                if let (Some(space), Some(terminal)) = (&space, self.terminals.get_mut(&id)) {
                    if terminal.recording.is_none() {
                        terminal.recording = Some(space.clone());
                    }
                }
            }
        }
        known.retain(|id| self.terminals.contains_key(id));
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::workspace::Workspace;
    use ratatui::layout::Direction;

    fn settings(dir: &str) -> RecordingSettings {
        RecordingSettings {
            dir: PathBuf::from(dir),
            input: false,
        }
    }

    fn state_with(names: &[&str]) -> AppState {
        let mut state = AppState::test_new();
        for name in names {
            state.workspaces.push(Workspace::test_new(name));
        }
        state.ensure_test_terminals();
        state
    }

    fn recording_of(state: &AppState, ws_idx: usize) -> Vec<Option<RecordingSettings>> {
        state
            .workspace_terminal_ids(ws_idx)
            .iter()
            .map(|id| state.terminals[id].recording.clone())
            .collect()
    }

    #[test]
    fn starting_a_space_records_its_panes_and_not_other_spaces() {
        let mut state = state_with(&["a", "b"]);

        state.start_space_recording(0, settings("/logs"));

        assert_eq!(recording_of(&state, 0), vec![Some(settings("/logs"))]);
        assert_eq!(recording_of(&state, 1), vec![None]);
        assert!(state.session_dirty);
    }

    #[test]
    fn a_pane_opened_later_in_a_recording_space_records_with_the_space_folder() {
        let mut state = state_with(&["a"]);
        let mut known = HashSet::new();
        state.adopt_space_recordings(&mut known);
        state.start_space_recording(0, settings("/logs"));

        state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        state.adopt_space_recordings(&mut known);

        assert_eq!(
            recording_of(&state, 0),
            vec![Some(settings("/logs")), Some(settings("/logs"))]
        );
    }

    #[test]
    fn a_pane_stopped_inside_a_recording_space_stays_stopped() {
        let mut state = state_with(&["a"]);
        let mut known = HashSet::new();
        state.start_space_recording(0, settings("/logs"));
        state.adopt_space_recordings(&mut known);
        let id = state.workspace_terminal_ids(0)[0].clone();

        state.set_terminal_recording(&id, None);
        state.adopt_space_recordings(&mut known);

        assert_eq!(recording_of(&state, 0), vec![None]);
        assert!(state.workspaces[0].recording.is_some());
    }

    #[test]
    fn stopping_a_space_stops_panes_started_alone_in_it_too() {
        let mut state = state_with(&["a"]);
        state.workspaces[0].test_split(Direction::Horizontal);
        state.ensure_test_terminals();
        let ids = state.workspace_terminal_ids(0);
        state.set_terminal_recording(&ids[0], Some(settings("/one")));
        state.start_space_recording(0, settings("/logs"));

        state.stop_space_recording(0);

        assert_eq!(recording_of(&state, 0), vec![None, None]);
        assert!(state.workspaces[0].recording.is_none());
    }

    #[test]
    fn a_pane_in_a_space_without_recording_is_left_alone() {
        let mut state = state_with(&["a"]);
        let mut known = HashSet::new();

        state.adopt_space_recordings(&mut known);

        assert_eq!(recording_of(&state, 0), vec![None]);
    }

    #[test]
    fn the_session_file_keeps_the_space_and_pane_choice() {
        let mut state = state_with(&["a"]);
        state.start_space_recording(0, settings("/logs"));

        let snapshot = crate::persist::capture(
            &state.workspaces,
            &state.terminals,
            &crate::terminal::TerminalRuntimeRegistry::new(),
            None,
            0,
        );

        let expected = Some(crate::persist::RecordingSnapshot {
            dir: PathBuf::from("/logs"),
            input: false,
        });
        assert_eq!(snapshot.workspaces[0].recording, expected);
        let pane = snapshot.workspaces[0].tabs[0]
            .panes
            .values()
            .next()
            .unwrap();
        assert_eq!(pane.recording, expected);
    }

    fn test_app_with_runtime() -> (App, TerminalId) {
        let (_, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state = state_with(&["a"]);
        let id = app.state.workspace_terminal_ids(0)[0].clone();
        app.terminal_runtimes.insert(
            id.clone(),
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 3, b"$ "),
        );
        (app, id)
    }

    #[tokio::test]
    async fn a_pane_asked_to_record_starts_and_stops_with_its_terminal_choice() {
        let dir = std::env::temp_dir().join(format!("herdr-app-recording-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let recorder = crate::recording::test_recorder(dir.clone(), false);
        let (mut app, id) = test_app_with_runtime();
        let opened = std::cell::RefCell::new(Vec::new());
        let open = |open: RecordingOpen<'_>| {
            opened
                .borrow_mut()
                .push((open.space.clone(), open.settings.dir.clone()));
            Some(recorder.pane(open.pane, open.cols, open.rows))
        };

        app.state.start_space_recording(0, settings("/logs"));
        app.sync_pane_recordings_with(open);
        let started = app.terminal_runtimes.get(&id).unwrap().is_recording();
        app.state.stop_space_recording(0);
        app.sync_pane_recordings_with(|_| panic!("a stopped pane must not open a file"));
        let stopped = !app.terminal_runtimes.get(&id).unwrap().is_recording();
        recorder.shutdown();

        assert!(started);
        assert!(stopped);
        assert_eq!(
            opened.into_inner(),
            vec![("a".to_owned(), PathBuf::from("/logs"))]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_pane_stopped_inside_a_recording_space_stays_stopped_after_a_restore() {
        let (mut app, id) = test_app_with_runtime();
        app.state.workspaces[0].recording = Some(settings("/logs"));
        app.state.terminals.get_mut(&id).unwrap().recording = None;

        app.remember_restored_recordings(false);
        app.state.adopt_space_recordings(&mut app.recording_known);

        assert!(app.state.terminals[&id].recording.is_none());
    }

    #[tokio::test]
    async fn a_runtime_that_arrives_later_asks_for_a_recording_sync() {
        let (mut app, id) = test_app_with_runtime();
        app.sync_pane_recordings_with(|_| None);
        app.state.session_dirty = false;
        let settled = app.recording_sync_due();

        let replaced = app.terminal_runtimes.insert(
            id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 3, b"$ "),
        );

        assert!(!settled);
        assert!(app.recording_sync_due());
        drop(replaced);
    }

    #[test]
    fn starting_a_space_keeps_the_choice_of_a_pane_already_recording() {
        let mut state = state_with(&["a"]);
        let id = state.workspace_terminal_ids(0)[0].clone();
        state.set_terminal_recording(&id, Some(settings("/one")));

        state.start_space_recording(0, settings("/two"));

        assert_eq!(state.terminals[&id].recording, Some(settings("/one")));
        assert_eq!(state.workspaces[0].recording, Some(settings("/two")));
    }

    #[test]
    fn starting_a_pane_already_recording_keeps_its_choice() {
        let mut state = state_with(&["a"]);
        let id = state.workspace_terminal_ids(0)[0].clone();
        state.start_terminal_recording(&id, settings("/one"));

        state.start_terminal_recording(&id, settings("/two"));

        assert_eq!(state.terminals[&id].recording, Some(settings("/one")));
    }

    #[tokio::test]
    async fn a_session_restored_under_log_drops_the_saved_space_and_pane_choices() {
        let (mut app, id) = test_app_with_runtime();
        app.state.workspaces[0].recording = Some(settings("/logs"));
        app.state.terminals.get_mut(&id).unwrap().recording = Some(settings("/logs"));

        app.remember_restored_recordings(true);

        assert!(app.state.workspaces[0].recording.is_none());
        assert!(app.state.terminals[&id].recording.is_none());
    }
}
