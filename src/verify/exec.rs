//! Runs one check in a work tree, on this host or where its pane's shell runs,
//! and stops everything it started when it takes too long.

use std::ffi::OsString;
use std::io::Read as _;
use std::path::Path;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::CheckResult;
use crate::noninteractive_process::{spawn_streaming, RunError, StreamingChild};
use crate::offhost::exec::{classify_failure, command_argv, Programs};
use crate::offhost::PaneEnvironment;

/// Bytes kept from the end of a check's output, where a failure is told.
pub(crate) const OUTPUT_KEPT: usize = 64 * 1024;
/// How often a running check looks whether it was cancelled.
const STOP_POLL: Duration = Duration::from_millis(200);
/// Time the script has to stop the command and answer. Why longer than the
/// second it waits between its two signals: the answer can cross a slow link.
const STOP_GRACE: Duration = Duration::from_secs(5);
/// What the script answers when it cannot enter the directory.
const NO_DIRECTORY: i32 = 125;
/// What the script answers when it could not stop what a check starts.
const NO_GROUP: i32 = 124;
const EXIT_GRACE: Duration = Duration::from_secs(2);

/// `$1` directory, `$2` the command after a line that prints the start mark,
/// `$3` end mark, `$4` shell (empty: the user's own).
///
/// Why the end of stdin stops the command: a killed `docker exec` or ssh
/// leaves the far side running, but closes its stdin.
/// Why an interactive login shell: the panes run one, and a plain `sh` finds
/// other tools on its PATH, so the result would differ from the user's.
/// Why `setsid` first: `dash` and BusyBox refuse `set -m` without a terminal,
/// and with one, a group behind it stops as soon as it reads. macOS has no
/// `setsid` but has perl.
/// Why a subshell in the shells that have one: an interactive bash tells of
/// each background job and of its own end, and the one of macOS puts those
/// jobs in groups of their own, which the signals below do not reach. The
/// functions and aliases of the start files stay.
/// Why the shell is killed first: an interactive one ignores TERM and would go
/// on with the next line of the command.
const SCRIPT: &str = r#"
finish() { printf '\n%s %s\n' "$end" "$1"; exit 0; }
end=$3
cd -- "$1" 2>&1 || finish 125
shell=$4
[ -n "$shell" ] || shell=${SHELL:-}
command -v "$shell" >/dev/null 2>&1 || shell=$(command -v bash || command -v sh)
if command -v setsid >/dev/null 2>&1; then group=setsid
elif command -v perl >/dev/null 2>&1; then group='perl -MPOSIX -e setsid;exec(@ARGV) --'
else
  group=; set -m 2>/dev/null
  case $- in *m*) ;; *) finish 124 ;; esac
fi
export HERDR_CHECK_DIR="$1" HERDR_CHECK_RUN="$2"
run=$2
case ${shell##*/} in
  sh|bash|dash|ash|ksh|zsh) run='set +m 2>/dev/null
( eval "$HERDR_CHECK_RUN" )' ;;
esac
exec 3<&0
$group "$shell" -ilc "$run" </dev/null 2>&1 3<&- &
pid=$!
{ cat <&3 >/dev/null; kill -KILL "$pid"; kill -TERM -"$pid"; sleep 1; kill -KILL -"$pid"; } >/dev/null 2>&1 &
watch=$!
exec 3<&-
wait "$pid"
code=$?
kill "$watch" 2>/dev/null
# What the command left behind would outlive the run, and may ignore TERM.
if kill -TERM -"$pid" 2>/dev/null; then sleep 1; kill -KILL -"$pid" 2>/dev/null; fi
finish "$code"
"#;

/// Where and with which shell checks run.
pub(crate) struct Site<'a> {
    pub(crate) environment: Option<&'a PaneEnvironment>,
    pub(crate) dir: &'a str,
    /// Empty: the user's login shell there.
    pub(crate) shell: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Ended(CheckResult),
    /// `stop` was set.
    Cancelled,
}

/// The output between the marks. Lines before the start mark come from the
/// shell's own start files.
struct Capture {
    start: Vec<u8>,
    end: Vec<u8>,
    bytes: Vec<u8>,
    started: bool,
    truncated: bool,
}

impl Capture {
    fn new(mark: &str) -> Self {
        Self {
            start: format!("{mark}-start\n").into_bytes(),
            end: format!("\n{mark}-end ").into_bytes(),
            bytes: Vec::new(),
            started: false,
            truncated: false,
        }
    }

    /// Takes more output. The exit code once the end mark is whole.
    fn push(&mut self, chunk: &[u8]) -> Option<i32> {
        let searched = self
            .bytes
            .len()
            .saturating_sub(self.start.len().max(self.end.len()) + 16);
        self.bytes.extend_from_slice(chunk);
        let mut from = searched;
        if !self.started {
            if let Some(at) = find(&self.bytes[searched..], &self.start) {
                self.bytes.drain(..searched + at + self.start.len());
                self.started = true;
                self.truncated = false;
                from = 0;
            }
        }
        if let Some(at) = find(&self.bytes[from..], &self.end) {
            let code = &self.bytes[from + at + self.end.len()..];
            if let Some(line) = code.iter().position(|byte| *byte == b'\n') {
                let code = std::str::from_utf8(&code[..line]).ok()?.parse().ok()?;
                self.bytes.truncate(from + at);
                return Some(code);
            }
        }
        // Why twice the size: dropping the front on every chunk copies it all.
        if self.bytes.len() > 2 * OUTPUT_KEPT {
            self.keep_end();
        }
        None
    }

    fn keep_end(&mut self) {
        if self.bytes.len() > OUTPUT_KEPT {
            self.bytes.drain(..self.bytes.len() - OUTPUT_KEPT);
            self.truncated = true;
        }
    }

    fn into_result(mut self, exit_code: Option<i32>, timed_out: bool) -> CheckResult {
        self.keep_end();
        CheckResult {
            exit_code,
            timed_out,
            output: String::from_utf8_lossy(&self.bytes).into(),
            truncated: self.truncated,
        }
    }
}

fn find(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes
        .windows(wanted.len())
        .position(|window| window == wanted)
}

/// Runs `command` until it ends, `timeout` passes or `stop` is set. The error
/// tells why its result is unknown.
pub(crate) fn run_check(
    programs: &Programs<'_>,
    site: &Site<'_>,
    command: &str,
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<Outcome, String> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Cancelled);
    }
    let mark = format!("herdr-{}", crate::tasks::unguessable_name());
    // Why `echo` and a new line: every shell has both, also fish.
    // Why `cd` again: a start file can leave the shell elsewhere.
    let command =
        format!("cd \"$HERDR_CHECK_DIR\" || exit {NO_DIRECTORY}\necho {mark}-start\n{command}");
    let end = format!("{mark}-end");
    let args = [site.dir, &command, &end, site.shell];
    let deadline = Instant::now() + timeout;
    let child = start(programs, site.environment, &args)?;
    let StreamingChild {
        mut child,
        stdin,
        mut stdout,
        stderr,
    } = child;
    let mut stdin = Some(stdin);
    // Why bounded: a check that writes faster than this reads must wait.
    let (output_tx, output) = sync_channel::<Vec<u8>>(16);
    let reader = crate::thread_spawn::spawn_named("herdr-verify-output", move || {
        let mut buffer = vec![0u8; 16 * 1024];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if output_tx.send(buffer[..read].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    if let Err(error) = reader {
        drop(stdin.take());
        end_child(&mut child);
        return Err(format!("could not read the output: {error}"));
    }

    let mut capture = Capture::new(&mark);
    let ended = follow(&output, &mut capture, deadline, stop);
    // Stops the command when it still runs.
    drop(stdin.take());
    let outcome = match ended {
        // Why refused: a start file that ends or replaces the shell exits with
        // 0 without running the command.
        Ended::Code(code) if !capture.started && code != NO_DIRECTORY => {
            end_child(&mut child);
            return Err(if code == NO_GROUP {
                "checks need setsid or perl there, so that herdr can stop them".into()
            } else {
                "the shell's start files ended it before the check ran".into()
            });
        }
        Ended::Code(code) => Ok(Outcome::Ended(capture.into_result(Some(code), false))),
        Ended::Late => {
            follow(
                &output,
                &mut capture,
                Instant::now() + STOP_GRACE,
                &AtomicBool::new(false),
            );
            Ok(Outcome::Ended(capture.into_result(None, true)))
        }
        Ended::Cancelled => {
            follow(
                &output,
                &mut capture,
                Instant::now() + STOP_GRACE,
                &AtomicBool::new(false),
            );
            Ok(Outcome::Cancelled)
        }
        Ended::CutOff => Err(String::new()),
    };
    let status = end_child(&mut child);
    outcome.map_err(|_| {
        let message = stderr.recv_timeout(EXIT_GRACE).unwrap_or_default();
        let message = String::from_utf8_lossy(&message);
        match site.environment {
            Some(environment) => {
                let over_ssh = !matches!(
                    environment,
                    PaneEnvironment::Container(launch) if launch.ssh.is_none()
                );
                classify_failure(environment, status, &message, over_ssh)
                    .failure()
                    .1
            }
            None => "the check ended without a result".into(),
        }
    })
}

enum Ended {
    Code(i32),
    Late,
    Cancelled,
    /// The output ended without the end mark.
    CutOff,
}

fn follow(
    output: &Receiver<Vec<u8>>,
    capture: &mut Capture,
    deadline: Instant,
    stop: &AtomicBool,
) -> Ended {
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ended::Cancelled;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ended::Late;
        }
        match output.recv_timeout(left.min(STOP_POLL)) {
            Ok(chunk) => {
                if let Some(code) = capture.push(&chunk) {
                    return Ended::Code(code);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ended::CutOff,
        }
    }
}

/// Why killed after a moment: what a check left in the background can hold
/// the connection open.
fn end_child(child: &mut Child) -> Option<i32> {
    let deadline = Instant::now() + EXIT_GRACE;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    child.wait().ok().and_then(|status| status.code())
}

fn start(
    programs: &Programs<'_>,
    environment: Option<&PaneEnvironment>,
    args: &[&str],
) -> Result<StreamingChild, String> {
    let (program, argv): (&Path, Vec<OsString>) = match environment {
        None => (
            Path::new("sh"),
            ["-c", SCRIPT, "sh"]
                .iter()
                .chain(args)
                .map(OsString::from)
                .collect(),
        ),
        Some(environment) => {
            let (program, argv) = command_argv(&environment.prepared_for_spawn(), SCRIPT, args)
                .map_err(|error| error.failure().1)?;
            (
                if program == "ssh" {
                    programs.ssh
                } else {
                    programs.docker
                },
                argv,
            )
        }
    };
    spawn_streaming(program, &argv).map_err(|error| match error {
        RunError::NotFound => format!("{} is not installed", program.display()),
        RunError::Timeout => "the check did not start in time".into(),
        RunError::Failed { detail, .. } => detail,
    })
}
