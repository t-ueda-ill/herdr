//! Content search and the replacement of its matches.

use super::*;
use herdr::api::search::SearchConditions;

impl HerdrApp {
    /// Reads every file the search matched, to show what replacing its
    /// matches changes before anything is written.
    pub(super) fn preview_replace(&mut self, cx: &mut Context<Self>) {
        let paths = match self.model.search.replace_paths() {
            Ok(paths) => paths,
            Err(error) => {
                self.model.status = error;
                return;
            }
        };
        let generation = self.model.search.generation;
        self.model.replace = Some(crate::model::ReplacePlan {
            replacement: self.replace_input.read(cx).value().to_string(),
            waiting: paths.iter().cloned().collect(),
            generation,
            ..Default::default()
        });
        for path in paths {
            self.request(
                Method::FileRead(FileReadParams {
                    path,
                    revision: None,
                }),
                Pending::ReplaceRead(generation),
            );
        }
    }

    pub(super) fn apply_replace_read(&mut self, generation: u64, result: ResponseResult) {
        let Some((path, Some(text), revision)) = requests::document(result) else {
            return;
        };
        let Some(plan) = self
            .model
            .replace
            .as_mut()
            .filter(|plan| plan.generation == generation)
        else {
            return;
        };
        plan.waiting.remove(&path);
        match self
            .model
            .search
            .plan_file(&plan.replacement, &path, &revision, &text)
        {
            Ok(Some(file)) => plan.files.push(file),
            Ok(None) => {}
            Err(error) => plan.error = Some(error),
        }
    }

    /// Writes the previewed replacement in one `files.replace`, which
    /// refuses each file changed since it was read.
    pub(super) fn apply_replace(&mut self) {
        let Some(plan) = self.model.replace.take() else {
            return;
        };
        if !plan.ready() || plan.files.is_empty() {
            self.model.status = "nothing to replace".into();
            return;
        }
        let (originals, changes) = plan
            .files
            .into_iter()
            .map(|file| (file.before, file.after))
            .unzip();
        self.request(
            Method::FilesReplace(FilesReplaceParams { changes }),
            Pending::ReplaceApply { originals },
        );
    }

    pub(super) fn undo_replace(&mut self) {
        let changes = std::mem::take(&mut self.model.replace_undo);
        if changes.is_empty() {
            return;
        }
        self.request(
            Method::FilesReplace(FilesReplaceParams { changes }),
            Pending::ReplaceApply {
                originals: Vec::new(),
            },
        );
    }

    /// Stops a search still running. Why: closing its tab or leaving its
    /// machine starts no newer search to supersede it, and a search of a
    /// large tree would otherwise run on to the end. Why past the queue:
    /// the search itself holds the lane until it ends.
    pub(super) fn cancel_search(&mut self) {
        if self.model.search.searching && self.supports("files.cancel") {
            // Why a newer generation: the server stops a search once the
            // latest generation under its key differs from its own, and the
            // late answer of the old one is then dropped here too.
            self.model.search.generation += 1;
            let generation = self.model.search.generation;
            self.send_past_queue(
                self.active,
                format!("files-cancel:{generation}"),
                requests::cancel_search(generation),
            );
        }
        self.model.search.searching = false;
    }

    /// The conditions the inputs and switches describe now.
    fn search_conditions(&self, cx: &App) -> SearchConditions {
        SearchConditions {
            query: self.search_input.read(cx).value().to_string(),
            include: self.include_input.read(cx).value().to_string(),
            exclude: self.exclude_input.read(cx).value().to_string(),
            ..self.model.search_switches.clone()
        }
    }

    /// Fills the search fields and switches with `conditions`.
    fn show_conditions(
        &mut self,
        conditions: &SearchConditions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (input, value) in [
            (&self.search_input, &conditions.query),
            (&self.include_input, &conditions.include),
            (&self.exclude_input, &conditions.exclude),
        ] {
            input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
        }
        self.model.search_switches = SearchConditions {
            query: String::new(),
            include: String::new(),
            exclude: String::new(),
            ..conditions.clone()
        };
    }

    /// Up and Down in the search fields step through the recent searches.
    pub(super) fn search_fields_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let older = match event.keystroke.key.as_str() {
            "up" => true,
            "down" => false,
            _ => return,
        };
        if event.keystroke.modifiers.modified() {
            return;
        }
        let memory = &self.settings.search_memory;
        let next = memory.step_recent(self.recent_search, older);
        let conditions = next.and_then(|index| memory.recent.get(index).cloned());
        self.recent_search = next;
        // Why the fields stay when stepping past the newest: what was typed
        // before stepping is not kept, and clearing it would lose the last
        // search shown.
        if let Some(conditions) = conditions {
            self.show_conditions(&conditions, window, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn save_search(&mut self, name: &str, cx: &mut Context<Self>) {
        let conditions = self.search_conditions(cx);
        if conditions.query.trim().is_empty() {
            self.model.status = "type a search before saving it".into();
        } else if self.settings.search_memory.save(name, &conditions) {
            self.model.status = format!("saved search \"{}\"", name.trim());
            self.save_settings();
        }
    }

    fn run_saved_search(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conditions) = self.settings.search_memory.named(name).cloned() else {
            return;
        };
        self.saved_searches_open = false;
        self.show_conditions(&conditions, window, cx);
        if self.run_search(cx) {
            self.remember_search();
        }
    }

    /// Puts the search just run first among the recent ones. Why only after
    /// Enter or a saved search: a switch flipped or a replacement applied
    /// searches again too, and would fill the list with one search.
    pub(super) fn remember_search(&mut self) {
        self.recent_search = None;
        let conditions = self.model.search.conditions.clone();
        if !conditions.query.trim().is_empty() {
            self.settings.search_memory.remember(&conditions);
            self.save_settings();
        }
    }

    /// The saved searches under the search fields while their list is open.
    fn render_saved_searches(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.saved_searches_open {
            return None;
        }
        let saved = &self.settings.search_memory.saved;
        // Why bounded and scrolled: the files panel clips what overflows,
        // and a long list would push the tree and the rest out of reach.
        Some(
            div()
                .id("saved-searches")
                .flex()
                .flex_col()
                .max_h(px(160.))
                .overflow_y_scroll()
                .rounded_md()
                .border_1()
                .border_color(rgb(color::border()))
                .when(saved.is_empty(), |this| {
                    this.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_xs()
                            .text_color(rgb(color::muted()))
                            .child("no saved searches yet"),
                    )
                })
                .children(saved.iter().enumerate().map(|(index, kept)| {
                    let run = kept.name.clone();
                    let forget = kept.name.clone();
                    div()
                        .id(("saved-search", index))
                        .flex()
                        .flex_row()
                        .items_center()
                        .px_2()
                        .py_0p5()
                        .text_xs()
                        .cursor_pointer()
                        .hover(|this| this.bg(rgb(color::hover())))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(rgb(color::text()))
                                .child(kept.name.clone()),
                        )
                        .child(
                            div()
                                .id(("saved-search-forget", index))
                                .px_1()
                                .text_color(rgb(color::muted()))
                                .hover(|this| this.text_color(rgb(color::text())))
                                .tooltip(|window, cx| {
                                    gpui_component::tooltip::Tooltip::new("Forget")
                                        .build(window, cx)
                                })
                                .child("×")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.settings.search_memory.forget(&forget);
                                    this.save_settings();
                                    cx.notify();
                                })),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_saved_search(&run, window, cx);
                            cx.notify();
                        }))
                })),
        )
    }

    /// Flips one switch, and searches again when a search is shown. Why
    /// again: the matches shown were found the other way, so a replacement
    /// of them would no longer follow what the switches say.
    pub(super) fn flip_search_switch(
        &mut self,
        flip: fn(&mut SearchConditions),
        cx: &mut Context<Self>,
    ) {
        flip(&mut self.model.search_switches);
        if !self.model.search.conditions.query.is_empty() {
            self.run_search(cx);
        }
        cx.notify();
    }

    /// Runs the search the fields describe; `false` when none starts.
    pub(super) fn run_search(&mut self, cx: &mut Context<Self>) -> bool {
        let conditions = self.search_conditions(cx);
        let Some(root) = self.model.files.root.clone() else {
            return false;
        };
        if conditions.query.trim().is_empty() || current_space_off_host(&self.model) {
            return false;
        }
        let superseding = self.model.search.searching;
        self.model.search.generation += 1;
        let generation = self.model.search.generation;
        if superseding && self.supports("files.cancel") {
            // Why past the queue: the new search would wait behind the old
            // one, which runs on until it sees a newer generation.
            self.send_past_queue(
                self.active,
                format!("files-cancel:{generation}"),
                requests::cancel_search(generation),
            );
        }
        let method = requests::search(&root, &conditions, generation);
        self.model.search.conditions = conditions;
        self.model.search.searching = true;
        self.model.search.matches.clear();
        self.model.search.omitted.clear();
        self.model.main = Some(MainTab::Search);
        self.request(method, Pending::Search(generation));
        cx.notify();
        true
    }

    /// The search input with its switches, and the path filters below it.
    pub(super) fn render_search_fields(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let switches = &self.model.search_switches;
        let switch = |id: &'static str,
                      label: &'static str,
                      name: &'static str,
                      on: bool,
                      flip: fn(&mut SearchConditions)| {
            switch_button(id, label, name, on)
                .on_click(cx.listener(move |this, _, _, cx| this.flip_search_switch(flip, cx)))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .capture_key_down(cx.listener(Self::search_fields_key))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_0p5()
                    .child(div().flex_1().child(Input::new(&self.search_input).small()))
                    .child(switch(
                        "search-case",
                        "Aa",
                        "Match case",
                        switches.case_sensitive,
                        |s| s.case_sensitive = !s.case_sensitive,
                    ))
                    .child(switch(
                        "search-word",
                        "ab",
                        "Whole word",
                        switches.whole_word,
                        |s| s.whole_word = !s.whole_word,
                    ))
                    .child(switch(
                        "search-regex",
                        ".*",
                        "Regular expression",
                        switches.regex,
                        |s| s.regex = !s.regex,
                    ))
                    .child(switch(
                        "search-ignored",
                        "ign",
                        "Search ignored files",
                        switches.include_ignored,
                        |s| s.include_ignored = !s.include_ignored,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.include_input).small()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.exclude_input).small()),
                    )
                    .child(
                        switch_button("search-save", "☆", "Save search as…", false).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.start_prompt(Prompt::SaveSearch, window, cx)
                            }),
                        ),
                    )
                    .child(
                        switch_button(
                            "search-saved",
                            "▾",
                            "Saved searches",
                            self.saved_searches_open,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.saved_searches_open = !this.saved_searches_open;
                            cx.notify();
                        })),
                    ),
            )
            .children(self.render_saved_searches(cx))
    }

    /// The replace row above the matches, and the preview of a prepared
    /// replacement.
    pub(super) fn render_replace(&self, root: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .px_2()
                .py_0p5()
                .rounded_md()
                .text_xs()
                .text_color(rgb(color::muted()))
                .cursor_pointer()
                .hover(|this| this.bg(rgb(color::hover())).text_color(rgb(color::text())))
                .child(label)
        };
        let shown = |path: &str| {
            path.strip_prefix(root)
                .unwrap_or(path)
                .trim_start_matches('/')
                .to_owned()
        };
        let plan = self
            .model
            .replace
            .as_ref()
            .filter(|plan| plan.generation == self.model.search.generation);
        let row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .child(
                div()
                    .w(px(260.))
                    .child(Input::new(&self.replace_input).small()),
            )
            .child(
                button("replace-preview", "Preview").on_click(cx.listener(|this, _, _, cx| {
                    this.preview_replace(cx);
                    cx.notify();
                })),
            )
            .when(!self.model.replace_undo.is_empty(), |this| {
                this.child(button("replace-undo", "Undo replace").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.undo_replace();
                        cx.notify();
                    },
                )))
            });
        let preview = plan.map(|plan| {
            let lines: usize = plan.files.iter().map(|file| file.lines.len()).sum();
            let summary = if let Some(error) = &plan.error {
                error.clone()
            } else if !plan.waiting.is_empty() {
                format!("reading {} files…", plan.waiting.len())
            } else {
                format!("{} lines in {} files change", lines, plan.files.len())
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(color::border()))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(if plan.error.is_some() {
                                    color::blocked()
                                } else {
                                    color::text()
                                }))
                                .child(summary),
                        )
                        .when(plan.ready() && !plan.files.is_empty(), |this| {
                            this.child(button("replace-apply", "Apply").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.apply_replace();
                                    cx.notify();
                                },
                            )))
                        })
                        .child(button("replace-cancel", "Cancel").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.model.replace = None;
                                cx.notify();
                            },
                        ))),
                )
                .children(plan.files.iter().take(SHOWN_MATCHES).map(|file| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(color::accent()))
                                .child(shown(&file.after.path)),
                        )
                        .children(file.lines.iter().take(3).flat_map(|(line, old, new)| {
                            let side = |mark: &str, text: &Option<String>, tone: u32| {
                                text.as_ref().map(|text| {
                                    div()
                                        .text_xs()
                                        .text_color(rgb(tone))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(format!("{mark}{line} {}", text.trim()))
                                })
                            };
                            side("-", old, color::blocked()).into_iter().chain(side(
                                "+",
                                new,
                                color::done(),
                            ))
                        }))
                }))
        });
        div().flex().flex_col().gap_1().child(row).children(preview)
    }

    pub(super) fn render_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let search = &self.model.search;
        let root = self.model.files.root.clone().unwrap_or_default();
        let replace = self.render_replace(&root, cx);
        div()
            .id("search-results")
            .flex()
            .flex_col()
            .size_full()
            .p_3()
            .gap_1()
            .bg(rgb(color::panel()))
            .overflow_y_scroll()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(color::muted()))
                    .child(if search.searching {
                        "searching…".to_owned()
                    } else {
                        format!(
                            "{} matches{}{}{}",
                            search.matches.len(),
                            if search.omitted.is_empty() {
                                String::new()
                            } else {
                                format!(", {} left out", search.omitted.len())
                            },
                            if search.truncated { " (truncated)" } else { "" },
                            if search.matches.len() > SHOWN_MATCHES {
                                format!(", first {SHOWN_MATCHES} shown")
                            } else {
                                String::new()
                            }
                        )
                    }),
            )
            .child(replace)
            .children(search.matches.iter().take(SHOWN_MATCHES).enumerate().map(
                |(index, found)| {
                    let path = found.path.clone();
                    let editor_path = found.path.clone();
                    let line = found.line;
                    let shown = found
                        .path
                        .strip_prefix(&root)
                        .unwrap_or(&found.path)
                        .trim_start_matches('/')
                        .to_owned();
                    let omitted = search.omitted.contains(&index);
                    let (before, after) = found
                        .context
                        .as_ref()
                        .map(|context| (context.before.clone(), context.after.clone()))
                        .unwrap_or_default();
                    let context_line = |number: usize, text: String| {
                        div()
                            .text_xs()
                            .text_color(rgb(color::muted()))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .child(format!("{number}  {text}"))
                    };
                    let first_before = found.line.saturating_sub(before.len());
                    div()
                        .id(("match", index))
                        .flex()
                        .flex_col()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|this| this.bg(rgb(color::hover())))
                        .when(omitted, |this| this.opacity(0.5))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(
                                    div()
                                        .id(("match-keep", index))
                                        .text_xs()
                                        .text_color(rgb(color::muted()))
                                        .hover(|this| this.text_color(rgb(color::text())))
                                        .tooltip(|window, cx| {
                                            gpui_component::tooltip::Tooltip::new(
                                                "Replace this match",
                                            )
                                            .build(window, cx)
                                        })
                                        .child(if omitted { "☐" } else { "☑" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.model.toggle_match(index);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(color::accent()))
                                        .child(format!("{shown}:{}", found.line)),
                                )
                                .child(
                                    div()
                                        .id(("match-editor", index))
                                        .text_xs()
                                        .text_color(rgb(color::muted()))
                                        .hover(|this| this.text_color(rgb(color::text())))
                                        .child("↗ editor")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.open_in_editor(&editor_path, Some(line), cx);
                                        })),
                                ),
                        )
                        .children(
                            before
                                .into_iter()
                                .enumerate()
                                .map(|(offset, text)| context_line(first_before + offset, text)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(color::text()))
                                .child(found.text.trim().to_owned()),
                        )
                        .children(
                            after
                                .into_iter()
                                .enumerate()
                                .map(|(offset, text)| context_line(found.line + 1 + offset, text)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_by_rules(path.clone(), Some(line), window, cx)
                        }))
                },
            ))
            .into_any_element()
    }
}

/// A small text button beside the search fields, lit while `on`.
fn switch_button(
    id: &'static str,
    label: &'static str,
    name: &'static str,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_1()
        .rounded_md()
        .text_xs()
        .cursor_pointer()
        .when(on, |this| {
            this.bg(rgb(color::selected()))
                .text_color(rgb(color::text()))
        })
        .when(!on, |this| this.text_color(rgb(color::muted())))
        .hover(|this| this.bg(rgb(color::hover())).text_color(rgb(color::text())))
        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(name).build(window, cx))
        .child(label)
}
