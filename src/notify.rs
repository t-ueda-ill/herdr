//! Sends agent attention events to the `[notify]` webhook.
//!
//! The server calls [`ExternalNotifier::notify`] on every agent transition
//! that would raise a "needs attention" or "finished" notification. Whether
//! anything is sent depends on the config, on whether the user is away, and
//! on a per-pane rate limit. Sending runs `curl` on a worker thread so a slow
//! or unreachable endpoint never holds the server's event loop.
//!
//! The address can carry a secret token, so it never reaches a process
//! argument or a log line: curl reads it from its config on stdin.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::{Duration, Instant, SystemTime};

use crate::config::{NotifyConfig, NotifyFormat, NotifyStatus, NotifyWhen};

const SEND_TIMEOUT: Duration = Duration::from_secs(15);
const QUEUE_CAPACITY: usize = 16;
const NTFY_TITLE: &str = "herdr";
#[cfg(windows)]
const NULL_DEVICE: &str = "NUL";
#[cfg(not(windows))]
const NULL_DEVICE: &str = "/dev/null";

/// What the server knows about the person at the moment of the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    /// No client is attached.
    Detached,
    /// Clients are attached, but none shows this server in a focused
    /// terminal.
    Unfocused,
    /// A client shows this server and is focused, or did not report focus.
    Present,
}

/// One attached client as far as [`Presence`] cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientPresence {
    /// A shell client. `active` is false once it switched to another server;
    /// `focus` is what its terminal last reported, if it reports focus.
    Shell { active: bool, focus: Option<bool> },
    /// A terminal attach or observer, which reports no focus.
    Terminal,
}

impl Presence {
    /// Active shell clients decide, since only they report focus: present
    /// when one of them has not lost focus. Without any, a terminal attach
    /// counts as present, and shells switched to another server count as
    /// away.
    pub(crate) fn from_clients(clients: impl IntoIterator<Item = ClientPresence>) -> Self {
        let mut any_client = false;
        let mut any_active_shell = false;
        let mut any_terminal = false;
        for client in clients {
            any_client = true;
            match client {
                ClientPresence::Shell {
                    active: true,
                    focus,
                } => {
                    if focus != Some(false) {
                        return Self::Present;
                    }
                    any_active_shell = true;
                }
                ClientPresence::Shell { active: false, .. } => {}
                ClientPresence::Terminal => any_terminal = true,
            }
        }
        match (any_client, any_active_shell, any_terminal) {
            (false, _, _) => Self::Detached,
            (true, false, true) => Self::Present,
            _ => Self::Unfocused,
        }
    }

    fn allows(self, when: NotifyWhen) -> bool {
        match when {
            NotifyWhen::Always => true,
            NotifyWhen::Detached => self == Self::Detached,
            NotifyWhen::Away => matches!(self, Self::Detached | Self::Unfocused),
        }
    }
}

/// One transition worth telling. Holds no pane output or title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotifyEvent {
    pub(crate) status: NotifyStatus,
    pub(crate) agent: String,
    pub(crate) workspace: String,
    pub(crate) workspace_id: String,
    pub(crate) pane_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Delivery {
    url: String,
    content_type: &'static str,
    extra_headers: Vec<(&'static str, String)>,
    body: String,
}

pub(crate) struct ExternalNotifier {
    last_sent: HashMap<(String, NotifyStatus), Instant>,
    sender: Option<SyncSender<Delivery>>,
}

impl Default for ExternalNotifier {
    fn default() -> Self {
        Self::new()
    }
}

impl ExternalNotifier {
    pub(crate) fn new() -> Self {
        Self {
            last_sent: HashMap::new(),
            sender: None,
        }
    }

    /// A notifier whose messages land in the returned queue instead of a
    /// sender thread.
    #[cfg(test)]
    fn with_queue() -> (Self, Receiver<Delivery>) {
        let (tx, rx) = mpsc::sync_channel(QUEUE_CAPACITY);
        let notifier = Self {
            last_sent: HashMap::new(),
            sender: Some(tx),
        };
        (notifier, rx)
    }

    /// Queues a message when the config, presence and rate limit allow it.
    /// Returns whether a message was queued.
    pub(crate) fn notify(
        &mut self,
        config: &NotifyConfig,
        presence: Presence,
        event: &NotifyEvent,
    ) -> bool {
        let Some(url) = config.resolved_url() else {
            return false;
        };
        self.notify_to(
            config,
            url,
            presence,
            event,
            Instant::now(),
            SystemTime::now(),
        )
    }

    fn notify_to(
        &mut self,
        config: &NotifyConfig,
        url: String,
        presence: Presence,
        event: &NotifyEvent,
        now: Instant,
        wall_clock: SystemTime,
    ) -> bool {
        if !config.on.contains(&event.status) || !presence.allows(config.when) {
            return false;
        }
        let key = (event.pane_id.clone(), event.status);
        let interval = Duration::from_secs(config.min_interval_seconds);
        if self
            .last_sent
            .get(&key)
            .is_some_and(|sent_at| now.saturating_duration_since(*sent_at) < interval)
        {
            return false;
        }
        self.last_sent
            .retain(|_, sent_at| now.saturating_duration_since(*sent_at) < interval);
        let delivery = delivery_for(config.format, url, event, wall_clock);
        // Why only on success: a dropped message must not hold back the
        // next one for the same pane and status.
        let queued = self.enqueue(delivery);
        if queued {
            self.last_sent.insert(key, now);
        }
        queued
    }

    fn enqueue(&mut self, delivery: Delivery) -> bool {
        if self.sender.is_none() {
            let (tx, rx) = mpsc::sync_channel(QUEUE_CAPACITY);
            match crate::thread_spawn::spawn_named("herdr-notify", move || run_worker(rx)) {
                Ok(_) => self.sender = Some(tx),
                Err(err) => {
                    tracing::warn!(%err, "notify: could not start the sender thread");
                    return false;
                }
            }
        }
        let Some(sender) = &self.sender else {
            return false;
        };
        match sender.try_send(delivery) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("notify: too many messages waiting; dropped one");
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                self.sender = None;
                false
            }
        }
    }
}

fn run_worker(rx: Receiver<Delivery>) {
    while let Ok(delivery) = rx.recv() {
        match send_delivery(&delivery) {
            Ok(()) => tracing::debug!("notify: webhook accepted the message"),
            Err(err) => tracing::warn!(%err, "notify: webhook request failed"),
        }
    }
}

/// Runs one POST. The error never holds the address.
fn send_delivery(delivery: &Delivery) -> Result<(), String> {
    let config = curl_config(delivery);
    let deadline = Instant::now() + SEND_TIMEOUT + Duration::from_secs(2);
    let args = ["--disable", "--config", "-"];
    match crate::noninteractive_process::run_with_deadline(
        Path::new("curl"),
        &args,
        Some(config.into_bytes()),
        deadline,
    ) {
        Ok(output) if output.status == Some(0) => match response_code(&output.stdout) {
            Some(code) if (200..300).contains(&code) => Ok(()),
            // Why a redirect fails too: curl follows none, since following
            // would turn the POST into a GET. Why no `--fail`: it hides the
            // status behind exit code 22.
            Some(code) => Err(format!("webhook answered HTTP {code}")),
            None => Err("curl reported no HTTP status".to_owned()),
        },
        // Why no stderr: curl's message can name the host, and a webhook
        // host can itself be a secret.
        Ok(output) => Err(format!("curl exited with {:?}", output.status)),
        Err(err) => Err(format!("could not run curl: {err:?}")),
    }
}

/// The status `write-out` printed after the response body.
fn response_code(stdout: &str) -> Option<u16> {
    stdout.trim_end().rsplit('\n').next()?.trim().parse().ok()
}

fn status_text(status: NotifyStatus) -> &'static str {
    match status {
        NotifyStatus::Blocked => "needs attention",
        NotifyStatus::Done => "finished",
    }
}

fn status_name(status: NotifyStatus) -> &'static str {
    match status {
        NotifyStatus::Blocked => "blocked",
        NotifyStatus::Done => "done",
    }
}

fn message_line(event: &NotifyEvent) -> String {
    let headline = format!("{} {}", event.agent, status_text(event.status));
    if event.workspace.is_empty() {
        headline
    } else {
        format!("{headline}: {}", event.workspace)
    }
}

/// The local date and time for a chat message, or UTC in RFC 3339 when the
/// local time is unknown.
fn local_time_text(time: SystemTime) -> String {
    let seconds = time::OffsetDateTime::from(time).unix_timestamp();
    crate::platform::local_datetime_at(seconds)
        .map(|local| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                local.year(),
                u8::from(local.month()),
                local.day(),
                local.hour(),
                local.minute(),
                local.second()
            )
        })
        .unwrap_or_else(|| rfc3339(time))
}

/// The message line with the time, for formats a person reads.
fn timed_message_line(event: &NotifyEvent, time: SystemTime) -> String {
    format!("{} ({})", message_line(event), local_time_text(time))
}

fn rfc3339(time: SystemTime) -> String {
    time::OffsetDateTime::from(time)
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn delivery_for(
    format: NotifyFormat,
    url: String,
    event: &NotifyEvent,
    wall_clock: SystemTime,
) -> Delivery {
    match format {
        NotifyFormat::Json => Delivery {
            url,
            content_type: "application/json",
            extra_headers: Vec::new(),
            body: serde_json::json!({
                "event": "agent_status",
                "status": status_name(event.status),
                "agent": event.agent,
                "workspace": event.workspace,
                "workspace_id": event.workspace_id,
                "pane_id": event.pane_id,
                "message": message_line(event),
                "time": rfc3339(wall_clock),
            })
            .to_string(),
        },
        NotifyFormat::Slack => Delivery {
            url,
            content_type: "application/json",
            extra_headers: Vec::new(),
            body: serde_json::json!({ "text": timed_message_line(event, wall_clock) }).to_string(),
        },
        NotifyFormat::Ntfy => Delivery {
            url,
            content_type: "text/plain; charset=utf-8",
            extra_headers: vec![
                ("Title", NTFY_TITLE.to_owned()),
                (
                    "Tags",
                    match event.status {
                        NotifyStatus::Blocked => "bell",
                        NotifyStatus::Done => "white_check_mark",
                    }
                    .to_owned(),
                ),
            ],
            body: timed_message_line(event, wall_clock),
        },
    }
}

/// curl's config syntax: a double-quoted value takes `\\`, `\"`, `\n`, `\r`
/// and `\t` escapes.
fn quote_curl_value(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            ch if ch.is_control() => {}
            ch => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

fn header_value_is_safe(value: &str) -> bool {
    !value.chars().any(|ch| ch.is_control())
}

fn curl_config(delivery: &Delivery) -> String {
    let mut lines = vec![
        format!("url = {}", quote_curl_value(&delivery.url)),
        "proto = \"=http,https\"".to_owned(),
        "proto-redir = \"=http,https\"".to_owned(),
        "silent".to_owned(),
        "show-error".to_owned(),
        format!("max-time = {}", SEND_TIMEOUT.as_secs()),
        // Why discard the body: only the status matters, and an endpoint
        // could answer with any amount of data.
        format!("output = {}", quote_curl_value(NULL_DEVICE)),
        r#"write-out = "\n%{http_code}""#.to_owned(),
        "request = \"POST\"".to_owned(),
        format!(
            "header = {}",
            quote_curl_value(&format!("Content-Type: {}", delivery.content_type))
        ),
    ];
    for (name, value) in &delivery.extra_headers {
        if header_value_is_safe(value) {
            lines.push(format!(
                "header = {}",
                quote_curl_value(&format!("{name}: {value}"))
            ));
        }
    }
    lines.push(format!(
        "data-binary = {}",
        quote_curl_value(&delivery.body)
    ));
    let mut config = lines.join("\n");
    config.push('\n');
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://hooks.example.invalid/services/T000/B000/secret";

    fn event(status: NotifyStatus, pane: &str) -> NotifyEvent {
        NotifyEvent {
            status,
            agent: "claude".into(),
            workspace: "herdr".into(),
            workspace_id: "w1".into(),
            pane_id: pane.into(),
        }
    }

    fn config(format: NotifyFormat, when: NotifyWhen) -> NotifyConfig {
        NotifyConfig {
            webhook_url: URL.into(),
            format,
            when,
            ..NotifyConfig::default()
        }
    }

    fn send(
        notifier: &mut ExternalNotifier,
        config: &NotifyConfig,
        presence: Presence,
        event: &NotifyEvent,
        now: Instant,
    ) -> bool {
        notifier.notify_to(
            config,
            URL.to_owned(),
            presence,
            event,
            now,
            SystemTime::UNIX_EPOCH,
        )
    }

    #[test]
    fn presence_follows_active_shells_and_their_focus() {
        let active = |focus| ClientPresence::Shell {
            active: true,
            focus,
        };
        let switched = |focus| ClientPresence::Shell {
            active: false,
            focus,
        };
        let terminal = ClientPresence::Terminal;
        assert_eq!(Presence::from_clients([]), Presence::Detached);
        assert_eq!(
            Presence::from_clients([active(Some(false))]),
            Presence::Unfocused
        );
        assert_eq!(
            Presence::from_clients([active(Some(true))]),
            Presence::Present
        );
        assert_eq!(Presence::from_clients([active(None)]), Presence::Present);
        assert_eq!(
            Presence::from_clients([active(Some(false)), active(None)]),
            Presence::Present
        );
        // A connection switched to another server shows nothing of this one,
        // whatever focus it last reported.
        assert_eq!(
            Presence::from_clients([switched(Some(true))]),
            Presence::Unfocused
        );
        assert_eq!(
            Presence::from_clients([switched(None), active(Some(false))]),
            Presence::Unfocused
        );
        // A terminal attach reports no focus, so an unfocused shell decides.
        assert_eq!(
            Presence::from_clients([active(Some(false)), terminal]),
            Presence::Unfocused
        );
        assert_eq!(Presence::from_clients([terminal]), Presence::Present);
        assert_eq!(
            Presence::from_clients([switched(Some(true)), terminal]),
            Presence::Present
        );
    }

    #[test]
    fn when_setting_decides_which_presence_sends() {
        let now = Instant::now();
        let cases = [
            (NotifyWhen::Away, Presence::Detached, true),
            (NotifyWhen::Away, Presence::Unfocused, true),
            (NotifyWhen::Away, Presence::Present, false),
            (NotifyWhen::Detached, Presence::Detached, true),
            (NotifyWhen::Detached, Presence::Unfocused, false),
            (NotifyWhen::Always, Presence::Present, true),
        ];
        for (when, presence, expected) in cases {
            let (mut notifier, _queue) = ExternalNotifier::with_queue();
            let config = config(NotifyFormat::Json, when);
            assert_eq!(
                send(
                    &mut notifier,
                    &config,
                    presence,
                    &event(NotifyStatus::Blocked, "p1"),
                    now
                ),
                expected,
                "{when:?} {presence:?}"
            );
        }
    }

    #[test]
    fn on_filters_statuses() {
        let (mut notifier, _queue) = ExternalNotifier::with_queue();
        let config = NotifyConfig {
            on: vec![NotifyStatus::Blocked],
            ..config(NotifyFormat::Json, NotifyWhen::Always)
        };
        let now = Instant::now();
        assert!(!send(
            &mut notifier,
            &config,
            Presence::Present,
            &event(NotifyStatus::Done, "p1"),
            now
        ));
        assert!(send(
            &mut notifier,
            &config,
            Presence::Present,
            &event(NotifyStatus::Blocked, "p1"),
            now
        ));
    }

    #[test]
    fn same_pane_and_status_is_rate_limited_but_others_are_not() {
        let (mut notifier, queue) = ExternalNotifier::with_queue();
        let config = config(NotifyFormat::Json, NotifyWhen::Always);
        let now = Instant::now();
        let blocked = event(NotifyStatus::Blocked, "p1");
        assert!(send(
            &mut notifier,
            &config,
            Presence::Present,
            &blocked,
            now
        ));
        assert!(!send(
            &mut notifier,
            &config,
            Presence::Present,
            &blocked,
            now + Duration::from_secs(59)
        ));
        assert!(send(
            &mut notifier,
            &config,
            Presence::Present,
            &event(NotifyStatus::Done, "p1"),
            now
        ));
        assert!(send(
            &mut notifier,
            &config,
            Presence::Present,
            &event(NotifyStatus::Blocked, "p2"),
            now
        ));
        assert!(send(
            &mut notifier,
            &config,
            Presence::Present,
            &blocked,
            now + Duration::from_secs(60)
        ));
        assert_eq!(queue.try_iter().count(), 4);
    }

    #[test]
    fn a_dropped_message_does_not_hold_back_the_next_one() {
        let (mut notifier, queue) = ExternalNotifier::with_queue();
        let config = config(NotifyFormat::Json, NotifyWhen::Always);
        let now = Instant::now();
        for pane in 0..QUEUE_CAPACITY {
            assert!(send(
                &mut notifier,
                &config,
                Presence::Present,
                &event(NotifyStatus::Blocked, &format!("p{pane}")),
                now
            ));
        }
        let late = event(NotifyStatus::Blocked, "late");
        assert!(!send(&mut notifier, &config, Presence::Present, &late, now));
        assert_eq!(queue.try_iter().count(), QUEUE_CAPACITY);
        assert!(send(&mut notifier, &config, Presence::Present, &late, now));
    }

    #[test]
    fn local_time_is_in_the_message_or_utc_when_unknown() {
        let text = local_time_text(SystemTime::UNIX_EPOCH);
        let local = crate::platform::local_datetime_at(0);
        if local.is_some() {
            assert_eq!(text.len(), "1970-01-01 00:00:00".len(), "{text}");
            assert!(text.starts_with("19"), "{text}");
        } else {
            assert_eq!(text, "1970-01-01T00:00:00Z");
        }
    }

    #[test]
    fn disabled_without_an_address() {
        let (mut notifier, queue) = ExternalNotifier::with_queue();
        let config = NotifyConfig {
            when: NotifyWhen::Always,
            ..NotifyConfig::default()
        };
        assert!(!notifier.notify(
            &config,
            Presence::Detached,
            &event(NotifyStatus::Blocked, "p1")
        ));
        assert_eq!(queue.try_iter().count(), 0);
    }

    #[test]
    fn json_body_names_the_event_without_pane_output() {
        let delivery = delivery_for(
            NotifyFormat::Json,
            URL.into(),
            &event(NotifyStatus::Blocked, "w1-1"),
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(delivery.content_type, "application/json");
        let body: serde_json::Value = serde_json::from_str(&delivery.body).unwrap();
        assert_eq!(body["status"], "blocked");
        assert_eq!(body["agent"], "claude");
        assert_eq!(body["workspace"], "herdr");
        assert_eq!(body["pane_id"], "w1-1");
        assert_eq!(body["message"], "claude needs attention: herdr");
        assert_eq!(body["time"], "1970-01-01T00:00:00Z");
    }

    #[test]
    fn slack_and_ntfy_bodies() {
        let done = event(NotifyStatus::Done, "p1");
        let slack = delivery_for(
            NotifyFormat::Slack,
            URL.into(),
            &done,
            SystemTime::UNIX_EPOCH,
        );
        let body: serde_json::Value = serde_json::from_str(&slack.body).unwrap();
        let expected = format!(
            "claude finished: herdr ({})",
            local_time_text(SystemTime::UNIX_EPOCH)
        );
        assert_eq!(body, serde_json::json!({ "text": expected }));

        let ntfy = delivery_for(
            NotifyFormat::Ntfy,
            URL.into(),
            &done,
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(ntfy.body, expected);
        assert!(ntfy.content_type.starts_with("text/plain"));
        assert!(ntfy.extra_headers.contains(&("Title", "herdr".to_owned())));
    }

    #[test]
    fn curl_config_quotes_values_and_keeps_the_address_off_the_command_line() {
        let delivery = Delivery {
            url: URL.into(),
            content_type: "application/json",
            extra_headers: vec![("Title", "bad\nInjected: yes".into())],
            body: "{\"text\":\"a \\\"quoted\\\" \\\\ path\nnext\"}".into(),
        };
        let config = curl_config(&delivery);
        assert!(config.contains(&format!("url = \"{URL}\"\n")));
        assert!(config.contains("proto = \"=http,https\"\n"));
        assert!(config.contains("header = \"Content-Type: application/json\"\n"));
        assert!(config.contains(&format!("output = \"{NULL_DEVICE}\"\n")));
        assert!(!config.contains("Injected"), "{config}");
        assert!(
            config.contains(r#"data-binary = "{\"text\":\"a \\\"quoted\\\" \\\\ path\nnext\"}""#),
            "{config}"
        );
        assert_eq!(
            config
                .lines()
                .filter(|line| line.starts_with("url"))
                .count(),
            1
        );
        assert_eq!(quote_curl_value("a\u{7}b\tc"), "\"ab\\tc\"");
    }

    #[cfg(unix)]
    #[test]
    fn sends_the_body_to_a_local_endpoint_through_curl() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut request_line = String::new();
            reader.read_line(&mut request_line).expect("request line");
            let mut content_length = 0usize;
            let mut content_type = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                let line = line.trim_end();
                if line.is_empty() {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    content_length = value.trim().parse().expect("length");
                }
                if let Some(value) = lower.strip_prefix("content-type:") {
                    content_type = value.trim().to_owned();
                }
            }
            let mut body = vec![0; content_length];
            reader.read_exact(&mut body).expect("body");
            let mut stream = stream;
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .expect("respond");
            (
                request_line,
                content_type,
                String::from_utf8(body).expect("utf8"),
            )
        });

        let delivery = delivery_for(
            NotifyFormat::Slack,
            format!("http://127.0.0.1:{port}/hook?token=abc"),
            &event(NotifyStatus::Blocked, "p1"),
            SystemTime::UNIX_EPOCH,
        );
        send_delivery(&delivery).expect("delivery succeeds");
        let (request_line, content_type, body) = server.join().expect("server thread");
        assert!(
            request_line.starts_with("POST /hook?token=abc "),
            "{request_line}"
        );
        assert_eq!(content_type, "application/json");
        let expected = serde_json::json!({
            "text": format!(
                "claude needs attention: herdr ({})",
                local_time_text(SystemTime::UNIX_EPOCH)
            )
        });
        assert_eq!(body, expected.to_string());
    }

    /// Answers one request with `response` after reading its headers and body.
    #[cfg(unix)]
    fn serve_once(response: &'static str) -> (u16, std::thread::JoinHandle<()>) {
        use std::io::{BufRead, BufReader, Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                let line = line.trim_end().to_ascii_lowercase();
                if line.is_empty() {
                    break;
                }
                if let Some(value) = line.strip_prefix("content-length:") {
                    content_length = value.trim().parse().expect("length");
                }
            }
            let mut body = vec![0; content_length];
            reader.read_exact(&mut body).expect("body");
            let mut stream = stream;
            stream.write_all(response.as_bytes()).expect("respond");
        });
        (port, server)
    }

    #[cfg(unix)]
    #[test]
    fn a_redirect_is_a_failed_delivery_and_the_error_hides_both_addresses() {
        let (port, server) = serve_once(
            "HTTP/1.1 301 Moved Permanently\r\nLocation: https://example.invalid/moved-token\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let delivery = delivery_for(
            NotifyFormat::Json,
            format!("http://127.0.0.1:{port}/secret-token"),
            &event(NotifyStatus::Done, "p1"),
            SystemTime::UNIX_EPOCH,
        );
        let err = send_delivery(&delivery).expect_err("a redirect posts nothing");
        server.join().expect("server thread");
        assert!(err.contains("301"), "{err}");
        assert!(!err.contains("secret-token"), "{err}");
        assert!(!err.contains("moved-token"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_success_response_with_a_body_is_accepted() {
        let (port, server) = serve_once(
            "HTTP/1.1 201 Created\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n",
        );
        let delivery = delivery_for(
            NotifyFormat::Json,
            format!("http://127.0.0.1:{port}/hook"),
            &event(NotifyStatus::Done, "p1"),
            SystemTime::UNIX_EPOCH,
        );
        send_delivery(&delivery).expect("a 2xx response is a delivery");
        server.join().expect("server thread");
    }

    #[cfg(unix)]
    #[test]
    fn an_error_status_is_logged_by_its_code() {
        let (port, server) =
            serve_once("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let delivery = delivery_for(
            NotifyFormat::Json,
            format!("http://127.0.0.1:{port}/secret-token"),
            &event(NotifyStatus::Done, "p1"),
            SystemTime::UNIX_EPOCH,
        );
        let err = send_delivery(&delivery).expect_err("a 404 posts nothing");
        server.join().expect("server thread");
        assert!(err.contains("404"), "{err}");
        assert!(!err.contains("secret-token"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn failed_delivery_error_hides_the_address() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        let url = format!("http://127.0.0.1:{port}/secret-token");
        let delivery = delivery_for(
            NotifyFormat::Json,
            url.clone(),
            &event(NotifyStatus::Done, "p1"),
            SystemTime::UNIX_EPOCH,
        );
        let err = send_delivery(&delivery).expect_err("nothing listens");
        assert!(!err.contains("secret-token"), "{err}");
        assert!(!err.contains("127.0.0.1"), "{err}");
    }
}
