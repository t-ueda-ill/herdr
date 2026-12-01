//! The link to one herdr server: a `herdr remote-client-bridge` child
//! process whose stdio carries the stable client endpoint protocol, run
//! directly, through `wsl.exe`, or through ssh.

use std::io::{self, BufReader, BufWriter, Write as _};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread;

use herdr::api::schema::{ErrorResponse, Method, Request, ResponseResult, SuccessResponse};
use herdr::protocol::endpoint::{
    EndpointClientHello, EndpointServerWelcome, BLOB_CODEC_V1, ENDPOINT_HELLO_KIND,
    ENDPOINT_PROTOCOL_GENERATION, ENDPOINT_WELCOME_KIND, INPUT_CODEC_V1, SNAPSHOT_CODEC_V1,
    SURFACE_CODEC_V1,
};
use herdr::protocol::surface_stream::{SurfaceEvent, SurfaceStream};
use herdr::protocol::{
    read_message, write_message, ClientMessage, ClientShellSnapshot, ClientSurfaceSize,
    PaneSurfaceFrame, ServerMessage, MAX_FRAME_SIZE,
};

/// Where the server runs.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// This machine, through the `herdr` program at `program`.
    Local { program: String },
    /// A WSL distribution, `None` for the default one.
    Wsl { distribution: Option<String> },
    /// An ssh destination.
    Ssh { destination: String },
}

impl Target {
    /// Reads a target the way `herdr --remote` writes it: `wsl:<name>`,
    /// an ssh destination, or `local` for this machine.
    pub fn parse(value: &str, local_program: &str) -> Result<Self, String> {
        if value.is_empty() || value == "local" {
            return Ok(Self::Local {
                program: local_program.to_owned(),
            });
        }
        if let Some(rest) = value.strip_prefix("wsl:") {
            if rest.starts_with('-') || rest.chars().any(|c| c.is_whitespace() || c == ';') {
                return Err(format!("invalid WSL distribution name `{rest}`"));
            }
            return Ok(Self::Wsl {
                distribution: (!rest.is_empty()).then(|| rest.to_owned()),
            });
        }
        if value.starts_with('-') {
            return Err("the target must not start with '-'".into());
        }
        Ok(Self::Ssh {
            destination: value.to_owned(),
        })
    }

    /// Whether the bridge runs behind a login shell, whose profile may print
    /// before the protocol starts.
    pub fn needs_ready_marker(&self) -> bool {
        !matches!(self, Self::Local { .. })
    }

    /// The command that runs `herdr update --handoff` where the server runs.
    /// Why `--handoff`: without a terminal, an update that must stop the
    /// server ends in an error, while a handoff keeps the panes running.
    pub fn update_command(&self) -> Command {
        self.herdr_command(&["update", "--handoff"], false)
    }

    /// The command that prints the status of `session`'s server as JSON.
    /// Why not a connection: the bridge starts a server when none listens,
    /// and an attached client takes part in the session.
    pub fn status_command(&self, session: &str) -> Command {
        self.herdr_command(
            &["--session", session, "status", "server", "--json"],
            self.needs_ready_marker(),
        )
    }

    /// `herdr` with `args`, run where the server runs, without a terminal.
    /// With `marked`, the ready marker comes first; why: a login shell's
    /// banner would otherwise sit in front of output that is parsed.
    fn herdr_command(&self, args: &[&str], marked: bool) -> Command {
        let line = || {
            let words: Vec<String> = args.iter().map(|arg| shell_word(arg)).collect();
            let marker = if marked {
                format!(r"printf '\n%s\n' '{READY_MARKER}'; ")
            } else {
                String::new()
            };
            format!("{marker}exec herdr {}", words.join(" "))
        };
        let mut command = match self {
            Self::Local { program } => {
                let mut command = Command::new(program);
                command.args(args);
                command
                    .env_remove("HERDR_SOCKET_PATH")
                    .env_remove("HERDR_CLIENT_SOCKET_PATH")
                    .env_remove("HERDR_ENV");
                command
            }
            Self::Wsl { distribution } => {
                let mut command = Command::new("wsl.exe");
                if let Some(distribution) = distribution {
                    command.arg("--distribution").arg(distribution);
                }
                command.arg("--exec").arg("sh").arg("-lc").arg(line());
                command
            }
            Self::Ssh { destination } => {
                let mut command = Command::new("ssh");
                command
                    .arg("-T")
                    .arg("-o")
                    .arg("BatchMode=yes")
                    .arg("-o")
                    .arg("ConnectTimeout=10")
                    .arg(destination)
                    .arg(line());
                command
            }
        };
        hide_console(&mut command);
        command
    }

    /// The command whose stdio is the bridge to `session`.
    pub fn bridge_command(&self, session: &str) -> Command {
        // Why the marker first: a login shell's profile may print a banner,
        // which would otherwise be read as the first protocol frame.
        let bridge = format!(
            r"printf '\n%s\n' '{READY_MARKER}'; exec herdr --session {} remote-client-bridge",
            shell_word(session)
        );
        match self {
            Self::Local { program } => {
                let mut command = Command::new(program);
                command
                    .arg("--session")
                    .arg(session)
                    .arg("remote-client-bridge");
                // Why cleared: run from inside a herdr pane, these would point
                // the bridge at that pane's server instead of `session`.
                command
                    .env_remove("HERDR_SOCKET_PATH")
                    .env_remove("HERDR_CLIENT_SOCKET_PATH")
                    .env_remove("HERDR_ENV");
                command
            }
            Self::Wsl { distribution } => {
                let mut command = Command::new("wsl.exe");
                if let Some(distribution) = distribution {
                    command.arg("--distribution").arg(distribution);
                }
                command.arg("--exec").arg("sh").arg("-lc").arg(bridge);
                command
            }
            Self::Ssh { destination } => {
                let mut command = Command::new("ssh");
                // Why never prompting: the window has no terminal to type a
                // password or a host key answer into, so ssh would wait for
                // ever; keys and agents still work.
                command
                    .arg("-T")
                    .arg("-o")
                    .arg("BatchMode=yes")
                    .arg("-o")
                    .arg("ConnectTimeout=10")
                    .arg(destination)
                    .arg(bridge);
                command
            }
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Local { .. } => "local".into(),
            Self::Wsl { distribution: None } => "WSL".into(),
            Self::Wsl {
                distribution: Some(name),
            } => format!("WSL: {name}"),
            Self::Ssh { destination } => destination.clone(),
        }
    }
}

/// The line the bridge command prints just before the protocol starts, the
/// same as `herdr --remote` uses.
pub const READY_MARKER: &str = "herdr-remote-output-ready:1";

/// The error to show when the bridge failed: what it last said on stderr,
/// when it said anything, since that names the cause.
pub fn explain_failure(error: io::Error, last_stderr: &str) -> io::Error {
    let last = last_stderr.trim();
    // Why matched on words: the bridge refuses a server from before the
    // stable endpoint with this sentence and no code (`src/remote/host.rs`).
    if last.contains("needs one final update") {
        return io::Error::other(INCOMPATIBLE_SERVER);
    }
    if last.is_empty() {
        error
    } else {
        io::Error::new(error.kind(), last.to_owned())
    }
}

/// Reads and drops whatever comes before the ready marker's line. Why
/// bounded: a shell that never runs the bridge must not be read forever.
pub fn skip_to_ready_marker(reader: &mut impl std::io::BufRead) -> io::Result<()> {
    let mut seen = 0usize;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the bridge ended before it started; is herdr on the target's login PATH?",
            ));
        }
        if line.trim_ascii_end() == READY_MARKER.as_bytes() {
            return Ok(());
        }
        seen += read;
        if seen > 64 * 1024 {
            return Err(io::Error::other(
                "the target printed too much before the bridge started",
            ));
        }
    }
}

/// Quotes `value` for a POSIX shell command line.
pub fn shell_word(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// The hello this client sends. It accepts the surface encodings the TUI
/// uses, which `SurfaceStream` turns back into whole frames: a server may
/// send its updates only that way.
pub fn hello(surface_size: ClientSurfaceSize, cell_px: (u32, u32)) -> ClientMessage {
    let hello = EndpointClientHello {
        generation: ENDPOINT_PROTOCOL_GENERATION,
        cell_width_px: cell_px.0,
        cell_height_px: cell_px.1,
        surface_size,
        pixel_mouse: false,
        direct_graphics: false,
        endpoint_keybindings: false,
        mouse_capture: true,
        surface_active: true,
        surface_reuse: SurfaceStream::ENCODINGS.0,
        surface_delta: SurfaceStream::ENCODINGS.1,
        surface_scroll: SurfaceStream::ENCODINGS.2,
        snapshot_codecs: vec![SNAPSHOT_CODEC_V1.into()],
        surface_codecs: vec![SURFACE_CODEC_V1.into()],
        input_codecs: vec![INPUT_CODEC_V1.into()],
        blob_codecs: vec![BLOB_CODEC_V1.into()],
    };
    ClientMessage::EndpointControl {
        kind: ENDPOINT_HELLO_KIND.into(),
        data: serde_json::to_string(&hello).unwrap_or_default(),
    }
}

/// Why the welcome was refused when the server is too old or too new for
/// this window; the window offers to update the server when it sees it.
pub const INCOMPATIBLE_SERVER: &str = "the server has no compatible endpoint core; update it";

/// What an accepted welcome tells the window about the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    pub methods: Vec<String>,
    pub server_version: String,
}

/// Checks the server's answer to the hello.
pub fn accept_welcome(message: ServerMessage) -> Result<Welcome, String> {
    let ServerMessage::EndpointControl { kind, data } = message else {
        return Err("the server does not speak the stable endpoint protocol".into());
    };
    if kind != ENDPOINT_WELCOME_KIND {
        return Err(format!("expected the endpoint welcome, got `{kind}`"));
    }
    let welcome: EndpointServerWelcome = serde_json::from_str(&data)
        .map_err(|error| format!("invalid endpoint welcome: {error}"))?;
    if let Some(error) = welcome.error {
        // The codes `src/server/client_transport.rs` uses when the versions
        // do not match; other refusals keep the server's own message.
        return Err(match error.code.as_str() {
            "unsupported_generation" | "no_common_core" => INCOMPATIBLE_SERVER.into(),
            _ => error.message,
        });
    }
    if welcome.generation != ENDPOINT_PROTOCOL_GENERATION
        || welcome.snapshot_codec != SNAPSHOT_CODEC_V1
        || welcome.surface_codec != SURFACE_CODEC_V1
        || welcome.input_codec != INPUT_CODEC_V1
        || welcome.blob_codec != BLOB_CODEC_V1
    {
        return Err(INCOMPATIBLE_SERVER.into());
    }
    Ok(Welcome {
        methods: welcome.methods,
        server_version: welcome.server_version,
    })
}

/// The running server as `herdr status server --json` describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningServer {
    pub version: String,
    /// Whether the server runs an older herdr than the one installed beside
    /// it; None when the installed herdr does not say.
    pub outdated: Option<bool>,
}

/// The running server in `herdr status server --json` output, or why there
/// is none. With `after_marker`, whatever comes before the ready marker is
/// dropped first.
pub fn running_server(output: &[u8], after_marker: bool) -> Result<RunningServer, String> {
    #[derive(serde::Deserialize)]
    struct Status {
        running: bool,
        version: Option<String>,
        restart_needed: Option<bool>,
        server_binary_stale: Option<bool>,
    }
    let mut json = output;
    if after_marker {
        skip_to_ready_marker(&mut json).map_err(|error| error.to_string())?;
    }
    let status: Status = serde_json::from_slice(json)
        .map_err(|error| format!("unreadable herdr status: {error}"))?;
    let outdated = match (status.server_binary_stale, status.restart_needed) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false)) => Some(false),
        _ => None,
    };
    match (status.running, status.version) {
        (true, Some(version)) => Ok(RunningServer { version, outdated }),
        (true, None) => Err("the server did not report its version".into()),
        (false, _) => Err("the server is not running".into()),
    }
}

/// Asks `session`'s server on `target` how it runs, starting nothing.
pub fn running_server_on(target: &Target, session: &str) -> Result<RunningServer, String> {
    let output = output_within(&mut target.status_command(session), STATUS_LIMIT)
        .map_err(|error| format!("could not run herdr status: {error}"))?;
    running_server(&output.stdout, target.needs_ready_marker())
        .map_err(|error| status_failure(error, output.status.success(), &output.stderr))
}

/// How long a status may take. Why bounded: the links of a machine wait
/// for its update to be checked, and a shell that never ends would keep
/// them waiting. Why this long: ssh alone may take ConnectTimeout's 10s.
const STATUS_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Runs `command` like `Command::output`, but stops it after `limit`.
pub fn output_within(
    command: &mut Command,
    limit: std::time::Duration,
) -> io::Result<std::process::Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Why threads: a pipe that fills up would stop the command before it ends.
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());
    let deadline = std::time::Instant::now() + limit;
    let timed_out = || {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("no answer in {}s", limit.as_secs_f32()),
        )
    };
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(timed_out());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    // Why the deadline holds here too: a process the command left behind can
    // keep the pipes open after it ends. Its reader stays until that closes.
    let collect = |reader: std::sync::mpsc::Receiver<Vec<u8>>| {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        reader.recv_timeout(left).map_err(|_| timed_out())
    };
    Ok(std::process::Output {
        status,
        stdout: collect(stdout)?,
        stderr: collect(stderr)?,
    })
}

fn read_all(
    pipe: Option<impl std::io::Read + Send + 'static>,
) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = sender.send(bytes);
    });
    receiver
}

/// Why the status could not be read. Why stderr when the command failed:
/// ssh or the shell then prints nothing on stdout, and the reading error
/// would blame the output instead of the cause.
pub fn status_failure(error: String, succeeded: bool, stderr: &[u8]) -> String {
    let said = String::from_utf8_lossy(stderr);
    match said.lines().map(str::trim).rfind(|line| !line.is_empty()) {
        Some(line) if !succeeded => format!("could not run herdr status: {line}"),
        _ => error,
    }
}

/// What the reader thread passes to the window.
#[derive(Debug)]
pub enum Event {
    Connected {
        methods: Vec<String>,
        server_version: String,
    },
    Snapshot(Box<ClientShellSnapshot>),
    Surface(Box<PaneSurfaceFrame>),
    Response {
        request_id: String,
        result: Box<Result<ResponseResult, String>>,
    },
    Notice(String),
    /// Text a pane's program copied (OSC 52), for the local clipboard.
    Clipboard(String),
    /// The window title a pane's program set; `None` restores herdr's.
    Title(Option<String>),
    /// A bell rang in a pane.
    Bell,
    /// A notification to show for a while, about a pane when it names one.
    Toast {
        title: String,
        body: Option<String>,
        pane_id: Option<String>,
    },
    /// A surface update did not fit; the window asks for a whole surface.
    Resync(String),
    Closed(String),
}

/// Decodes one server message into what the window acts on.
pub fn classify(message: ServerMessage, partial: &mut Vec<u8>) -> Option<Event> {
    match message {
        ServerMessage::EndpointControl { kind, data } if kind == SNAPSHOT_CODEC_V1 => {
            match serde_json::from_str::<ClientShellSnapshot>(&data) {
                Ok(snapshot) => Some(Event::Snapshot(Box::new(snapshot))),
                Err(error) => Some(Event::Notice(format!("invalid snapshot: {error}"))),
            }
        }
        ServerMessage::PaneSurface(surface) => Some(Event::Surface(Box::new(surface))),
        ServerMessage::ClientShellEndpointResponseChunk {
            request_id,
            final_chunk,
            data,
            ..
        } => {
            partial.extend_from_slice(&data);
            if !final_chunk {
                return None;
            }
            let body = std::mem::take(partial);
            Some(Event::Response {
                result: Box::new(parse_response(&request_id, &body)),
                request_id,
            })
        }
        ServerMessage::ClientShellError { message } => Some(Event::Notice(message)),
        // Why a sound is a bell: its message names a sound, not news, and
        // the window plays none.
        ServerMessage::Notify {
            kind: herdr::protocol::NotifyKind::Sound,
            ..
        } => Some(Event::Bell),
        ServerMessage::Notify { message, body, .. } => Some(Event::Toast {
            title: message,
            body,
            pane_id: None,
        }),
        ServerMessage::SemanticNotification(notification) => Some(Event::Toast {
            title: notification.title,
            body: notification.body,
            pane_id: notification.pane_id,
        }),
        ServerMessage::Clipboard { data } => {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()?;
            Some(Event::Clipboard(
                String::from_utf8_lossy(&bytes).into_owned(),
            ))
        }
        ServerMessage::WindowTitle { title } => Some(Event::Title(title)),
        ServerMessage::TerminalBell { .. } => Some(Event::Bell),
        ServerMessage::ServerShutdown { reason } => Some(Event::Closed(
            reason.unwrap_or_else(|| "the server shut down".into()),
        )),
        _ => None,
    }
}

/// An endpoint response body, success or error.
pub fn parse_response(request_id: &str, body: &[u8]) -> Result<ResponseResult, String> {
    if let Ok(success) = serde_json::from_slice::<SuccessResponse>(body) {
        if success.id == request_id {
            return Ok(success.result);
        }
    }
    match serde_json::from_slice::<ErrorResponse>(body) {
        Ok(error) => Err(error.error.message),
        Err(error) => Err(format!("invalid endpoint response: {error}")),
    }
}

/// The request message for `method`, against the server boot `boot_id`.
pub fn request_message(boot_id: &str, request_id: &str, method: Method) -> ClientMessage {
    let request = Request {
        id: request_id.to_owned(),
        method,
    };
    ClientMessage::ClientShellEndpointRequest {
        boot_id: boot_id.to_owned(),
        request: serde_json::to_string(&request).unwrap_or_default(),
    }
}

/// The open link: write messages here; events arrive on the receiver.
pub struct Connection {
    child: Child,
    writer: BufWriter<ChildStdin>,
}

impl Connection {
    /// Starts the bridge, sends the hello and checks the welcome. The reader
    /// thread then hands every event to `emit` until it returns false.
    pub fn open(
        target: &Target,
        session: &str,
        surface_size: ClientSurfaceSize,
        cell_px: (u32, u32),
        emit: impl Fn(Event) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let mut command = target.bridge_command(session);
        hide_console(&mut command);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        // Why kept: when the bridge never starts, ssh or the shell says why
        // on stderr, which tells more than an early end of the protocol.
        let said = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let said = said.clone();
            thread::Builder::new()
                .name("herdr-gpui-bridge-stderr".into())
                .spawn(move || {
                    use std::io::BufRead as _;
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        log::debug!("bridge: {line}");
                        if !line.trim().is_empty() {
                            if let Ok(mut last) = said.lock() {
                                *last = line;
                            }
                        }
                    }
                })?;
        }
        let explain = |error: io::Error| {
            // Why a short wait: the stderr line may arrive just after the
            // stream ends.
            thread::sleep(std::time::Duration::from_millis(100));
            let last = said.lock().map(|last| last.clone()).unwrap_or_default();
            explain_failure(error, &last)
        };
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("bridge stdin missing"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("bridge stdout missing"))?;
        let mut writer = BufWriter::new(stdin);
        write_message(&mut writer, &hello(surface_size, cell_px)).map_err(framing)?;
        writer.flush()?;
        let mut reader = BufReader::new(stdout);
        if target.needs_ready_marker() {
            skip_to_ready_marker(&mut reader).map_err(explain)?;
        }
        let welcome = read_message::<_, ServerMessage>(&mut reader, MAX_FRAME_SIZE)
            .map_err(framing)
            .map_err(explain)?;
        let Welcome {
            methods,
            server_version,
        } = accept_welcome(welcome).map_err(io::Error::other)?;
        log::info!(
            "endpoint welcome from herdr {server_version} accepted with {} methods",
            methods.len()
        );
        emit(Event::Connected {
            methods,
            server_version,
        });
        thread::Builder::new()
            .name("herdr-gpui-reader".into())
            .spawn(move || {
                let mut partial = Vec::new();
                let mut surfaces = SurfaceStream::default();
                loop {
                    match read_message::<_, ServerMessage>(&mut reader, MAX_FRAME_SIZE) {
                        Ok(message) => {
                            log::debug!("server message {}", message_name(&message));
                            let event = match surfaces.accept(message) {
                                SurfaceEvent::Surface(surface) => Some(Event::Surface(surface)),
                                SurfaceEvent::Resync(reason) => Some(Event::Resync(reason)),
                                SurfaceEvent::Message(message) => classify(*message, &mut partial),
                            };
                            if let Some(event) = event {
                                if !emit(event) {
                                    return;
                                }
                            }
                        }
                        Err(error) => {
                            emit(Event::Closed(format!("connection lost: {error}")));
                            return;
                        }
                    }
                }
            })?;
        Ok(Self { child, writer })
    }

    pub fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        write_message(&mut self.writer, message).map_err(framing)?;
        self.writer.flush()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.send(&ClientMessage::Detach);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn message_name(message: &ServerMessage) -> String {
    match message {
        ServerMessage::EndpointControl { kind, .. } => format!("control {kind}"),
        other => format!("{other:?}").chars().take(40).collect(),
    }
}

/// Keeps `wsl.exe` and ssh from opening a console window of their own when
/// the app has none.
#[cfg(windows)]
pub fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hide_console(_command: &mut Command) {}

fn framing(error: herdr::protocol::FramingError) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn targets_read_like_herdr_remote() {
        assert_eq!(
            Target::parse("wsl:Ubuntu", "herdr"),
            Ok(Target::Wsl {
                distribution: Some("Ubuntu".into())
            })
        );
        assert_eq!(
            Target::parse("wsl:", "herdr"),
            Ok(Target::Wsl { distribution: None })
        );
        assert_eq!(
            Target::parse("local", "/bin/herdr"),
            Ok(Target::Local {
                program: "/bin/herdr".into()
            })
        );
        assert!(matches!(
            Target::parse("devbox", "herdr"),
            Ok(Target::Ssh { .. })
        ));
        assert!(Target::parse("wsl:-u", "herdr").is_err());
        assert!(Target::parse("-oProxyCommand=x", "herdr").is_err());
    }

    #[test]
    fn the_server_update_runs_a_handoff_where_the_server_runs() {
        let wsl = Target::Wsl {
            distribution: Some("Ubuntu".into()),
        }
        .update_command();
        assert_eq!(wsl.get_program(), "wsl.exe");
        assert_eq!(
            args(&wsl),
            [
                "--distribution",
                "Ubuntu",
                "--exec",
                "sh",
                "-lc",
                "exec herdr update --handoff"
            ]
        );

        let ssh = Target::Ssh {
            destination: "dev".into(),
        }
        .update_command();
        assert_eq!(ssh.get_program(), "ssh");
        assert_eq!(
            args(&ssh),
            [
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "dev",
                "exec herdr update --handoff"
            ]
        );

        let local = Target::Local {
            program: "/opt/herdr".into(),
        }
        .update_command();
        assert_eq!(local.get_program(), "/opt/herdr");
        assert_eq!(args(&local), ["update", "--handoff"]);
    }

    #[test]
    fn the_server_status_is_read_without_starting_a_server() {
        let wsl = Target::Wsl { distribution: None }.status_command("a b");
        assert_eq!(
            args(&wsl),
            [
                "--exec",
                "sh",
                "-lc",
                "printf '\\n%s\\n' 'herdr-remote-output-ready:1'; exec herdr --session 'a b' status server --json"
            ]
        );
        let ssh = Target::Ssh {
            destination: "dev".into(),
        }
        .status_command("work");
        assert_eq!(
            args(&ssh).last().map(String::as_str),
            Some(
                "printf '\\n%s\\n' 'herdr-remote-output-ready:1'; exec herdr --session work status server --json"
            )
        );
        let local = Target::Local {
            program: "/opt/herdr".into(),
        }
        .status_command("work");
        assert_eq!(
            args(&local),
            ["--session", "work", "status", "server", "--json"]
        );
    }

    #[test]
    fn the_server_status_names_the_running_version_or_says_none_runs() {
        assert_eq!(
            running_server(
                br#"{"status":"running","running":true,"version":"0.9.518"}"#,
                false
            )
            .map(|server| server.version),
            Ok("0.9.518".to_owned())
        );
        let stopped = running_server(
            br#"{"status":"not_running","running":false,"version":null}"#,
            false,
        )
        .unwrap_err();
        assert!(stopped.contains("not running"), "{stopped}");
        assert!(running_server(b"herdr: unknown command", false).is_err());
    }

    #[test]
    fn the_server_status_tells_whether_the_server_is_older_than_the_installed_herdr() {
        let outdated = |json: &str| running_server(json.as_bytes(), false).map(|s| s.outdated);
        assert_eq!(
            outdated(
                r#"{"running":true,"version":"0.9.518","restart_needed":false,"server_binary_stale":false}"#
            ),
            Ok(Some(false))
        );
        assert_eq!(
            outdated(
                r#"{"running":true,"version":"0.9.517","restart_needed":false,"server_binary_stale":true}"#
            ),
            Ok(Some(true))
        );
        assert_eq!(
            outdated(
                r#"{"running":true,"version":"0.9.517","restart_needed":true,"server_binary_stale":false}"#
            ),
            Ok(Some(true)),
            "a server on another endpoint generation needs the switch too"
        );
        assert_eq!(
            outdated(r#"{"running":true,"version":"0.9.517"}"#),
            Ok(None),
            "an older herdr that does not say"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_does_not_answer_in_time_is_stopped() {
        let started = std::time::Instant::now();
        let error = output_within(
            Command::new("sh").args(["-c", "sleep 5"]),
            std::time::Duration::from_millis(200),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        let started = std::time::Instant::now();
        let error = output_within(
            Command::new("sh").args(["-c", "sleep 5 & echo out"]),
            std::time::Duration::from_millis(300),
        )
        .unwrap_err();
        assert_eq!(
            error.kind(),
            io::ErrorKind::TimedOut,
            "a process left behind keeps the output open"
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        let output = output_within(
            Command::new("sh").args(["-c", "echo out; echo err >&2"]),
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
    }

    #[test]
    fn a_status_command_that_failed_says_why_in_its_own_words() {
        assert_eq!(
            status_failure(
                "unreadable herdr status".into(),
                false,
                b"\nssh: Could not resolve hostname dev: Name or service not known\n"
            ),
            "could not run herdr status: ssh: Could not resolve hostname dev: Name or service not known"
        );
        assert_eq!(
            status_failure("the server is not running".into(), true, b"warning\n"),
            "the server is not running",
            "a status that ran reports what it read"
        );
        assert_eq!(
            status_failure("unreadable herdr status".into(), false, b""),
            "unreadable herdr status"
        );
    }

    #[test]
    fn a_login_banner_before_the_server_status_is_dropped() {
        let json = r#"{"running":true,"version":"0.9.518"}"#;
        let output = format!("Welcome to dev\n{{\n\n{READY_MARKER}\n{json}\n");
        assert_eq!(
            running_server(output.as_bytes(), true).map(|server| server.version),
            Ok("0.9.518".to_owned())
        );
        assert!(
            running_server(json.as_bytes(), true).is_err(),
            "no marker means the status command never ran"
        );
    }

    #[test]
    fn an_incompatible_server_is_told_apart_from_other_refusals() {
        let welcome = |generation: u32| ServerMessage::EndpointControl {
            kind: ENDPOINT_WELCOME_KIND.into(),
            data: serde_json::json!({
                "generation": generation,
                "server_version": "0.9.518",
                "snapshot_codec": SNAPSHOT_CODEC_V1,
                "surface_codec": SURFACE_CODEC_V1,
                "input_codec": INPUT_CODEC_V1,
                "blob_codec": BLOB_CODEC_V1,
                "methods": [],
            })
            .to_string(),
        };
        assert_eq!(
            accept_welcome(welcome(ENDPOINT_PROTOCOL_GENERATION + 1)),
            Err(INCOMPATIBLE_SERVER.to_owned())
        );

        let refusal = |code: &str| ServerMessage::EndpointControl {
            kind: ENDPOINT_WELCOME_KIND.into(),
            data: serde_json::to_string(&EndpointServerWelcome::incompatible(
                code,
                "endpoint generation 2 is unsupported",
            ))
            .unwrap(),
        };
        for code in ["unsupported_generation", "no_common_core"] {
            assert_eq!(
                accept_welcome(refusal(code)),
                Err(INCOMPATIBLE_SERVER.to_owned()),
                "a server refusing with {code} is incompatible"
            );
        }
        assert_eq!(
            accept_welcome(refusal("invalid_hello")),
            Err("endpoint generation 2 is unsupported".to_owned()),
            "other refusals keep the server's message"
        );
    }

    #[test]
    fn a_bridge_refusing_an_outdated_server_is_reported_as_incompatible() {
        let refused = explain_failure(
            io::Error::other("bridge closed"),
            "error: remote herdr server needs one final update before this bridge can attach; rerun `herdr --remote` from an interactive terminal to approve it\n",
        );
        assert_eq!(refused.to_string(), INCOMPATIBLE_SERVER);
        let other = explain_failure(io::Error::other("bridge closed"), "permission denied\n");
        assert_eq!(other.to_string(), "permission denied");
    }

    #[test]
    fn a_wsl_bridge_runs_herdr_in_the_login_shell_of_the_distribution() {
        let command = Target::Wsl {
            distribution: Some("Ubuntu".into()),
        }
        .bridge_command("work");
        assert_eq!(command.get_program(), "wsl.exe");
        assert_eq!(
            args(&command),
            [
                "--distribution",
                "Ubuntu",
                "--exec",
                "sh",
                "-lc",
                r"printf '\n%s\n' 'herdr-remote-output-ready:1'; exec herdr --session work remote-client-bridge"
            ]
        );
    }

    #[test]
    fn a_failed_bridge_is_explained_by_its_last_stderr_line() {
        let eof = io::Error::new(io::ErrorKind::UnexpectedEof, "the bridge ended");
        let explained = explain_failure(
            eof,
            "ssh: Could not resolve hostname nohost.invalid: Name or service not known\n",
        );
        assert_eq!(
            explained.to_string(),
            "ssh: Could not resolve hostname nohost.invalid: Name or service not known"
        );
        let silent = explain_failure(io::Error::other("the bridge ended"), "  ");
        assert_eq!(silent.to_string(), "the bridge ended");
    }

    #[test]
    fn session_names_are_quoted_for_the_remote_shell() {
        let command = Target::Ssh {
            destination: "devbox".into(),
        }
        .bridge_command("a b");
        let args = args(&command);
        assert!(
            args.last()
                .unwrap()
                .ends_with("exec herdr --session 'a b' remote-client-bridge"),
            "{args:?}"
        );
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-o" && pair[1] == "BatchMode=yes"),
            "an ssh that would ask for a password fails instead of waiting: {args:?}"
        );
    }

    #[test]
    fn a_login_banner_before_the_ready_marker_is_dropped() {
        let mut input = std::io::Cursor::new(
            b"Welcome to Ubuntu\nlast login: today\n\nherdr-remote-output-ready:1\nFRAME".to_vec(),
        );
        skip_to_ready_marker(&mut input).unwrap();
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut input, &mut rest).unwrap();
        assert_eq!(rest, b"FRAME");
    }

    #[test]
    fn a_bridge_that_never_starts_is_reported() {
        let mut input = std::io::Cursor::new(b"sh: herdr: not found\n".to_vec());
        let error = skip_to_ready_marker(&mut input).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn only_bridges_behind_a_login_shell_wait_for_the_marker() {
        assert!(!Target::Local {
            program: "herdr".into()
        }
        .needs_ready_marker());
        assert!(Target::Wsl { distribution: None }.needs_ready_marker());
        assert!(Target::Ssh {
            destination: "devbox".into()
        }
        .needs_ready_marker());
    }

    #[test]
    fn the_hello_accepts_the_surface_encodings_and_the_stable_codecs() {
        let ClientMessage::EndpointControl { kind, data } = hello(
            ClientSurfaceSize {
                cols: 100,
                rows: 30,
            },
            (8, 16),
        ) else {
            panic!("hello is an endpoint control message");
        };
        assert_eq!(kind, ENDPOINT_HELLO_KIND);
        let hello: EndpointClientHello = serde_json::from_str(&data).unwrap();
        assert!(hello.surface_active);
        assert!(hello.surface_reuse && hello.surface_delta && hello.surface_scroll);
        assert_eq!(
            hello.surface_size,
            ClientSurfaceSize {
                cols: 100,
                rows: 30
            }
        );
    }

    #[test]
    fn a_compatible_welcome_yields_its_methods_and_an_error_is_reported() {
        let welcome = |welcome: EndpointServerWelcome| ServerMessage::EndpointControl {
            kind: ENDPOINT_WELCOME_KIND.into(),
            data: serde_json::to_string(&welcome).unwrap(),
        };
        let compatible = EndpointServerWelcome::compatible(vec!["file.read".into()]);
        let server_version = compatible.server_version.clone();
        assert_eq!(
            accept_welcome(welcome(compatible)),
            Ok(Welcome {
                methods: vec!["file.read".into()],
                server_version,
            })
        );
        assert_eq!(
            accept_welcome(welcome(EndpointServerWelcome::incompatible(
                "denied",
                "no access"
            ))),
            Err("no access".into())
        );
    }

    #[test]
    fn pane_clipboard_title_bell_and_notifications_reach_the_window() {
        use base64::Engine as _;
        let mut partial = Vec::new();
        let data = base64::engine::general_purpose::STANDARD.encode("copied");
        assert!(matches!(
            classify(ServerMessage::Clipboard { data }, &mut partial),
            Some(Event::Clipboard(text)) if text == "copied"
        ));
        assert!(matches!(
            classify(ServerMessage::WindowTitle { title: Some("vim".into()) }, &mut partial),
            Some(Event::Title(Some(title))) if title == "vim"
        ));
        assert!(matches!(
            classify(ServerMessage::TerminalBell { count: 2 }, &mut partial),
            Some(Event::Bell)
        ));
        let semantic = herdr::protocol::SemanticNotification {
            kind: herdr::protocol::SemanticNotificationKind::NeedsAttention,
            title: "claude needs you".into(),
            body: Some("permission".into()),
            sound: None,
            agent: Some("claude".into()),
            workspace_id: Some("w1".into()),
            tab_id: None,
            pane_id: Some("w1:p1".into()),
            position: None,
        };
        assert!(matches!(
            classify(ServerMessage::SemanticNotification(semantic), &mut partial),
            Some(Event::Toast { title, pane_id: Some(pane), .. }) if title == "claude needs you" && pane == "w1:p1"
        ));
        assert!(matches!(
            classify(
                ServerMessage::Notify {
                    kind: herdr::protocol::NotifyKind::Toast,
                    message: "saved".into(),
                    body: None,
                },
                &mut partial
            ),
            Some(Event::Toast { title, pane_id: None, .. }) if title == "saved"
        ));
        assert!(matches!(
            classify(
                ServerMessage::Notify {
                    kind: herdr::protocol::NotifyKind::Sound,
                    message: "done".into(),
                    body: None,
                },
                &mut partial
            ),
            Some(Event::Bell)
        ));
    }

    #[test]
    fn chunked_responses_are_joined_before_parsing() {
        let body = serde_json::to_vec(&SuccessResponse {
            id: "r1".into(),
            result: ResponseResult::Ok {},
        })
        .unwrap();
        let (first, rest) = body.split_at(5);
        let mut partial = Vec::new();
        let chunk = |data: &[u8], final_chunk| ServerMessage::ClientShellEndpointResponseChunk {
            boot_id: "boot".into(),
            request_id: "r1".into(),
            final_chunk,
            data: data.to_vec(),
        };
        assert!(classify(chunk(first, false), &mut partial).is_none());
        let Some(Event::Response { request_id, result }) =
            classify(chunk(rest, true), &mut partial)
        else {
            panic!("the final chunk completes the response");
        };
        assert_eq!(request_id, "r1");
        assert_eq!(*result, Ok(ResponseResult::Ok {}));
    }
}
