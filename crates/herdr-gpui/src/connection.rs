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
use herdr::protocol::{
    read_message, write_message, ClientMessage, ClientShellSnapshot, ClientSurfaceSize,
    PaneSurfaceFrame, ServerMessage, MAX_FRAME_SIZE,
};

/// Where the server runs.
#[derive(Clone, Debug, PartialEq, Eq)]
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

    /// The command whose stdio is the bridge to `session`.
    pub fn bridge_command(&self, session: &str) -> Command {
        let bridge = format!(
            "herdr --session {} remote-client-bridge",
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
                command.arg("-T").arg(destination).arg(bridge);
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

/// Quotes `value` for a POSIX shell command line.
fn shell_word(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
    {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

/// The hello this client sends. Why no surface reuse, delta or scroll: the
/// window repaints whole frames, so it asks only for whole frames.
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
        surface_reuse: false,
        surface_delta: false,
        surface_scroll: false,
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

/// Checks the server's answer to the hello; returns the advertised methods.
pub fn accept_welcome(message: ServerMessage) -> Result<Vec<String>, String> {
    let ServerMessage::EndpointControl { kind, data } = message else {
        return Err("the server does not speak the stable endpoint protocol".into());
    };
    if kind != ENDPOINT_WELCOME_KIND {
        return Err(format!("expected the endpoint welcome, got `{kind}`"));
    }
    let welcome: EndpointServerWelcome = serde_json::from_str(&data)
        .map_err(|error| format!("invalid endpoint welcome: {error}"))?;
    if let Some(error) = welcome.error {
        return Err(error.message);
    }
    if welcome.generation != ENDPOINT_PROTOCOL_GENERATION
        || welcome.snapshot_codec != SNAPSHOT_CODEC_V1
        || welcome.surface_codec != SURFACE_CODEC_V1
        || welcome.input_codec != INPUT_CODEC_V1
        || welcome.blob_codec != BLOB_CODEC_V1
    {
        return Err("the server has no compatible endpoint core; update it".into());
    }
    Ok(welcome.methods)
}

/// What the reader thread passes to the window.
#[derive(Debug)]
pub enum Event {
    Connected {
        methods: Vec<String>,
    },
    Snapshot(Box<ClientShellSnapshot>),
    Surface(Box<PaneSurfaceFrame>),
    Response {
        request_id: String,
        result: Box<Result<ResponseResult, String>>,
    },
    Notice(String),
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
        ServerMessage::Notify { message, body, .. } => Some(Event::Notice(match body {
            Some(body) => format!("{message}: {body}"),
            None => message,
        })),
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
        let mut child = target
            .bridge_command(session)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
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
        let welcome =
            read_message::<_, ServerMessage>(&mut reader, MAX_FRAME_SIZE).map_err(framing)?;
        let methods = accept_welcome(welcome).map_err(io::Error::other)?;
        log::info!("endpoint welcome accepted with {} methods", methods.len());
        emit(Event::Connected { methods });
        thread::Builder::new()
            .name("herdr-gpui-reader".into())
            .spawn(move || {
                let mut partial = Vec::new();
                loop {
                    match read_message::<_, ServerMessage>(&mut reader, MAX_FRAME_SIZE) {
                        Ok(message) => {
                            log::debug!("server message {}", message_name(&message));
                            if let Some(event) = classify(message, &mut partial) {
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
                "herdr --session work remote-client-bridge"
            ]
        );
    }

    #[test]
    fn session_names_are_quoted_for_the_remote_shell() {
        let command = Target::Ssh {
            destination: "devbox".into(),
        }
        .bridge_command("a b");
        assert_eq!(
            args(&command)[2],
            "herdr --session 'a b' remote-client-bridge"
        );
    }

    #[test]
    fn the_hello_asks_for_whole_frames_with_the_stable_codecs() {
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
        assert!(!hello.surface_reuse && !hello.surface_delta && !hello.surface_scroll);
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
        assert_eq!(
            accept_welcome(welcome(EndpointServerWelcome::compatible(vec![
                "file.read".into()
            ]))),
            Ok(vec!["file.read".into()])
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
