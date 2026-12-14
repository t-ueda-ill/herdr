//! One connection per machine: its own request lane, answers and snapshot.
//! The shown machine streams its pane surface; the others only keep their
//! space lists current.

use super::*;
use herdr::protocol::ClientShellSnapshot;

/// How a machine's connection stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LinkStatus {
    Connecting,
    Connected,
    /// Why the connection ended or never opened.
    Down(String),
}

/// A machine and everything its connection carries.
pub(super) struct Link {
    pub(super) target: Target,
    pub(super) session: String,
    pub(super) label: String,
    pub(super) status: LinkStatus,
    pub(super) connection: Option<Connection>,
    pub(super) methods: Vec<String>,
    /// The herdr version the server reported when it last accepted us.
    pub(super) server_version: Option<String>,
    /// Whether the server turned the window away as too old or too new.
    pub(super) incompatible: bool,
    pub(super) pending: HashMap<String, Pending>,
    pub(super) queue: requests::RequestQueue,
    pub(super) next_request: u64,
    pub(super) snapshot: Option<ClientShellSnapshot>,
    /// Failed connections in a row, for the wait before the next try.
    pub(super) attempts: u32,
    /// Whether a connection is being opened or waits to be retried.
    pub(super) opening: bool,
}

/// How long to wait before reconnecting after `attempts` failures in a
/// row: doubling from two seconds up to half a minute.
pub(super) fn retry_delay(attempts: u32) -> std::time::Duration {
    std::time::Duration::from_secs((2u64 << attempts.min(4)).min(30))
}

impl Link {
    pub(super) fn new(target: Target, session: String, label: String) -> Self {
        Self {
            target,
            session,
            label,
            status: LinkStatus::Connecting,
            connection: None,
            methods: Vec::new(),
            server_version: None,
            incompatible: false,
            pending: HashMap::new(),
            queue: requests::RequestQueue::default(),
            next_request: 0,
            snapshot: None,
            attempts: 0,
            opening: false,
        }
    }

    pub(super) fn supports(&self, method: &str) -> bool {
        self.methods.is_empty() || self.methods.iter().any(|m| m == method)
    }

    /// Whether the server names this method. Why not `supports`: that
    /// takes an empty list as everything, and an older server answers an
    /// unknown method with an error instead of the plain one this falls
    /// back to.
    pub(super) fn advertises(&self, method: &str) -> bool {
        self.methods.iter().any(|m| m == method)
    }
}

impl HerdrApp {
    pub(super) fn link(&self) -> &Link {
        &self.links[self.active]
    }

    /// Tries the machine again after a wait that grows with each failure.
    pub(super) fn schedule_reconnect(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = &mut self.links[index];
        if link.opening {
            return;
        }
        link.opening = true;
        let delay = retry_delay(link.attempts);
        link.attempts = link.attempts.saturating_add(1);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.links[index].opening = false;
                this.connect(index, window, cx);
            });
        })
        .detach();
    }

    /// Reconnects a machine that is down, at once.
    pub(super) fn reconnect_now(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = &self.links[index];
        if link.connection.is_none() && !link.opening {
            self.connect(index, window, cx);
        }
    }

    pub(super) fn connect(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.links[index].opening {
            return;
        }
        // Why: see `holds_connections`. The update, or the end of the hold,
        // reconnects every link on the machine.
        if self
            .server_updates
            .holds_connections(&self.links[index].target, std::time::Instant::now())
        {
            self.links[index].status = LinkStatus::Down("waiting for the herdr update".into());
            cx.notify();
            return;
        }
        self.links[index].opening = true;
        self.links[index].status = LinkStatus::Connecting;
        let (sender, receiver) = smol::channel::unbounded::<Event>();
        let target = self.links[index].target.clone();
        let session = self.links[index].session.clone();
        let (cols, rows) = self.terminal.read(cx).grid().unwrap_or((100, 30));
        let cell_px = self.terminal.read(cx).cell_px();
        let opening = cx.background_spawn(async move {
            Connection::open(
                &target,
                &session,
                ClientSurfaceSize { cols, rows },
                cell_px,
                move |event| sender.send_blocking(event).is_ok(),
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            match opening.await {
                Ok(connection) => {
                    log::info!("connection {index} opened");
                    let _ = this.update(cx, |this, cx| {
                        let link = &mut this.links[index];
                        link.connection = Some(connection);
                        link.status = LinkStatus::Connected;
                        link.opening = false;
                        link.attempts = 0;
                        if index == this.active {
                            this.model.status = format!("connected to {}", this.link().label);
                            this.send_resize(cx);
                        }
                        cx.notify();
                    });
                }
                Err(error) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        let link = &mut this.links[index];
                        link.opening = false;
                        let delay = retry_delay(link.attempts);
                        link.status =
                            LinkStatus::Down(format!("{error}; retrying in {}s", delay.as_secs()));
                        if index == this.active {
                            this.model.status = format!("could not connect: {error}");
                        }
                        let incompatible =
                            error.to_string() == crate::connection::INCOMPATIBLE_SERVER;
                        this.links[index].incompatible = incompatible;
                        if incompatible {
                            let reason = format!(
                                "The herdr on {} does not match this window. Update it to connect.",
                                this.links[index].label
                            );
                            this.offer_server_update(index, reason, false);
                        }
                        this.schedule_reconnect(index, window, cx);
                        cx.notify();
                    });
                    return;
                }
            }
            while let Ok(event) = receiver.recv().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_link_event(index, event, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn send(&mut self, message: ClientMessage) {
        self.send_to(self.active, message);
    }

    pub(super) fn send_to(&mut self, index: usize, message: ClientMessage) {
        let link = &mut self.links[index];
        if let Some(connection) = link.connection.as_mut() {
            if let Err(error) = connection.send(&message) {
                link.connection = None;
                link.status = LinkStatus::Down(format!("send failed: {error}"));
                if index == self.active {
                    self.model.status = format!("send failed: {error}");
                }
            }
        }
    }

    pub(super) fn request(&mut self, method: Method, pending: Pending) {
        self.request_to(self.active, method, pending);
    }

    pub(super) fn request_to(&mut self, index: usize, method: Method, pending: Pending) {
        let link = &mut self.links[index];
        if link.snapshot.is_none() {
            return;
        }
        link.next_request += 1;
        let id = format!("gpui-{}", link.next_request);
        link.pending.insert(id.clone(), pending);
        link.queue.push(id, method);
        self.pump(index);
    }

    /// Sends a request past the queue. Only for `files.cancel`, which the
    /// server takes while another command runs; its answer matches no
    /// pending request and is dropped.
    pub(super) fn send_past_queue(&mut self, index: usize, id: String, method: Method) {
        let Some(boot_id) = self.links[index]
            .snapshot
            .as_ref()
            .map(|s| s.boot_id.clone())
        else {
            return;
        };
        self.send_to(index, request_message(&boot_id, &id, method));
    }

    /// Sends a machine's next queued request when its lane is free.
    pub(super) fn pump(&mut self, index: usize) {
        let link = &mut self.links[index];
        let Some(boot_id) = link.snapshot.as_ref().map(|s| s.boot_id.clone()) else {
            return;
        };
        if let Some((id, method)) = link.queue.next(std::time::Instant::now()) {
            self.send_to(index, request_message(&boot_id, &id, method));
        }
    }

    pub(super) fn supports(&self, method: &str) -> bool {
        self.link().supports(method)
    }

    /// Starts or stops a machine's pane surface stream. Why stop it: a
    /// machine not shown would otherwise send every frame of its terminals.
    fn set_surface_active(&mut self, index: usize, active: bool) {
        if !self.links[index].supports("client_shell.surface.set") {
            return;
        }
        if let Some(method) = requests::surface_active(active) {
            self.request_to(index, method, Pending::Ignore);
        }
    }

    /// Shows another machine: its spaces, files and terminals. Refused
    /// while a document holds unsaved edits, which would otherwise be
    /// saved to the wrong machine.
    pub(super) fn switch_machine(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        if index == self.active || index >= self.links.len() {
            return index == self.active;
        }
        if self.upload_busy() {
            self.model.status = "wait for the upload to finish before switching machines".into();
            cx.notify();
            return false;
        }
        if self.model.documents.iter().any(|document| document.dirty()) {
            self.model.status =
                "save or close the changed documents before switching machines".into();
            cx.notify();
            return false;
        }
        let previous = self.active;
        self.cancel_search();
        self.set_surface_active(previous, false);
        self.active = index;
        self.set_surface_active(index, true);
        self.model = self.model.for_another_machine();
        self.editors.clear();
        self.preview_texts.clear();
        self.images.clear();
        self.image_errors.clear();
        // Why the players too: one left behind would be drawn for the same
        // path on this machine until its own bytes arrive.
        self.cast_bytes.clear();
        self.casts.clear();
        // Why dropped: typing in the bar does not mark the document changed,
        // so the switch is allowed, and saving would write into a document of
        // the same path on this machine.
        self.cell_edit = None;
        self.downloads.clear();
        self.details = None;
        self.not_git = None;
        self.reset_plugins(cx);
        if let Some(snapshot) = self.links[index].snapshot.clone() {
            if let Some(workspace) = self.model.apply_snapshot(snapshot) {
                self.list(workspace, None);
            }
        }
        self.model.status = format!("showing {}", self.link().label);
        self.send_resize(cx);
        cx.notify();
        true
    }

    pub(super) fn on_link_event(
        &mut self,
        index: usize,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::debug!(
            "event {index} {}",
            format!("{event:?}").chars().take(60).collect::<String>()
        );
        let shown = index == self.active;
        match event {
            Event::Connected {
                methods,
                server_version,
            } => {
                self.links[index].methods = methods;
                self.links[index].server_version = Some(server_version);
                self.links[index].incompatible = false;
            }
            Event::Snapshot(snapshot) => {
                let first = self.links[index].snapshot.is_none();
                self.links[index].snapshot = Some((*snapshot).clone());
                if shown {
                    if let Some(workspace) = self.model.apply_snapshot(*snapshot) {
                        self.list(workspace, None);
                    }
                    self.show_notice();
                } else if first {
                    self.set_surface_active(index, false);
                }
            }
            Event::Surface(surface) if shown => {
                let surface = Arc::new(*surface);
                self.model.surface = Some((*surface).clone());
                self.terminal
                    .update(cx, |terminal, cx| terminal.set_surface(surface, cx));
            }
            Event::Surface(_) => {}
            Event::Response { request_id, result } => {
                let link = &mut self.links[index];
                link.queue.finish(&request_id);
                let pending = link.pending.remove(&request_id);
                match pending {
                    // Why from any machine: Go to previews agents of every
                    // machine, not only the shown one.
                    Some(
                        pending @ (Pending::GoToTasks { .. }
                        | Pending::GoToResult { .. }
                        | Pending::GoToScreen),
                    ) => self.on_go_to(pending, *result),
                    // Why from any machine: a copy keeps going back and
                    // forth while another machine is shown, and a dropped
                    // answer would leave it transferring for good.
                    Some(Pending::Copy(id, step)) => self.copy_answer(id, step, *result, cx),
                    // Why from any machine: the user may switch while an
                    // off-host probe runs, and its failure must still offer
                    // the editor.
                    Some(Pending::OpenedWith(path, command, origin)) => {
                        if let Err(error) = *result {
                            self.open_failed(&path, &origin, &command, &error, cx);
                        }
                    }
                    Some(pending) if shown => self.on_response(pending, *result, window, cx),
                    _ => {}
                }
                self.pump(index);
            }
            Event::Notice(notice) => {
                self.model.status = if shown {
                    notice
                } else {
                    format!("{}: {notice}", self.links[index].label)
                };
            }
            Event::Clipboard(text) if shown => {
                let count = text.chars().count();
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.model.status = format!("a pane copied {count} characters");
            }
            Event::Title(title) if shown => {
                let base = format!("herdr — {}", self.links[index].label);
                self.window_title = match title {
                    Some(title) => format!("{title} — {base}"),
                    None => base,
                };
                window.set_window_title(&self.window_title);
            }
            Event::Clipboard(_) | Event::Title(_) => {}
            Event::Bell => {
                if shown {
                    self.ring_bell(cx);
                }
                if self.settings.attention && !window.is_window_active() {
                    window.request_attention();
                }
            }
            Event::Toast {
                title,
                body,
                pane_id,
            } => {
                if self.settings.sends_to_desktop(window.is_window_active()) {
                    let (title, body) = (title.clone(), body.clone());
                    cx.background_spawn(async move {
                        if let Err(error) =
                            herdr::show_desktop_notification(&title, body.as_deref())
                        {
                            log::warn!("desktop notification failed: {error}");
                        }
                    })
                    .detach();
                }
                self.toasts.push(crate::model::Toast {
                    title,
                    body,
                    machine: index,
                    pane_id,
                    open: None,
                    at: std::time::Instant::now(),
                });
                if self.settings.attention && !window.is_window_active() {
                    window.request_attention();
                }
            }
            Event::Resync(reason) => {
                log::debug!("surface resync: {reason}");
                if shown {
                    self.send_resize(cx);
                }
            }
            Event::Closed(reason) => {
                // Why here: the requests cleared below never get an answer,
                // so the download would stay running for good, refusing the
                // next one and holding a restart for an update back.
                if self.download.drop_link(index) {
                    self.saving = None;
                    self.model.status = format!("download stopped: {reason}");
                }
                let link = &mut self.links[index];
                link.queue.clear();
                let copies: Vec<u64> = link
                    .pending
                    .values()
                    .filter_map(|pending| match pending {
                        Pending::Copy(id, _) => Some(*id),
                        _ => None,
                    })
                    .collect();
                link.pending.clear();
                for id in copies {
                    self.copy_failed(id, reason.clone());
                }
                let link = &mut self.links[index];
                link.connection = None;
                link.status = LinkStatus::Down(format!(
                    "{reason}; reconnecting in {}s",
                    retry_delay(link.attempts).as_secs()
                ));
                self.schedule_reconnect(index, window, cx);
                if shown {
                    self.upload = None;
                    self.upload_collision = None;
                    self.model.status = reason;
                    // Why: the reads cleared above get no answer, and a
                    // restarted server counts its revisions from zero again.
                    self.plugins.forget_views();
                    self.forget_plugin_pictures(cx);
                }
            }
        }
        cx.notify();
    }
}

/// Which link carries the one download into this computer. Why from its
/// begin request: until the server answers, `saving` is empty, and a second
/// download on another link would take the place of the first.
#[derive(Debug, Default)]
pub(super) struct DownloadSlot(Option<usize>);

impl DownloadSlot {
    /// Takes the slot for `link`; false while another download holds it.
    pub(super) fn claim(&mut self, link: usize) -> bool {
        if self.0.is_some() {
            return false;
        }
        self.0 = Some(link);
        true
    }

    pub(super) fn release(&mut self) {
        self.0 = None;
    }

    pub(super) fn busy(&self) -> bool {
        self.0.is_some()
    }

    /// Frees the slot if `link` held it; true when it did.
    pub(super) fn drop_link(&mut self, link: usize) -> bool {
        if self.0 == Some(link) {
            self.0 = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{retry_delay, DownloadSlot};

    #[test]
    fn a_closed_link_ends_only_the_download_it_carried() {
        let mut slot = DownloadSlot::default();
        assert!(!slot.busy());
        assert!(slot.claim(0));
        assert!(
            !slot.claim(1),
            "one download at a time, from its request on"
        );
        assert!(!slot.drop_link(1), "another link's download goes on");
        assert!(slot.busy());
        assert!(slot.drop_link(0));
        assert!(!slot.busy());
        assert!(slot.claim(1));
        slot.release();
        assert!(!slot.busy());
    }

    #[test]
    fn retries_wait_longer_after_each_failure_up_to_half_a_minute() {
        let waits = (0..7).map(|n| retry_delay(n).as_secs()).collect::<Vec<_>>();
        assert_eq!(waits, [2, 4, 8, 16, 30, 30, 30]);
    }
}
