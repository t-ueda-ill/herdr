//! Pane recording: `herdr --log <dir>` writes what each pane's process prints,
//! and with `--log-input` what herdr sends it, to gzip-compressed files under
//! `<dir>/<session>/` as asciicast v2, with the local date and time as a
//! marker each minute. `[log]` in config.toml names the files and spells the
//! times; `herdr log show` prints a file with a date and time on every event,
//! and `herdr log report` lists the commands run in it.
//!
//! Not to be confused with `herdr.log` / `herdr-server.log`, the diagnostic
//! log in [`crate::logging`].

mod cast;
mod clock;
pub(crate) mod launch;
mod naming;
mod report;
mod show;
mod sink;
mod writer;

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub(crate) use clock::DEFAULT_TIME_FORMAT;
pub(crate) use naming::{SpaceSource, WorkspaceLabel, DEFAULT_FILE_NAME};
#[cfg(all(test, unix))]
pub(crate) use report::commands_in_output;
pub(crate) use report::{report_files, ReportFormat};
pub(crate) use show::show_file;
pub(crate) use writer::PaneRecorder;
pub(crate) use writer::Recorder;
use writer::{PaneTarget, RecorderConfig};

/// Bytes waiting for the disk across all panes before new bytes are dropped.
const QUEUE_LIMIT_BYTES: usize = 32 * 1024 * 1024;
/// The part of that one pane may hold, so 16 flooding panes still leave room.
const PANE_QUEUE_LIMIT_BYTES: usize = 2 * 1024 * 1024;

/// A session's recording choice, as the server remembers it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RecordingSettings {
    /// The folder `--log` named; each session records into a folder below it.
    pub dir: PathBuf,
    /// Whether bytes herdr sends to panes are recorded too.
    pub input: bool,
}

/// One pane's recording as the server sees it now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PaneRecordingStatus {
    /// The file being written; `None` until it is created or when it could not be.
    pub path: Option<PathBuf>,
    pub input: bool,
    /// Bytes left out because the disk could not keep up.
    pub dropped_bytes: u64,
    /// Why recording stopped or never started for this pane.
    pub error: Option<String>,
}

/// How recording files are named and timed, from `[log]` in config.toml.
#[derive(Debug, Clone, Default)]
pub(crate) struct RecordingFormat {
    file_name: naming::FileNameTemplate,
    time_format: clock::TimeFormat,
}

impl RecordingFormat {
    /// Reads `[log]`. A value that does not parse falls back to its default:
    /// a typo in config.toml must never stop an audit recording.
    pub(crate) fn from_config(config: &crate::config::LogConfig) -> Self {
        let file_name = naming::FileNameTemplate::parse(&config.file_name).unwrap_or_else(|err| {
            tracing::warn!(%err, "using the default pane recording file name");
            naming::FileNameTemplate::default()
        });
        let time_format = clock::TimeFormat::parse(&config.time_format).unwrap_or_else(|err| {
            tracing::warn!(%err, "using the default pane recording time format");
            clock::TimeFormat::default()
        });
        Self {
            file_name,
            time_format,
        }
    }

    /// Why `[log]` values are wrong, for config diagnostics.
    pub(crate) fn problems(config: &crate::config::LogConfig) -> Vec<String> {
        let file_name = naming::FileNameTemplate::parse(&config.file_name).err();
        let time_format = clock::TimeFormat::parse(&config.time_format).err();
        [file_name, time_format]
            .into_iter()
            .flatten()
            .map(|err| format!("[log] {err}; using the default"))
            .collect()
    }
}

/// How the writer is set up, fixed when the server starts.
static CONFIG: OnceLock<RecorderConfig> = OnceLock::new();
/// The writer thread. Started with the server under `--log`, otherwise when
/// the first pane starts recording. Why not always at start: a session that
/// never records must not keep a thread that wakes every second.
static RECORDER: OnceLock<Recorder> = OnceLock::new();
static RECORDER_START: Mutex<()> = Mutex::new(());

/// Settles the session's choice at server start and starts recording when it
/// is on. Call once, before the first pane opens.
pub(crate) fn start_server(
    request: Option<launch::RecordingRequest>,
    format: RecordingFormat,
) -> std::io::Result<()> {
    // Why fail the start instead of recording anyway: the remembered choice is
    // what later launches compare against and what a restart resumes, so a
    // server that cannot save it would record differently from what it reports.
    let settings = launch::establish(request, &crate::session::data_dir()).map_err(|err| {
        tracing::error!(%err, "could not remember the session's pane recording choice");
        std::io::Error::new(
            err.kind(),
            format!("cannot remember the session's pane recording choice: {err}"),
        )
    })?;
    let session = session_folder_name();
    let config = RecorderConfig {
        session_target: settings.as_ref().map(|settings| PaneTarget {
            dir: settings.dir.join(&session),
            input: settings.input,
        }),
        session,
        file_name: format.file_name,
        time_format: format.time_format,
        part_limit_bytes: sink::DEFAULT_PART_LIMIT_BYTES,
        queue_limit_bytes: QUEUE_LIMIT_BYTES,
        pane_queue_limit_bytes: PANE_QUEUE_LIMIT_BYTES,
    };
    let _ = CONFIG.set(config);
    let Some(settings) = settings else {
        return Ok(());
    };
    writer_thread().map_err(|err| {
        tracing::error!(%err, "could not start pane recording");
        std::io::Error::new(err.kind(), format!("cannot start pane recording: {err}"))
    })?;
    tracing::info!(dir = %settings.dir.display(), input = settings.input, "recording panes");
    Ok(())
}

fn writer_thread() -> std::io::Result<&'static Recorder> {
    if let Some(recorder) = RECORDER.get() {
        return Ok(recorder);
    }
    let _start = RECORDER_START.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(recorder) = RECORDER.get() {
        return Ok(recorder);
    }
    let config = CONFIG
        .get()
        .cloned()
        .ok_or_else(|| std::io::Error::other("pane recording is not set up yet"))?;
    let _ = RECORDER.set(Recorder::spawn(config)?);
    RECORDER
        .get()
        .ok_or_else(|| std::io::Error::other("pane recording did not start"))
}

/// The `--log` choice the session records every pane under, if any.
pub(crate) fn session_recording() -> Option<RecordingSettings> {
    let target = CONFIG.get()?.session_target.as_ref()?;
    Some(RecordingSettings {
        dir: target.dir.parent()?.to_path_buf(),
        input: target.input,
    })
}

/// Makes sure a pane can start recording into `settings` now: the folder
/// exists and takes a file. Why before attaching: the writer reports a bad
/// folder only on the pane, after the user moved on.
pub(crate) fn prepare(settings: &RecordingSettings) -> Result<(), String> {
    launch::check_writable(&settings.dir.join(session_folder_name()))
}

/// The folder below `--log` this session records into.
pub(crate) fn session_folder_name() -> String {
    crate::session::active_name().unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned())
}

/// A recorder for a pane, or `None` when neither the session (`--log`) nor
/// `own` asks for one. `own` is the pane's live choice from
/// `recording.start`; under `--log` every pane follows the session instead.
/// `space` is the name the file is filed under; see [`SpaceSource`].
pub(crate) fn open_pane(
    pane_id: u32,
    space: &str,
    cols: u16,
    rows: u16,
    own: Option<&RecordingSettings>,
    on_failure: impl Fn() + Send + Sync + 'static,
) -> Option<PaneRecorder> {
    let config = CONFIG.get()?;
    let target = match (&config.session_target, own) {
        (Some(session), _) => session.clone(),
        (None, Some(own)) => PaneTarget {
            dir: own.dir.join(&config.session),
            input: own.input,
        },
        (None, None) => return None,
    };
    let recorder = match writer_thread() {
        Ok(recorder) => recorder,
        Err(err) => {
            tracing::warn!(%err, pane = pane_id, "could not start pane recording");
            return None;
        }
    };
    Some(recorder.open_pane(
        &target,
        pane_id,
        space,
        cols,
        rows,
        Some(Box::new(on_failure)),
    ))
}

/// A pane's place for its recorder, shared with the PTY reader so a
/// recording can start or stop while the pane runs.
///
/// Why a lock and not a fixed handle: the reader would otherwise keep the
/// recorder the pane opened with. The lock is uncontended except while a
/// recording starts or stops.
#[derive(Clone, Default)]
pub(crate) struct RecorderSlot(std::sync::Arc<Mutex<Option<PaneRecorder>>>);

impl RecorderSlot {
    pub(crate) fn new(recorder: Option<PaneRecorder>) -> Self {
        Self(std::sync::Arc::new(Mutex::new(recorder)))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<PaneRecorder>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    #[cfg(test)]
    pub(crate) fn current(&self) -> Option<PaneRecorder> {
        self.lock().clone()
    }

    pub(crate) fn is_some(&self) -> bool {
        self.lock().is_some()
    }

    /// Puts `recorder` in place and returns the one it replaces. Dropping the
    /// returned handle finishes that file once the reader lets go of it too.
    pub(crate) fn replace(&self, recorder: Option<PaneRecorder>) -> Option<PaneRecorder> {
        std::mem::replace(&mut *self.lock(), recorder)
    }

    pub(crate) fn output(&self, bytes: &[u8]) {
        if let Some(recorder) = self.lock().as_ref() {
            recorder.output(bytes);
        }
    }

    pub(crate) fn input(&self, bytes: &bytes::Bytes) {
        if let Some(recorder) = self.lock().as_ref() {
            recorder.input(bytes);
        }
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        if let Some(recorder) = self.lock().as_ref() {
            recorder.resize(cols, rows);
        }
    }

    pub(crate) fn failed(&self) -> Option<bool> {
        self.lock().as_ref().map(PaneRecorder::failed)
    }

    pub(crate) fn status(&self) -> Option<PaneRecordingStatus> {
        self.lock().as_ref().map(PaneRecorder::status)
    }
}

#[cfg(test)]
pub(crate) fn test_recorder(session_dir: PathBuf, input: bool) -> Recorder {
    Recorder::spawn(RecorderConfig {
        session_target: Some(PaneTarget {
            dir: session_dir,
            input,
        }),
        session: "test".into(),
        file_name: naming::FileNameTemplate::default(),
        time_format: clock::TimeFormat::default(),
        part_limit_bytes: sink::DEFAULT_PART_LIMIT_BYTES,
        queue_limit_bytes: QUEUE_LIMIT_BYTES,
        pane_queue_limit_bytes: PANE_QUEUE_LIMIT_BYTES,
    })
    .expect("recording thread starts")
}

/// Finishes every open recording file. Call when the server stops.
pub(crate) fn shutdown() {
    if let Some(recorder) = RECORDER.get() {
        recorder.shutdown();
    }
}
