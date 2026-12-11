//! The thread that owns every recording file, and the handle each pane uses
//! to hand it bytes without waiting for the disk.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bytes::Bytes;

use super::cast::EventCode;
use super::clock::{file_stamp, LocalClock, Stamp, TimeFormat};
use super::naming::{FileNameTemplate, FileNameVars};
use super::sink::{CastFile, CastIdentity};
use super::PaneRecordingStatus;

/// How stale a file read with `zless` during recording may be.
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);
/// How long a server shutdown waits for the trailers to reach the disk.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// Where one pane's recording goes and what it keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PaneTarget {
    /// The session's folder under the folder the user chose.
    pub dir: PathBuf,
    /// Whether bytes herdr sends to the pane are recorded too.
    pub input: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct RecorderConfig {
    /// Where every pane goes while the session records under `--log`.
    pub session_target: Option<PaneTarget>,
    pub session: String,
    /// `[log] file_name`, read once when the server starts.
    pub file_name: FileNameTemplate,
    /// `[log] time_format`, read once when the server starts.
    pub time_format: TimeFormat,
    pub part_limit_bytes: u64,
    /// Bytes waiting for the writer across all panes before new bytes are
    /// dropped. Why drop instead of wait: a PTY reader that waits on a slow
    /// or full disk would freeze the pane.
    pub queue_limit_bytes: usize,
    /// The share of that one pane may hold. Why: without it a pane printing
    /// a flood fills the queue, and a quiet pane next to it, often the one
    /// worth auditing, loses its bytes too.
    pub pane_queue_limit_bytes: usize,
}

enum Command {
    Open {
        id: u64,
        pane: u32,
        space: String,
        target: PaneTarget,
        at: Stamp,
        cols: u16,
        rows: u16,
        shared: Arc<PaneShared>,
    },
    Data {
        id: u64,
        at: Stamp,
        code: EventCode,
        bytes: Bytes,
        /// Bytes dropped since the pane's previous accepted event; the
        /// marker goes right before this one so the gap sits where it was.
        dropped_before: u64,
    },
    Resize {
        id: u64,
        at: Stamp,
        cols: u16,
        rows: u16,
    },
    Marker {
        id: u64,
        at: Stamp,
        label: String,
    },
    Close {
        id: u64,
        at: Stamp,
        dropped_before: u64,
    },
    Shutdown {
        reply: mpsc::Sender<()>,
    },
}

#[derive(Default)]
struct PaneShared {
    status: Mutex<PaneRecordingStatus>,
    /// Every byte dropped so far, for the status.
    dropped_total: AtomicU64,
    /// Bytes dropped since the last event the producer queued.
    dropped_pending: AtomicU64,
    queued_bytes: AtomicUsize,
    /// Mirrors `status.error.is_some()` for readers that must not lock.
    failed: AtomicBool,
    /// Runs once when recording fails, so clients redraw the sidebar mark.
    on_failure: Option<FailureNotice>,
}

/// Called from the writer thread; must only flag work for other threads.
pub(crate) type FailureNotice = Box<dyn Fn() + Send + Sync>;

impl PaneShared {
    fn status(&self) -> PaneRecordingStatus {
        let mut status = self
            .status
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        status.dropped_bytes = self.dropped_total.load(Ordering::Relaxed);
        status
    }

    fn update(&self, change: impl FnOnce(&mut PaneRecordingStatus)) {
        change(&mut self.status.lock().unwrap_or_else(|p| p.into_inner()));
    }

    fn fail(&self, err: &std::io::Error) {
        self.update(|status| status.error = Some(err.to_string()));
        if !self.failed.swap(true, Ordering::AcqRel) {
            if let Some(notice) = &self.on_failure {
                notice();
            }
        }
    }
}

pub(crate) struct Recorder {
    tx: mpsc::Sender<Command>,
    queued_bytes: Arc<AtomicUsize>,
    next_id: AtomicU64,
    config: RecorderConfig,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Recorder {
    pub(crate) fn spawn(config: RecorderConfig) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let mut writer = Writer {
            config: config.clone(),
            queued_bytes: queued_bytes.clone(),
            panes: HashMap::new(),
            clock: LocalClock::default(),
        };
        let thread = std::thread::Builder::new()
            .name("herdr-recording".into())
            .spawn(move || writer.run(rx))?;
        Ok(Self {
            tx,
            queued_bytes,
            next_id: AtomicU64::new(1),
            config,
            thread: Mutex::new(Some(thread)),
        })
    }

    #[cfg(test)]
    pub(crate) fn pane(&self, pane: u32, cols: u16, rows: u16) -> PaneRecorder {
        let target = self
            .session_target()
            .expect("test recorder records the session")
            .clone();
        self.open_pane(&target, pane, "space", cols, rows, None)
    }

    /// Where panes go while the session records under `--log`.
    #[cfg(test)]
    pub(crate) fn session_target(&self) -> Option<&PaneTarget> {
        self.config.session_target.as_ref()
    }

    pub(crate) fn open_pane(
        &self,
        target: &PaneTarget,
        pane: u32,
        space: &str,
        cols: u16,
        rows: u16,
        on_failure: Option<FailureNotice>,
    ) -> PaneRecorder {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let shared = Arc::new(PaneShared {
            on_failure,
            ..PaneShared::default()
        });
        shared.update(|status| status.input = target.input);
        let _ = self.tx.send(Command::Open {
            id,
            pane,
            space: space.to_owned(),
            target: target.clone(),
            at: Stamp::now(),
            cols,
            rows,
            shared: shared.clone(),
        });
        PaneRecorder {
            inner: Arc::new(PaneRecorderInner {
                id,
                input: target.input,
                queue_limit_bytes: self.config.queue_limit_bytes,
                pane_queue_limit_bytes: self.config.pane_queue_limit_bytes,
                tx: self.tx.clone(),
                queued_bytes: self.queued_bytes.clone(),
                shared,
            }),
        }
    }

    /// Finishes every open file so each ends with a valid gzip trailer.
    pub(crate) fn shutdown(&self) {
        let (reply, done) = mpsc::channel();
        if self.tx.send(Command::Shutdown { reply }).is_ok()
            && done.recv_timeout(SHUTDOWN_GRACE).is_err()
        {
            tracing::warn!("pane recordings were not finished before shutdown");
            return;
        }
        let thread = self.thread.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// A pane's way into the recorder. Cloned into the PTY reader; the file is
/// finished when the last clone is gone.
#[derive(Clone)]
pub(crate) struct PaneRecorder {
    inner: Arc<PaneRecorderInner>,
}

struct PaneRecorderInner {
    id: u64,
    input: bool,
    queue_limit_bytes: usize,
    pane_queue_limit_bytes: usize,
    tx: mpsc::Sender<Command>,
    queued_bytes: Arc<AtomicUsize>,
    shared: Arc<PaneShared>,
}

impl Drop for PaneRecorderInner {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Close {
            id: self.id,
            at: Stamp::now(),
            dropped_before: self.shared.dropped_pending.swap(0, Ordering::AcqRel),
        });
    }
}

impl PaneRecorder {
    /// Bytes the pane's process wrote to the terminal.
    pub(crate) fn output(&self, bytes: &[u8]) {
        if self.reserve(bytes.len()) {
            self.send_reserved(EventCode::Output, Bytes::copy_from_slice(bytes));
        }
    }

    /// Bytes herdr wrote to the pane's process; kept only with `--log-input`.
    pub(crate) fn input(&self, bytes: &Bytes) {
        if self.inner.input && self.reserve(bytes.len()) {
            self.send_reserved(EventCode::Input, bytes.clone());
        }
    }

    /// Starts a recording that begins after the pane opened: a marker, then
    /// the screen as it stands, so a player shows what the pane held.
    ///
    /// Why clear and home first: the copy has no cursor moves of its own,
    /// and a player starts from an empty screen with the cursor anywhere.
    pub(crate) fn seed(&self, screen: &str) {
        let _ = self.inner.tx.send(Command::Marker {
            id: self.inner.id,
            at: Stamp::now(),
            label: "herdr: recording started".to_owned(),
        });
        self.output(format!("\x1b[H\x1b[2J{screen}").as_bytes());
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) {
        let _ = self.inner.tx.send(Command::Resize {
            id: self.inner.id,
            at: Stamp::now(),
            cols,
            rows,
        });
    }

    /// Whether recording stopped or never started; cheap enough for every
    /// snapshot, unlike [`Self::status`].
    pub(crate) fn failed(&self) -> bool {
        self.inner.shared.failed.load(Ordering::Acquire)
    }

    pub(crate) fn status(&self) -> PaneRecordingStatus {
        self.inner.shared.status()
    }

    fn reserve(&self, len: usize) -> bool {
        if len == 0 {
            return false;
        }
        let inner = &self.inner;
        let pane = inner.shared.queued_bytes.fetch_add(len, Ordering::AcqRel);
        if pane.saturating_add(len) > inner.pane_queue_limit_bytes {
            inner.shared.queued_bytes.fetch_sub(len, Ordering::AcqRel);
            self.count_dropped(len);
            return false;
        }
        let all = inner.queued_bytes.fetch_add(len, Ordering::AcqRel);
        if all.saturating_add(len) > inner.queue_limit_bytes {
            inner.queued_bytes.fetch_sub(len, Ordering::AcqRel);
            inner.shared.queued_bytes.fetch_sub(len, Ordering::AcqRel);
            self.count_dropped(len);
            return false;
        }
        true
    }

    fn count_dropped(&self, len: usize) {
        let shared = &self.inner.shared;
        shared
            .dropped_total
            .fetch_add(len as u64, Ordering::Relaxed);
        shared
            .dropped_pending
            .fetch_add(len as u64, Ordering::AcqRel);
    }

    fn send_reserved(&self, code: EventCode, bytes: Bytes) {
        let len = bytes.len();
        let sent = self.inner.tx.send(Command::Data {
            id: self.inner.id,
            at: Stamp::now(),
            code,
            bytes,
            dropped_before: self.inner.shared.dropped_pending.swap(0, Ordering::AcqRel),
        });
        if sent.is_err() {
            self.inner.queued_bytes.fetch_sub(len, Ordering::AcqRel);
            self.inner
                .shared
                .queued_bytes
                .fetch_sub(len, Ordering::AcqRel);
        }
    }
}

struct Writer {
    config: RecorderConfig,
    queued_bytes: Arc<AtomicUsize>,
    panes: HashMap<u64, PaneEntry>,
    /// Local time for `{start}` in file names.
    clock: LocalClock,
}

struct PaneEntry {
    /// `None` after a write failed; later bytes for the pane are discarded.
    file: Option<CastFile>,
    shared: Arc<PaneShared>,
}

impl Writer {
    fn run(&mut self, rx: mpsc::Receiver<Command>) {
        let mut last_flush = Instant::now();
        loop {
            match rx.recv_timeout(FLUSH_INTERVAL) {
                Ok(Command::Shutdown { reply }) => {
                    self.finish_all();
                    let _ = reply.send(());
                    return;
                }
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.finish_all();
                    return;
                }
            }
            if last_flush.elapsed() >= FLUSH_INTERVAL {
                self.flush_all();
                last_flush = Instant::now();
            }
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Open {
                id,
                pane,
                space,
                target,
                at,
                cols,
                rows,
                shared,
            } => self.open(id, pane, &space, target.dir, at, cols, rows, shared),
            Command::Data {
                id,
                at,
                code,
                bytes,
                dropped_before,
            } => {
                self.queued_bytes.fetch_sub(bytes.len(), Ordering::AcqRel);
                if let Some(entry) = self.panes.get(&id) {
                    entry
                        .shared
                        .queued_bytes
                        .fetch_sub(bytes.len(), Ordering::AcqRel);
                }
                self.write(id, |file| {
                    write_drop_marker(file, at, dropped_before)?;
                    file.write_bytes(at, code, &bytes)
                });
            }
            Command::Resize { id, at, cols, rows } => {
                self.write(id, |file| file.resize(at, cols, rows));
            }
            Command::Marker { id, at, label } => {
                self.write(id, |file| file.write_marker(at, &label));
            }
            Command::Close {
                id,
                at,
                dropped_before,
            } => {
                if let Some(entry) = self.panes.remove(&id) {
                    finish(entry, at, dropped_before);
                }
            }
            Command::Shutdown { .. } => unreachable!("handled by run"),
        }
    }

    // Why not a struct: the arguments are the fields of `Command::Open`.
    #[allow(clippy::too_many_arguments)]
    fn open(
        &mut self,
        id: u64,
        pane: u32,
        space: &str,
        dir: PathBuf,
        at: Stamp,
        cols: u16,
        rows: u16,
        shared: Arc<PaneShared>,
    ) {
        let start = file_stamp(self.clock.local(at));
        let identity = CastIdentity {
            dir: dir.clone(),
            stem: self.config.file_name.render(&FileNameVars {
                space,
                pane,
                session: &self.config.session,
                start: &start,
            }),
            title: format!("herdr {} {space} pane {pane}", self.config.session),
            time_format: self.config.time_format.clone(),
        };
        let file = match CastFile::create(identity, self.config.part_limit_bytes, cols, rows, at) {
            Ok(file) => {
                let path = file.path().to_path_buf();
                tracing::info!(pane, path = %path.display(), "recording pane");
                shared.update(|status| status.path = Some(path));
                Some(file)
            }
            Err(err) => {
                tracing::warn!(pane, %err, dir = %dir.display(), "could not start pane recording");
                shared.fail(&err);
                None
            }
        };
        self.panes.insert(id, PaneEntry { file, shared });
    }

    fn write(&mut self, id: u64, op: impl FnOnce(&mut CastFile) -> std::io::Result<()>) {
        let Some(entry) = self.panes.get_mut(&id) else {
            return;
        };
        let Some(file) = entry.file.as_mut() else {
            return;
        };
        match op(file) {
            Ok(()) => {
                if entry
                    .shared
                    .status
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .path
                    .as_deref()
                    != Some(file.path())
                {
                    let path = file.path().to_path_buf();
                    entry.shared.update(|status| status.path = Some(path));
                }
            }
            Err(err) => {
                let path = file.path().display().to_string();
                tracing::warn!(%err, %path, "pane recording stopped after a write failed");
                entry.shared.fail(&err);
                entry.file = None;
            }
        }
    }

    fn flush_all(&mut self) {
        for entry in self.panes.values_mut() {
            let Some(file) = entry.file.as_mut() else {
                continue;
            };
            if let Err(err) = file.flush() {
                tracing::warn!(%err, path = %file.path().display(), "pane recording stopped after a flush failed");
                entry.shared.fail(&err);
                entry.file = None;
            }
        }
    }

    fn finish_all(&mut self) {
        let at = Stamp::now();
        for (_, entry) in self.panes.drain() {
            finish(entry, at, 0);
        }
    }
}

fn finish(entry: PaneEntry, at: Stamp, dropped_before: u64) {
    let Some(mut file) = entry.file else {
        return;
    };
    let path = file.path().display().to_string();
    // Why also the pending count: at shutdown no close carries the dropped
    // tail of a pane that is still open.
    let dropped = dropped_before + entry.shared.dropped_pending.swap(0, Ordering::AcqRel);
    let marked = write_drop_marker(&mut file, at, dropped);
    if let Err(err) = marked.and_then(|()| file.finish(at).map(|_| ())) {
        tracing::warn!(%err, %path, "could not finish pane recording");
        entry.shared.fail(&err);
    }
}

fn write_drop_marker(file: &mut CastFile, at: Stamp, dropped: u64) -> std::io::Result<()> {
    if dropped == 0 {
        return Ok(());
    }
    file.write_gap(at, &format!("herdr: {dropped} bytes not recorded"))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::path::Path;

    use super::*;

    fn config(name: &str, input: bool) -> RecorderConfig {
        let dir = std::env::temp_dir().join(format!(
            "herdr-recording-writer-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        RecorderConfig {
            session_target: Some(PaneTarget {
                dir: dir.join("default"),
                input,
            }),
            session: "default".into(),
            file_name: FileNameTemplate::default(),
            time_format: TimeFormat::default(),
            part_limit_bytes: u64::MAX,
            queue_limit_bytes: 1024 * 1024,
            pane_queue_limit_bytes: 1024 * 1024,
        }
    }

    /// Events after the header, leaving out the per-minute time markers.
    fn events(path: &Path) -> Vec<serde_json::Value> {
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        text.lines()
            .skip(1)
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|event| !(event[1] == "m" && event[2].as_str().unwrap().starts_with('[')))
            .collect()
    }

    /// Drops the last handle so the writer gets `Command::Close`, and keeps
    /// what is needed to read the status afterwards.
    fn close(pane: PaneRecorder) -> Arc<PaneShared> {
        let shared = pane.inner.shared.clone();
        drop(pane);
        shared
    }

    fn codes_and_data(path: &Path) -> Vec<(String, String)> {
        events(path)
            .into_iter()
            .map(|event| {
                (
                    event[1].as_str().unwrap().to_owned(),
                    event[2].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn a_closed_pane_leaves_a_finished_file_named_after_the_pane() {
        let config = config("closed", false);
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(7, 80, 24);
        pane.output(b"hello");
        pane.resize(100, 30);
        let shared = close(pane);
        recorder.shutdown();

        let path = shared.status().path.unwrap();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(name.ends_with("-pane-7.cast.gz"), "{name}");
        assert_eq!(
            codes_and_data(&path),
            vec![
                ("o".to_owned(), "hello".to_owned()),
                ("r".to_owned(), "100x30".to_owned())
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn input_is_left_out_unless_input_recording_was_asked_for() {
        for input in [false, true] {
            let config = config(&format!("input-{input}"), input);
            let root = config
                .session_target
                .as_ref()
                .unwrap()
                .dir
                .parent()
                .unwrap()
                .to_path_buf();
            let recorder = Recorder::spawn(config).unwrap();
            let pane = recorder.pane(1, 80, 24);
            pane.input(&Bytes::from_static(b"secret\r"));
            pane.output(b"$ ");
            recorder.shutdown();

            let status = pane.status();
            let codes: Vec<String> = codes_and_data(status.path.as_ref().unwrap())
                .into_iter()
                .map(|(code, _)| code)
                .collect();
            assert_eq!(status.input, input);
            if input {
                assert_eq!(codes, ["i", "o"]);
            } else {
                assert_eq!(codes, ["o"]);
            }
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn bytes_over_the_queue_limit_are_counted_and_marked_instead_of_waiting() {
        let mut config = config("dropped", false);
        config.queue_limit_bytes = 4;
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(1, 80, 24);
        // Larger than the whole queue, so it is dropped however fast the
        // writer runs.
        pane.output(b"too long");
        assert_eq!(pane.status().dropped_bytes, 8);
        pane.output(b"ok");
        recorder.shutdown();

        let status = pane.status();
        assert_eq!(status.dropped_bytes, 8);
        assert_eq!(
            codes_and_data(status.path.as_ref().unwrap()),
            vec![
                ("m".to_owned(), "herdr: 8 bytes not recorded".to_owned()),
                ("o".to_owned(), "ok".to_owned())
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_marker_for_dropped_bytes_sits_between_the_events_around_the_gap() {
        let mut config = config("marker-order", false);
        config.pane_queue_limit_bytes = 4;
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(1, 80, 24);
        pane.output(b"a");
        pane.output(b"b");
        // Over the pane's whole share, so it is dropped however fast the
        // writer drains `a` and `b`.
        pane.output(b"too long");
        pane.output(b"d");
        recorder.shutdown();

        assert_eq!(
            codes_and_data(pane.status().path.as_ref().unwrap()),
            vec![
                ("o".to_owned(), "a".to_owned()),
                ("o".to_owned(), "b".to_owned()),
                ("m".to_owned(), "herdr: 8 bytes not recorded".to_owned()),
                ("o".to_owned(), "d".to_owned())
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    fn record_around_a_gap(
        name: &str,
        before: &'static [u8],
        after: Option<&'static [u8]>,
    ) -> Vec<(String, String)> {
        let mut config = config(name, false);
        config.queue_limit_bytes = 8;
        config.pane_queue_limit_bytes = 8;
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(1, 80, 24);
        pane.output(before);
        // Over the whole queue, so it is dropped however fast the writer runs.
        pane.output(b"too long!");
        if let Some(after) = after {
            pane.output(after);
        }
        let shared = close(pane);
        recorder.shutdown();
        let recorded = codes_and_data(shared.status().path.as_ref().unwrap());
        std::fs::remove_dir_all(root).unwrap();
        recorded
    }

    #[test]
    fn a_character_cut_by_dropped_bytes_is_not_joined_with_bytes_after_the_gap() {
        assert_eq!(
            record_around_a_gap("gap-joined", b"\xe3", Some(b"\x81\x82b")),
            vec![
                ("o".to_owned(), "\u{fffd}".to_owned()),
                ("m".to_owned(), "herdr: 9 bytes not recorded".to_owned()),
                ("o".to_owned(), "b".to_owned())
            ]
        );
    }

    #[test]
    fn the_tail_of_a_dropped_character_after_the_gap_is_not_recorded() {
        assert_eq!(
            record_around_a_gap("gap-tail", b"a", Some(b"\x81\x82b")),
            vec![
                ("o".to_owned(), "a".to_owned()),
                ("m".to_owned(), "herdr: 9 bytes not recorded".to_owned()),
                ("o".to_owned(), "b".to_owned())
            ]
        );
    }

    #[test]
    fn a_character_cut_by_bytes_dropped_before_close_is_released_before_the_marker() {
        assert_eq!(
            record_around_a_gap("gap-close", b"\xe3", None),
            vec![
                ("o".to_owned(), "\u{fffd}".to_owned()),
                ("m".to_owned(), "herdr: 9 bytes not recorded".to_owned())
            ]
        );
    }

    #[test]
    fn a_partial_input_character_is_cut_even_when_only_output_was_dropped() {
        let mut config = config("gap-input", true);
        config.queue_limit_bytes = 8;
        config.pane_queue_limit_bytes = 8;
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(1, 80, 24);
        pane.input(&Bytes::from_static(b"\xe3"));
        // Over the whole queue, so it is dropped however fast the writer runs.
        pane.output(b"too long!");
        pane.input(&Bytes::from_static(b"\x81\x82b"));
        recorder.shutdown();

        assert_eq!(
            codes_and_data(pane.status().path.as_ref().unwrap()),
            vec![
                ("i".to_owned(), "\u{fffd}".to_owned()),
                ("m".to_owned(), "herdr: 9 bytes not recorded".to_owned()),
                ("i".to_owned(), "b".to_owned())
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_flooding_pane_cannot_take_the_queue_share_of_a_quiet_one() {
        let mut config = config("fair", false);
        config.queue_limit_bytes = 10;
        config.pane_queue_limit_bytes = 6;
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let noisy = recorder.pane(1, 80, 24);
        let quiet = recorder.pane(2, 80, 24);
        // Over its own share, so it is dropped however fast the writer runs.
        noisy.output(b"1234567");
        quiet.output(b"ok");
        recorder.shutdown();

        assert_eq!(noisy.status().dropped_bytes, 7);
        let quiet_status = quiet.status();
        assert_eq!(quiet_status.dropped_bytes, 0);
        assert_eq!(
            codes_and_data(quiet_status.path.as_ref().unwrap()),
            vec![("o".to_owned(), "ok".to_owned())]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bytes_dropped_right_before_the_pane_closes_still_leave_a_marker() {
        let mut config = config("dropped-tail", false);
        config.queue_limit_bytes = 4;
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(1, 80, 24);
        pane.output(b"too long");
        let shared = close(pane);
        recorder.shutdown();

        let status = shared.status();
        assert_eq!(status.dropped_bytes, 8);
        assert_eq!(
            codes_and_data(status.path.as_ref().unwrap()),
            vec![("m".to_owned(), "herdr: 8 bytes not recorded".to_owned())]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failing_pane_notifies_once_so_clients_can_redraw() {
        let mut config = config("notice", false);
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        std::fs::create_dir_all(&root).unwrap();
        let blocker = root.join("not-a-folder");
        std::fs::write(&blocker, b"").unwrap();
        config.session_target.as_mut().unwrap().dir = blocker.join("default");
        let notices = Arc::new(AtomicUsize::new(0));
        let counter = notices.clone();
        let recorder = Recorder::spawn(config).unwrap();
        let target = recorder.session_target().unwrap().clone();
        let pane = recorder.open_pane(
            &target,
            1,
            "space",
            80,
            24,
            Some(Box::new(move || {
                counter.fetch_add(1, Ordering::Relaxed);
            })),
        );
        pane.output(b"lost");
        recorder.shutdown();

        assert!(pane.failed());
        assert_eq!(notices.load(Ordering::Relaxed), 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_that_cannot_be_created_is_reported_on_the_pane_without_panicking() {
        let mut config = config("blocked", false);
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        std::fs::create_dir_all(&root).unwrap();
        let blocker = root.join("not-a-folder");
        std::fs::write(&blocker, b"").unwrap();
        config.session_target.as_mut().unwrap().dir = blocker.join("default");
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(1, 80, 24);
        pane.output(b"lost");
        recorder.shutdown();

        let status = pane.status();
        assert_eq!(status.path, None);
        assert!(status.error.is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn two_runtimes_of_the_same_pane_record_to_separate_files() {
        let config = config("reconnect", false);
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let first = recorder.pane(4, 80, 24);
        let second = recorder.pane(4, 80, 24);
        first.output(b"before");
        drop(first.clone());
        second.output(b"after");
        recorder.shutdown();

        let first_path = first.status().path.unwrap();
        let second_path = second.status().path.unwrap();
        assert_ne!(first_path, second_path);
        assert_eq!(codes_and_data(&first_path)[0].1, "before");
        assert_eq!(codes_and_data(&second_path)[0].1, "after");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_file_is_named_by_the_template_with_the_space_and_pane() {
        let config = RecorderConfig {
            file_name: FileNameTemplate::parse("{space}-pane-{pane}").unwrap(),
            ..config("template", false)
        };
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let target = recorder.session_target().unwrap().clone();
        let pane = recorder.open_pane(&target, 7, "shop/web", 80, 24, None);
        pane.output(b"hello");
        recorder.shutdown();

        let path = pane.status().path.unwrap();
        assert_eq!(path.file_name().unwrap(), "shop_web-pane-7.cast.gz");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn panes_started_with_their_own_folder_write_there_with_their_own_input_choice() {
        let config = config("own-folder", false);
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let target = PaneTarget {
            dir: root.join("live").join("default"),
            input: true,
        };
        let pane = recorder.open_pane(&target, 3, "dev_host", 80, 24, None);
        pane.input(&Bytes::from_static(b"ls\r"));
        recorder.shutdown();

        let status = pane.status();
        let path = status.path.unwrap();
        assert!(
            path.starts_with(root.join("live").join("default")),
            "{}",
            path.display()
        );
        assert!(status.input);
        assert_eq!(
            codes_and_data(&path),
            vec![("i".to_owned(), "ls\r".to_owned())]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_pane_started_mid_session_begins_with_a_start_marker_and_its_screen() {
        let config = config("seed", false);
        let root = config
            .session_target
            .as_ref()
            .unwrap()
            .dir
            .parent()
            .unwrap()
            .to_path_buf();
        let recorder = Recorder::spawn(config).unwrap();
        let pane = recorder.pane(1, 80, 24);
        pane.seed("$ make test\r\nok");
        pane.output(b"\r\n$ ");
        recorder.shutdown();

        assert_eq!(
            codes_and_data(&pane.status().path.unwrap()),
            vec![
                ("m".to_owned(), "herdr: recording started".to_owned()),
                (
                    "o".to_owned(),
                    "\u{1b}[H\u{1b}[2J$ make test\r\nok".to_owned()
                ),
                ("o".to_owned(), "\r\n$ ".to_owned()),
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
