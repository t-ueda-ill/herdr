//! Cards over the window: the server's announcements and release notes,
//! agent integrations, and the list of every action and its key.

use super::*;
use herdr::api::schema::{IntegrationInfo, IntegrationState, IntegrationTarget};

/// A card shown over the window until it is closed.
#[derive(Clone, Debug)]
pub(super) enum Overlay {
    /// A product announcement or release notes, dismissed on the server.
    Notice {
        title: String,
        body: String,
        dismiss: Dismiss,
    },
    /// Agent integrations; `None` while the list is read.
    Integrations(Option<Vec<IntegrationInfo>>),
    /// Every action with its key.
    Help,
}

/// What dismissing a notice tells the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Dismiss {
    Announcement { id: String, version: String },
    ReleaseNotes { version: String },
}

impl Dismiss {
    fn method(&self) -> Option<Method> {
        match self {
            Self::Announcement { id, version } => requests::dismiss_announcement(id, version),
            Self::ReleaseNotes { version } => requests::dismiss_release_notes(version),
        }
    }
}

/// The notice a snapshot asks to show, skipping ones closed already.
pub(super) fn notice_for(snapshot: &ClientShellSnapshot, closed: &[Dismiss]) -> Option<Overlay> {
    if let Some(announcement) = &snapshot.product_announcement {
        let dismiss = Dismiss::Announcement {
            id: announcement.id.clone(),
            version: announcement.version.clone(),
        };
        if !closed.contains(&dismiss) {
            return Some(Overlay::Notice {
                title: announcement.title.clone(),
                body: announcement.body.clone(),
                dismiss,
            });
        }
    }
    let notes = snapshot.release_notes.as_ref()?;
    let dismiss = Dismiss::ReleaseNotes {
        version: notes.version.clone(),
    };
    (!closed.contains(&dismiss)).then(|| Overlay::Notice {
        title: format!("What's new in {}", notes.version),
        body: notes.body.clone(),
        dismiss,
    })
}

fn target_name(target: IntegrationTarget) -> String {
    serde_json::to_value(target)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

use herdr::protocol::ClientShellSnapshot;

impl HerdrApp {
    /// Shows the snapshot's notice, unless another card is open.
    pub(super) fn show_notice(&mut self) {
        if self.overlay.is_some() {
            return;
        }
        if let Some(snapshot) = self.model.snapshot.as_ref() {
            self.overlay = notice_for(snapshot, &self.closed_notices);
        }
    }

    pub(super) fn close_overlay(&mut self, cx: &mut Context<Self>) {
        if let Some(Overlay::Notice { dismiss, .. }) = self.overlay.take() {
            if let Some(method) = dismiss.method() {
                self.request(method, Pending::Ignore);
            }
            self.closed_notices.push(dismiss);
        }
        cx.notify();
    }

    pub(super) fn open_integrations(&mut self, cx: &mut Context<Self>) {
        self.overlay = Some(Overlay::Integrations(None));
        if let Some(method) = requests::list_integrations() {
            self.request(method, Pending::Integrations);
        }
        cx.notify();
    }

    pub(super) fn install_integration(
        &mut self,
        target: IntegrationTarget,
        cx: &mut Context<Self>,
    ) {
        if let Some(method) = requests::install_integration(&target_name(target)) {
            self.request(method, Pending::IntegrationInstalled);
            self.model.status = format!("installing the {} integration…", target_name(target));
        }
        cx.notify();
    }

    pub(super) fn open_help(&mut self, _: &OpenHelp, _: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Some(Overlay::Help);
        cx.notify();
    }

    /// Tints the terminal for a moment, then repaints it plain.
    pub(super) fn ring_bell(&mut self, cx: &mut Context<Self>) {
        const BELL: std::time::Duration = std::time::Duration::from_millis(250);
        self.bell_until = Some(std::time::Instant::now() + BELL);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BELL).await;
            let _ = this.update(cx, |this, cx| {
                this.bell_until = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// The notifications in the top right corner; a click on one about a
    /// pane shows that pane.
    pub(super) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.toasts.shown.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .when(
                    self.settings.toast_corner == crate::settings::Corner::TopRight,
                    |this| this.top(px(40.)),
                )
                .when(
                    self.settings.toast_corner == crate::settings::Corner::BottomRight,
                    |this| this.bottom(px(32.)),
                )
                .right(px(12.))
                .w(px(340.))
                .flex()
                .flex_col()
                .gap_2()
                .children(self.toasts.shown.iter().enumerate().map(|(index, toast)| {
                    let machine = toast.machine;
                    let pane = toast.pane_id.clone();
                    div()
                        .id(("toast", index))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_3()
                        .rounded_md()
                        .bg(rgb(color::panel()))
                        .border_1()
                        .border_color(rgb(color::accent()))
                        .cursor_pointer()
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(color::text()))
                                .child(toast.title.clone()),
                        )
                        .children(toast.body.clone().map(|body| {
                            div().text_xs().text_color(rgb(color::muted())).child(body)
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if index < this.toasts.shown.len() {
                                this.toasts.shown.remove(index);
                            }
                            if let Some(pane) = pane.clone() {
                                if this.switch_machine(machine, cx) {
                                    this.model.main = Some(MainTab::Terminals);
                                    this.request(requests::focus_pane(&pane), Pending::Ignore);
                                }
                            }
                            cx.notify();
                        }))
                })),
        )
    }

    pub(super) fn render_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let overlay = self.overlay.as_ref()?;
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .bg(rgb(color::selected()))
                .hover(|this| this.bg(rgb(color::hover())))
                .child(label)
        };
        let (title, body): (String, AnyElement) = match overlay {
            Overlay::Notice { title, body, .. } => (
                title.clone(),
                div()
                    .id("notice-body")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .child(gpui_component::text::TextView::markdown(
                        "notice",
                        body.clone(),
                    ))
                    .into_any_element(),
            ),
            Overlay::Integrations(None) => (
                "Agent integrations".into(),
                div()
                    .text_color(rgb(color::muted()))
                    .child("reading…")
                    .into_any_element(),
            ),
            Overlay::Integrations(Some(items)) => (
                "Agent integrations".into(),
                div()
                    .id("integrations")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .children(items.iter().enumerate().map(|(index, item)| {
                        let target = item.target;
                        let (state, tone) = match item.state {
                            IntegrationState::Current => ("installed", color::done()),
                            IntegrationState::Outdated => ("update available", color::working()),
                            IntegrationState::NotInstalled => ("not installed", color::muted()),
                        };
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(160.)).text_sm().child(item.label.clone()))
                            .child(div().flex_1().text_xs().text_color(rgb(tone)).child(state))
                            .when(
                                item.available && item.state != IntegrationState::Current,
                                |this| {
                                    this.child(
                                        div()
                                            .id(("install", index))
                                            .px_2()
                                            .rounded_md()
                                            .text_xs()
                                            .cursor_pointer()
                                            .text_color(rgb(color::accent()))
                                            .hover(|this| this.bg(rgb(color::hover())))
                                            .child("Install")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.install_integration(target, cx)
                                            })),
                                    )
                                },
                            )
                            .when(!item.available, |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(color::muted()))
                                        .child(format!("{} not found", item.command)),
                                )
                            })
                    }))
                    .into_any_element(),
            ),
            Overlay::Help => (
                "Actions and keys".into(),
                div()
                    .id("help")
                    .flex()
                    .flex_col()
                    .max_h(px(480.))
                    .overflow_y_scroll()
                    .children(
                        crate::model::palette_entries(None)
                            .into_iter()
                            .map(|entry| {
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .gap_3()
                                    .py_0p5()
                                    .text_sm()
                                    .child(entry.label)
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(color::muted()))
                                            .child(entry.hint),
                                    )
                            }),
                    )
                    .into_any_element(),
            ),
        };
        Some(
            div()
                .absolute()
                .top(px(64.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(620.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_4()
                        .rounded_md()
                        .bg(rgb(color::panel()))
                        .border_1()
                        .border_color(rgb(color::border()))
                        .child(
                            div()
                                .text_color(rgb(color::text()))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(body)
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .justify_end()
                                .child(button("overlay-close", "Close").on_click(
                                    cx.listener(|this, _, _, cx| this.close_overlay(cx)),
                                )),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::protocol::{ClientShellProductAnnouncement, ClientShellReleaseNotes};

    fn snapshot() -> ClientShellSnapshot {
        crate::model::tests_support::snapshot()
    }

    #[test]
    fn an_announcement_shows_before_release_notes_and_closed_ones_stay_closed() {
        let mut with = snapshot();
        assert!(notice_for(&with, &[]).is_none());
        with.release_notes = Some(ClientShellReleaseNotes {
            version: "1.2".into(),
            body: "notes".into(),
            preview: false,
        });
        with.product_announcement = Some(ClientShellProductAnnouncement {
            version: "1".into(),
            id: "a".into(),
            title: "Hello".into(),
            body: "body".into(),
            preview: false,
        });
        let Some(Overlay::Notice { title, dismiss, .. }) = notice_for(&with, &[]) else {
            panic!("a notice");
        };
        assert_eq!(title, "Hello");
        let Some(Overlay::Notice { dismiss: next, .. }) = notice_for(&with, &[dismiss]) else {
            panic!("the release notes next");
        };
        assert_eq!(
            next,
            Dismiss::ReleaseNotes {
                version: "1.2".into()
            }
        );
        assert!(notice_for(
            &with,
            &[
                Dismiss::Announcement {
                    id: "a".into(),
                    version: "1".into()
                },
                next
            ]
        )
        .is_none());
    }

    #[test]
    fn integration_targets_are_named_as_the_api_spells_them() {
        assert_eq!(target_name(IntegrationTarget::Claude), "claude");
        assert_eq!(
            target_name(IntegrationTarget::AntigravityCli),
            "antigravity_cli"
        );
    }
}
