//! The sidebar, tab bar and status line.

use super::*;

impl HerdrApp {
    pub(super) fn render_layer_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layer = self.model.layer;
        let blocked = self.model.snapshot.as_ref().map_or(0, blocked_elsewhere);
        let segment = |id: &'static str, label: &'static str, active: bool| {
            div()
                .id(id)
                .flex_1()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap_1()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .text_color(rgb(if active {
                    color::text()
                } else {
                    color::muted()
                }))
                .when(active, |this| this.bg(rgb(color::selected())))
                .hover(|this| this.bg(rgb(color::hover())))
                .child(label)
        };
        div()
            .flex()
            .flex_row()
            .gap_1()
            .p_1()
            .mx_2()
            .mt_2()
            .rounded_lg()
            .bg(rgb(color::panel()))
            .child(
                segment("layer-spaces", "Spaces", layer == Layer::Spaces)
                    .when(blocked > 0 && layer == Layer::Files, |this| {
                        this.child(
                            div()
                                .px_1()
                                .rounded_full()
                                .bg(rgb(color::blocked()))
                                .text_color(rgb(color::bg()))
                                .text_xs()
                                .child(blocked.to_string()),
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.layer = Layer::Spaces;
                        this.layouts.layer_pick.clear();
                        cx.notify();
                    })),
            )
            .child(
                segment("layer-files", "Files", layer == Layer::Files).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.model.layer = Layer::Files;
                        this.layouts.layer_pick.clear();
                        cx.notify();
                    },
                )),
            )
    }

    pub(super) fn render_spaces(
        &self,
        options: &crate::layouts::model::SlotOptions,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let multi = self.links.len() > 1;
        if !multi && self.model.snapshot.is_none() {
            return div()
                .p_3()
                .text_color(rgb(color::muted()))
                .child("waiting for the server…")
                .into_any_element();
        }
        // Each machine's header, then its spaces and agents; `None` marks
        // a header. Why the shown machine reads the model's snapshot: it is
        // the one the rest of the window acts on.
        let mut rows: Vec<(usize, Option<SpaceRow>)> = Vec::new();
        let mut with_agents = std::collections::HashSet::new();
        for (machine, link) in self.links.iter().enumerate() {
            if multi {
                rows.push((machine, None));
            }
            let snapshot = if machine == self.active {
                self.model.snapshot.as_ref()
            } else {
                link.snapshot.as_ref()
            };
            if let Some(snapshot) = snapshot {
                with_agents.extend(
                    snapshot
                        .agents
                        .iter()
                        .map(|agent| (machine, agent.workspace_id.clone())),
                );
            }
            if let Some(snapshot) = snapshot.filter(|_| !self.folded_machines.contains(&machine)) {
                let empty = Default::default();
                let folded = self.folded_spaces.get(&machine).unwrap_or(&empty);
                rows.extend(
                    crate::model::without_folded_agents(space_rows(snapshot), folded)
                        .into_iter()
                        .map(|row| (machine, Some(row))),
                );
            }
        }
        let active = self.active;
        // Each space's place among its machine's spaces, from 0, for the
        // numbers and colours a layout asks for.
        let mut places = Vec::with_capacity(rows.len());
        let mut counted: Option<usize> = None;
        let mut next = 0usize;
        for (machine, row) in &rows {
            if counted != Some(*machine) {
                counted = Some(*machine);
                next = 0;
            }
            if matches!(row, Some(SpaceRow::Space { .. })) {
                places.push(Some(next));
                next += 1;
            } else {
                places.push(None);
            }
        }
        div()
            .id("spaces")
            .flex()
            .flex_col()
            .gap_px()
            .px_2()
            .py_2()
            .overflow_y_scroll()
            .child(
                div()
                    .id("new-space")
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(color::muted()))
                    .cursor_pointer()
                    .hover(|this| this.text_color(rgb(color::text())))
                    .child("+ New space")
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            let items = this.new_space_menu();
                            this.open_menu(event.position, items, cx);
                        }),
                    ),
            )
            .children(rows.into_iter().enumerate().map(|(index, (machine, row))| {
                let Some(row) = row else {
                    let link = &self.links[machine];
                    let (state, tone) = match &link.status {
                        links::LinkStatus::Connecting => ("connecting…".to_owned(), color::muted()),
                        links::LinkStatus::Connected => (String::new(), color::done()),
                        links::LinkStatus::Down(reason) => (reason.clone(), color::blocked()),
                    };
                    return div()
                        .id(("machine", index))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .pt_2()
                        .pb_1()
                        .mt_1()
                        .rounded_md()
                        .cursor_pointer()
                        .text_xs()
                        .when(machine == active, |this| this.bg(rgb(color::hover())))
                        .hover(|this| this.bg(rgb(color::hover())))
                        .child(
                            div()
                                .id(("fold-machine", index))
                                .w(px(10.))
                                .text_color(rgb(color::muted()))
                                .child(if self.folded_machines.contains(&machine) {
                                    "▸"
                                } else {
                                    "▾"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.folded_machines.remove(&machine) {
                                        this.folded_machines.insert(machine);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(div().size(px(6.)).rounded_full().bg(rgb(tone)))
                        .child(
                            div()
                                .text_color(rgb(if machine == active {
                                    color::text()
                                } else {
                                    color::muted()
                                }))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(link.label.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(rgb(tone))
                                .child(state),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if matches!(this.links[machine].status, links::LinkStatus::Down(_)) {
                                this.reconnect_now(machine, window, cx);
                            } else {
                                this.switch_machine(machine, cx);
                            }
                        }))
                        .into_any_element();
                };
                let shown = machine == active;
                let place = places.get(index).copied().flatten();
                match row {
                    SpaceRow::View { label } => div()
                        .id(("view", index))
                        .px_2()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(rgb(color::accent()))
                        .child(format!("agent view · {label}"))
                        .into_any_element(),
                    SpaceRow::Space {
                        workspace_id,
                        label,
                        detail,
                        status,
                        focused,
                    } => {
                        let rename_id = workspace_id.clone();
                        let rename_label = label.clone();
                        let close_id = workspace_id.clone();
                        let fold_id = workspace_id.clone();
                        let folded = self
                            .folded_spaces
                            .get(&machine)
                            .is_some_and(|set| set.contains(&workspace_id));
                        let foldable = with_agents.contains(&(machine, workspace_id.clone()));
                        let action = |id: (&'static str, usize), mark: &'static str| {
                            div()
                                .id(id)
                                .px_1()
                                .rounded_sm()
                                .text_xs()
                                .text_color(rgb(color::muted()))
                                .invisible()
                                .group_hover("space-row", |this| this.visible())
                                .hover(|this| {
                                    this.text_color(rgb(color::text()))
                                        .bg(rgb(color::selected()))
                                })
                                .child(mark)
                        };
                        let menu_space = workspace_id.clone();
                        div()
                            .id(("space", index))
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                    if this.switch_machine(machine, cx) {
                                        this.request(
                                            requests::focus_workspace(&menu_space),
                                            Pending::Ignore,
                                        );
                                        let items = this.space_menu();
                                        this.open_menu(event.position, items, cx);
                                    }
                                }),
                            )
                            .group("space-row")
                            .flex()
                            .flex_col()
                            .px_2()
                            .py_1()
                            .mt_1()
                            .rounded_md()
                            .cursor_pointer()
                            .when(focused && shown, |this| this.bg(rgb(color::selected())))
                            .hover(|this| this.bg(rgb(color::hover())))
                            .when_some(
                                place.filter(|_| !options.colors.is_empty()),
                                |this, place| {
                                    this.border_l_2().border_color(rgb(
                                        options.colors[place % options.colors.len()]
                                    ))
                                },
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .when(foldable, |this| {
                                        this.child(
                                            div()
                                                .id(("fold-space", index))
                                                .w(px(10.))
                                                .text_color(rgb(color::muted()))
                                                .child(if folded { "▸" } else { "▾" })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    let set = this
                                                        .folded_spaces
                                                        .entry(machine)
                                                        .or_default();
                                                    if !set.remove(&fold_id) {
                                                        set.insert(fold_id.clone());
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                    })
                                    .child(dot(status))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .overflow_hidden()
                                            .flex_1()
                                            .text_color(rgb(color::text()))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(match place.filter(|_| options.numbers) {
                                                Some(place) => format!("{} {label}", place + 1),
                                                None => label,
                                            }),
                                    )
                                    .when(shown, |this| {
                                        this.child(action(("rename-space", index), "✎").on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.start_prompt(
                                                    Prompt::RenameSpace(
                                                        rename_id.clone(),
                                                        rename_label.clone(),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .child(
                                            action(("close-space", index), "×").on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.close_space(&close_id, cx);
                                                }),
                                            ),
                                        )
                                    }),
                            )
                            .children(detail.map(|detail| {
                                div()
                                    .pl_4()
                                    .text_xs()
                                    .text_color(rgb(color::muted()))
                                    .child(detail)
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model.reveal_terminals();
                                if this.switch_machine(machine, cx) {
                                    this.request(
                                        requests::focus_workspace(&workspace_id),
                                        Pending::Ignore,
                                    );
                                }
                                cx.notify();
                            }))
                            .into_any_element()
                    }
                    SpaceRow::Agent {
                        pane_id,
                        label,
                        tab,
                        status,
                        focused,
                        ..
                    } => div()
                        .id(("agent", index))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .pl_6()
                        .pr_2()
                        .py_0p5()
                        .rounded_md()
                        .cursor_pointer()
                        .text_sm()
                        .when(focused && shown, |this| this.bg(rgb(color::hover())))
                        .hover(|this| this.bg(rgb(color::hover())))
                        .child(dot(status))
                        .child(div().text_color(rgb(color::text())).child(label))
                        .children(tab.map(|tab| {
                            div()
                                .text_color(rgb(color::muted()))
                                .child(format!("· {tab}"))
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.reveal_terminals();
                            if this.switch_machine(machine, cx) {
                                this.request(requests::focus_pane(&pane_id), Pending::Ignore);
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                }
            }))
            .into_any_element()
    }

    /// The shown machine's agent accounts with their 5h and 1w usage. Why
    /// at the top of its place: under the spaces a column gives it its own
    /// height already, and beside the board it lines up with the columns as
    /// in the terminal.
    pub(super) fn render_agent_usage(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let usage = &self.model.snapshot.as_ref()?.agent_usage;
        if usage.is_empty() {
            return None;
        }
        let now = herdr::protocol::usage_now();
        let style = self.settings.usage_style;
        let cell = |window: Option<&herdr::protocol::ClientShellUsageWindow>| {
            let Some(window) = window else {
                return div().w(px(72.));
            };
            let Some(reset) = window.reset_text(style, now) else {
                return div().w(px(72.)).text_color(rgb(color::muted())).child("–");
            };
            let tone = if window.used_percent >= herdr::protocol::USAGE_DANGER_PERCENT {
                color::blocked()
            } else if window.used_percent >= herdr::protocol::USAGE_WARN_PERCENT {
                color::working()
            } else {
                color::text()
            };
            div()
                .w(px(72.))
                .flex()
                .flex_row()
                .gap_1()
                .child(
                    div()
                        .text_color(rgb(tone))
                        .child(window.value_text(style, now)),
                )
                .child(div().text_color(rgb(color::muted())).child(reset))
        };
        let mut block = div()
            .id("agent-usage")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings.usage_style = this.settings.usage_style.next();
                this.save_settings();
                cx.notify();
            }))
            .flex()
            .flex_col()
            .gap_px()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(rgb(color::border()))
            .text_xs();
        let mut previous: Option<&str> = None;
        for account in usage {
            if previous != Some(account.agent.as_str()) {
                block = block.child(
                    div()
                        .text_color(rgb(color::muted()))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(account.agent.clone()),
                );
                previous = Some(account.agent.as_str());
            }
            let mut windows = account.windows.clone();
            windows.sort_by_key(|window| window.minutes);
            let five_hours = windows.iter().find(|window| {
                window.minutes <= herdr::protocol::ClientShellUsageWindow::CLOCK_WINDOW_MINUTES
            });
            let longer = windows.iter().find(|window| {
                window.minutes > herdr::protocol::ClientShellUsageWindow::CLOCK_WINDOW_MINUTES
            });
            block = block.child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .pl_2()
                    .child(
                        div()
                            .w(px(56.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(rgb(color::muted()))
                            .child(account.account_label.clone()),
                    )
                    .child(cell(five_hours))
                    .child(cell(longer)),
            );
        }
        Some(block.into_any_element())
    }

    /// The field naming a terminal tab or a space, over the top of the main
    /// area. Why over it: pushing the terminals down would resize every
    /// pane for a moment's typing.
    pub(super) fn render_label_prompt(&self) -> Option<impl IntoElement> {
        let label = match self.prompt.as_ref()? {
            Prompt::RenameTab(_, current) => format!("Rename tab {current} to"),
            Prompt::RenameSpace(_, current) => format!("Rename space {current} to"),
            Prompt::FindInPane(_) => "Find in the pane".to_owned(),
            Prompt::RenamePane(_, current) if current.is_empty() => "Name the pane".to_owned(),
            Prompt::RenamePane(_, current) => format!("Rename pane {current} to (empty clears it)"),
            _ => return None,
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .bg(rgb(color::panel()))
                .border_b_1()
                .border_color(rgb(color::border()))
                .child(div().text_xs().text_color(rgb(color::muted())).child(label))
                .child(
                    div()
                        .w(px(280.))
                        .child(Input::new(&self.prompt_input).small()),
                ),
        )
    }

    pub(super) fn render_tabs(
        &self,
        options: &crate::layouts::model::SlotOptions,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let main = self.model.main_tab();
        let vertical = options.vertical == Some(true);
        let tab = |id: SharedString, label: String, active: bool, dirty: bool| {
            div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_3()
                .py_1()
                .map(|this| {
                    if vertical {
                        this.rounded_md()
                    } else {
                        this.rounded_t_md()
                    }
                })
                .cursor_pointer()
                .text_sm()
                .text_color(rgb(if active {
                    color::text()
                } else {
                    color::muted()
                }))
                .when(active, |this| this.bg(rgb(color::panel())))
                .hover(|this| this.text_color(rgb(color::text())))
                .child(label)
                .when(dirty, |this| {
                    this.child(div().text_color(rgb(color::working())).child("●"))
                })
        };
        let mut tabs: Vec<AnyElement> = Vec::new();
        if let Some(snapshot) = self.model.snapshot.as_ref() {
            for (index, terminal_tab) in snapshot
                .tabs
                .iter()
                .filter(|t| Some(&t.workspace_id) == snapshot.focused_workspace_id.as_ref())
                .enumerate()
            {
                let id = terminal_tab.tab_id.clone();
                let close_id = terminal_tab.tab_id.clone();
                let label = terminal_tab.label.clone();
                let active = main == MainTab::Terminals && terminal_tab.focused;
                tabs.push(
                    tab(
                        format!("tab-{index}").into(),
                        // Why not when the label is the number: an unnamed
                        // tab is labelled by its number already.
                        if options.numbers && terminal_tab.label != (index + 1).to_string() {
                            format!("{} {}", index + 1, terminal_tab.label)
                        } else if options.numbers {
                            terminal_tab.label.clone()
                        } else {
                            format!("▸ {}", terminal_tab.label)
                        },
                        active,
                        false,
                    )
                    .child(dot(terminal_tab.agent_status))
                    .when(active, |this| {
                        this.child(
                            div()
                                .id(("close-tab", index))
                                .px_1()
                                .text_color(rgb(color::muted()))
                                .hover(|this| this.text_color(rgb(color::text())))
                                .child("×")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.close_terminal_tab(&close_id, cx);
                                })),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                this.start_prompt(
                                    Prompt::RenameTab(id.clone(), label.clone()),
                                    window,
                                    cx,
                                );
                                return;
                            }
                            this.model.main = Some(MainTab::Terminals);
                            this.request(requests::focus_tab(&id), Pending::Ignore);
                            this.terminal.update(cx, |terminal, cx| {
                                terminal.focus_handle(cx).focus(window, cx)
                            });
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                );
            }
        }
        if self.model.snapshot.is_some() {
            tabs.push(
                div()
                    .id("new-tab")
                    .px_2()
                    .py_1()
                    .text_sm()
                    .text_color(rgb(color::muted()))
                    .cursor_pointer()
                    .hover(|this| this.text_color(rgb(color::text())))
                    .child("+")
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(&NewTab, window, cx)))
                    .into_any_element(),
            );
        }
        for (index, document) in self.model.documents.iter().enumerate() {
            let path = document.path.clone();
            let close_path = document.path.clone();
            let menu_tab = crate::model::FileTab::Document(document.path.clone());
            let active = main == MainTab::Document(document.path.clone());
            tabs.push(
                tab(
                    format!("doc-{index}").into(),
                    document.name().to_owned(),
                    active,
                    document.dirty(),
                )
                .when(document.conflict, |this| {
                    this.child(div().text_color(rgb(color::blocked())).child("!"))
                })
                .child(
                    div()
                        .id(("close", index))
                        .px_1()
                        .text_color(rgb(color::muted()))
                        .hover(|this| this.text_color(rgb(color::text())))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_document(&close_path);
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.main = Some(MainTab::Document(path.clone()));
                    cx.notify();
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        let items = this.file_tab_menu(&menu_tab);
                        this.open_menu(event.position, items, cx);
                    }),
                )
                .into_any_element(),
            );
        }
        for (index, path) in self.model.previews.iter().enumerate() {
            let show = path.clone();
            let close = path.clone();
            let menu_tab = crate::model::FileTab::Preview(path.clone());
            tabs.push(
                tab(
                    format!("preview-{index}").into(),
                    format!("◉ {}", path.rsplit('/').next().unwrap_or(path)),
                    main == MainTab::Preview(path.clone()),
                    false,
                )
                .child(
                    div()
                        .id(("close-preview", index))
                        .px_1()
                        .text_color(rgb(color::muted()))
                        .hover(|this| this.text_color(rgb(color::text())))
                        .child("×")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.model.close_preview(&close);
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model.main = Some(MainTab::Preview(show.clone()));
                    cx.notify();
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        let items = this.file_tab_menu(&menu_tab);
                        this.open_menu(event.position, items, cx);
                    }),
                )
                .into_any_element(),
            );
        }
        if self.model.memo_open {
            tabs.push(
                tab(
                    "memo-tab".into(),
                    "Memo".into(),
                    main == MainTab::Memo,
                    false,
                )
                .child(
                    div()
                        .id("close-memo")
                        .px_1()
                        .text_color(rgb(color::muted()))
                        .hover(|this| this.text_color(rgb(color::text())))
                        .child("×")
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.model.close_memo();
                            cx.notify();
                        })),
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_memo(window, cx)))
                .into_any_element(),
            );
        }
        if let MainTab::Diff(path) = &main {
            tabs.push(
                tab(
                    "diff-tab".into(),
                    format!("Δ {}", path.rsplit('/').next().unwrap_or(path)),
                    true,
                    false,
                )
                .into_any_element(),
            );
        }
        if !self.model.search.conditions.query.is_empty() {
            tabs.push(
                tab(
                    "search-tab".into(),
                    format!("⌕ {}", self.model.search.conditions.query),
                    main == MainTab::Search,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model.main = Some(MainTab::Search);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        if vertical {
            // Why no status segments: they read along a bar and a column
            // has no room for them.
            return div()
                .id("tabs-column")
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .size_full()
                .overflow_y_scroll()
                .children(tabs);
        }
        div()
            .id("tabs-row")
            .flex()
            .flex_row()
            .items_end()
            .gap_1()
            .px_2()
            .pt_1()
            .h(px(34.))
            .border_b_1()
            .border_color(rgb(color::border()))
            .bg(layout_view::fill(color::bg(), self.see_through()))
            .children(tabs)
            .child(div().flex_1())
            .children(self.render_tab_status())
    }

    /// The server's status segments at the right of the tab bar.
    fn render_tab_status(&self) -> Option<impl IntoElement> {
        let snapshot = self.model.snapshot.as_ref()?;
        if snapshot.tab_bar_right.is_empty() {
            return None;
        }
        let separator = snapshot.tab_bar_right_separator.clone();
        let count = snapshot.tab_bar_right.len();
        Some(
            div()
                .flex()
                .flex_row()
                .items_center()
                .pb_1()
                .px_2()
                .text_xs()
                .whitespace_nowrap()
                .children(snapshot.tab_bar_right.iter().enumerate().flat_map(
                    |(index, segment)| {
                        let text = div()
                            .text_color(rgb(if segment.accent {
                                color::accent()
                            } else {
                                color::muted()
                            }))
                            .child(segment.text.clone());
                        let gap = (index + 1 < count).then(|| {
                            div()
                                .text_color(rgb(color::border()))
                                .child(separator.clone())
                        });
                        std::iter::once(text).chain(gap)
                    },
                )),
        )
    }

    /// The window's top edge drawn in the window's own colours instead of
    /// the desktop's frame. Why the rail's colour: the bar then reads as
    /// one piece with the sidebar under it.
    pub(super) fn render_title_bar(&self) -> impl IntoElement {
        gpui_component::TitleBar::new()
            .bg(layout_view::fill(color::rail(), self.see_through()))
            .border_color(rgb(color::border()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(color::muted()))
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .overflow_hidden()
                    .child(self.window_title.clone()),
            )
    }

    pub(super) fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.link().connection.is_some();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(24.))
            .text_xs()
            .text_color(rgb(color::muted()))
            .bg(layout_view::fill(color::rail(), self.see_through()))
            .border_t_1()
            .border_color(rgb(color::border()))
            .child(
                div()
                    .id("main-menu")
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_color(rgb(color::text()))
                    .hover(|this| this.bg(rgb(color::hover())))
                    .child("≡")
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            let mut at = event.position;
                            at.y -= px(260.);
                            let items = this.global_menu();
                            this.open_menu(at, items, cx);
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(6.)).rounded_full().bg(rgb(if connected {
                        color::done()
                    } else {
                        color::blocked()
                    })))
                    .child({
                        let link = self.link();
                        if link.label.ends_with(&link.session) {
                            link.label.clone()
                        } else {
                            format!("{} · {}", link.label, link.session)
                        }
                    }),
            )
            .when(self.prefix_armed, |this| {
                this.child(div().text_color(rgb(color::accent())).child("prefix"))
            })
            .children(
                self.vim_status()
                    .map(|mode| div().text_color(rgb(color::accent())).child(mode)),
            )
            .children(self.server_update_badge(cx))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .child(self.model.status.clone()),
            )
            .child("Ctrl+Shift+P commands · Ctrl+Shift+E files · Ctrl+Shift+F search · Ctrl+S save")
    }
}

impl HerdrApp {
    /// The note that the shown machine's herdr has a newer release; a
    /// click offers to update it.
    fn server_update_badge(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let link = self.link();
        let release = link
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.update_available.clone());
        let note = overlay::server_update_note(release.as_deref(), link.incompatible)?;
        let reason = match &release {
            Some(version) if !link.incompatible => format!(
                "herdr {version} is released. The update hands the running panes to the new server."
            ),
            _ => format!(
                "The herdr on {} does not match this window. Update it to connect.",
                link.label
            ),
        };
        let machine = self.active;
        Some(
            div()
                .id("server-update")
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(color::working()))
                .hover(|this| this.bg(rgb(color::hover())))
                .child(note)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.offer_server_update(machine, reason.clone(), true);
                    cx.notify();
                })),
        )
    }
}

impl Render for HerdrApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Why here: a card, palette or field that held the keys can go away
        // in many ways, and its handle keeps the focus with nothing drawn
        // for it, so no key would reach the window.
        let orphaned = (self.picker.is_none() && self.picker_focus.is_focused(window))
            || (self.palette.is_none()
                && self
                    .palette_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window))
            || (self.prompt.is_none()
                && self
                    .prompt_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window))
            || (!matches!(self.picker, Some(pickers::Picker::Worktrees(_)))
                && self.card_input.read(cx).focus_handle(cx).is_focused(window))
            || (!matches!(self.picker, Some(pickers::Picker::Settings))
                && [
                    &self.font_input,
                    &self.font_size_input,
                    &self.fallback_input,
                ]
                .iter()
                .any(|input| input.read(cx).focus_handle(cx).is_focused(window)))
            || window.focused(cx).is_none();
        self.normalize_font_size_field(window, cx);
        if std::mem::take(&mut self.clear_card_input) {
            self.card_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        // Why the hidden terminal counts as orphaned under a full-page
        // document: keys sent to it would type into a pane out of sight.
        let covered = self.model.covers_terminals();
        let terminal_focus = self.terminal.read(cx).focus_handle(cx);
        if orphaned || (covered && terminal_focus.is_focused(window)) {
            let editor = match self.model.main_tab() {
                MainTab::Document(path) => self.editors.get(&path).cloned(),
                MainTab::Memo => Some(self.memo_editor.clone()),
                _ => None,
            };
            match (covered, editor) {
                (true, Some(editor)) => editor.update(cx, |editor, cx| editor.focus(window, cx)),
                (true, None) => window.focus(&self.focus, cx),
                (false, _) => window.focus(&terminal_focus, cx),
            }
        }
        // Why every frame: tabs close from several places, and a cached
        // preview holds its whole source.
        let previews = &self.model.previews;
        self.preview_texts.retain(|open, _| previews.contains(open));
        if let MainTab::Preview(path) = self.model.main_tab() {
            self.sync_preview(&path, window, cx);
        }
        let side = match self.model.main_tab() {
            MainTab::Terminals => None,
            MainTab::Document(path) => Some(self.render_document(&path, cx)),
            MainTab::Search => Some(self.render_search(cx)),
            MainTab::Diff(path) => Some(self.render_diff(&path, cx)),
            MainTab::Preview(path) => Some(self.render_preview(&path, cx)),
            MainTab::Memo => Some(self.render_memo(cx)),
        };
        // Why the terminals stay on screen beside search results and a
        // diff: those are checked against the agent that made the changes.
        let bell = self.settings.bell_tint
            && self
                .bell_until
                .is_some_and(|until| until > std::time::Instant::now());
        let terminal = div()
            .size_full()
            .relative()
            .child(self.terminal.clone())
            .when(bell, |this| {
                let mut tint = rgb(color::working());
                tint.a = 0.18;
                this.child(div().absolute().top_0().left_0().size_full().bg(tint))
            });
        let main = match side {
            None => terminal.into_any_element(),
            Some(side) if covered => side,
            Some(side) => h_resizable("document-split")
                .child(
                    resizable_panel()
                        .size_range(px(240.)..px(4000.))
                        .child(side),
                )
                .child(
                    resizable_panel()
                        .size(px(520.))
                        .size_range(px(240.)..px(4000.))
                        .child(terminal),
                )
                .into_any_element(),
        };
        let main = div()
            .relative()
            .size_full()
            .child(main)
            .children(self.render_label_prompt())
            .into_any_element();
        div()
            .id("herdr")
            .track_focus(&self.focus)
            .key_context("Herdr")
            .capture_key_down(cx.listener(Self::custom_key))
            .capture_key_down(cx.listener(Self::layout_key))
            .on_action(cx.listener(Self::toggle_layer))
            .on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::toggle_diff))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::split_right))
            .on_action(cx.listener(Self::split_down))
            .on_action(cx.listener(Self::close_pane))
            .on_action(cx.listener(Self::new_space))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::toggle_zoom))
            .on_action(cx.listener(Self::open_help))
            .on_action(cx.listener(|this, _: &NextLayout, window, cx| {
                this.run_command(crate::model::PaletteCommand::NextLayout, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenGoTo, window, cx| {
                this.open_go_to(cx);
                this.picker_focus.focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusLeft, _, cx| {
                this.focus_toward(requests::Direction::Left, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusRight, _, cx| {
                this.focus_toward(requests::Direction::Right, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusUp, _, cx| {
                this.focus_toward(requests::Direction::Up, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusDown, _, cx| {
                this.focus_toward(requests::Direction::Down, cx)
            }))
            .on_action(cx.listener(|this, _: &GrowLeft, _, cx| {
                this.grow_toward(requests::Direction::Left, cx)
            }))
            .on_action(cx.listener(|this, _: &GrowRight, _, cx| {
                this.grow_toward(requests::Direction::Right, cx)
            }))
            .on_action(
                cx.listener(|this, _: &GrowUp, _, cx| {
                    this.grow_toward(requests::Direction::Up, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &GrowDown, _, cx| {
                this.grow_toward(requests::Direction::Down, cx)
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(layout_view::fill(color::bg(), self.window_see_through()))
            .text_color(rgb(color::text()))
            .child({
                self.layouts.scale = window.scale_factor();
                self.apply_window_backdrop(window);
                // Why here: a layout change closes its overlays without a
                // window at hand, and the keys must go back all the same.
                if self.layouts.overlays_open.is_empty() {
                    if let Some(before) = self.focus_before_overlay.take() {
                        window.focus(&before, cx);
                    }
                }
                // Why the rem and not the text size: the window's parts set
                // their own text sizes in rems, and spacing follows them. The
                // root resets it from the theme each frame, and terminals size
                // their text in pixels of their own.
                if let Some(size) = self.layouts.shown.fonts.size {
                    window.set_rem_size(px(size));
                }
                self.render_layout(main, cx)
            })
            .children(self.render_toasts(cx))
            .children(self.render_overlay(cx))
            .children(self.render_picker(cx))
            .children(self.render_palette(cx))
            .children(self.render_menu(window, cx))
    }
}
