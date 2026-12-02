//! The terminal's font in the settings card: the fields, the installed
//! families offered while one is typed, and checking a family before the
//! terminal draws with it.

use super::*;

use crate::fonts::Field;

/// Installed families shown under a field while a name is typed in it.
pub(super) struct FontSuggestions {
    pub field: Field,
    pub names: Vec<String>,
}

/// How many names show under a field at once.
const SUGGESTIONS: usize = 8;

/// The widths of `i` and `M` in `family`.
fn advances(text_system: &gpui::TextSystem, family: &str) -> Option<(f32, f32)> {
    let id = text_system.resolve_font(&gpui::font(family.to_owned()));
    let width = |ch| {
        text_system
            .advance(id, px(crate::fonts::DEFAULT_SIZE), ch)
            .ok()
            .map(|size| f32::from(size.width))
    };
    width('i').zip(width('M'))
}

/// The first family of `request` the platform has and draws monospaced,
/// with what was wrong with those passed over. Why checked: the platform
/// swaps a family it cannot find for a proportional one without a word,
/// and the grid then spreads wide characters and squeezes narrow ones.
pub(super) fn usable_font(
    request: crate::fonts::FontRequest,
    installed: &[String],
    text_system: &gpui::TextSystem,
) -> (crate::fonts::FontChoice, Option<String>) {
    let request = crate::fonts::FontRequest {
        fallbacks: crate::fonts::installed_names(&request.fallbacks, installed),
        ..request
    };
    crate::fonts::pick(request, installed, |family| {
        crate::fonts::check(family, installed, |found| advances(text_system, found))
    })
}

impl HerdrApp {
    fn installed_fonts(&mut self, cx: &App) -> Vec<String> {
        self.font_names
            .get_or_insert_with(|| cx.text_system().all_font_names())
            .clone()
    }

    fn font_input_of(&self, field: Field) -> &Entity<InputState> {
        match field {
            Field::Families => &self.font_input,
            Field::Size => &self.font_size_input,
            Field::Fallbacks => &self.fallback_input,
        }
    }

    /// Lists the installed families matching the name being typed in
    /// `field`; the terminal's own field lists only monospaced ones.
    pub(super) fn refresh_font_suggestions(&mut self, field: Field, cx: &mut Context<Self>) {
        if field == Field::Size {
            return;
        }
        let text = self.font_input_of(field).read(cx).value().to_string();
        let installed = self.installed_fonts(cx);
        let text_system = cx.text_system().clone();
        let monospace = &mut self.monospace_fonts;
        let names = crate::fonts::suggest(&text, &installed, SUGGESTIONS, |name| {
            field == Field::Fallbacks
                || *monospace.entry(name.to_owned()).or_insert_with(|| {
                    advances(&text_system, name).is_some_and(crate::fonts::monospaced)
                })
        });
        self.font_suggestions = (!names.is_empty()).then_some(FontSuggestions { field, names });
        cx.notify();
    }

    fn choose_font_suggestion(
        &mut self,
        field: Field,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.font_input_of(field).clone();
        input.update(cx, |input, cx| {
            let text = crate::fonts::complete(&input.value(), name);
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        self.font_suggestions = None;
        self.apply_font_inputs(Some(field), cx);
    }

    /// Writes the size kept into its field, after an apply.
    pub(super) fn normalize_font_size_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.normalize_font_size) {
            return;
        }
        let text = crate::fonts::size_text(self.settings.font_size);
        self.font_size_input.update(cx, |input, cx| {
            if input.value() != text {
                input.set_value(text, window, cx);
            }
        });
    }

    /// Saves the font fields of the settings and redraws the terminal
    /// with them. `entered` is the field committed with `Enter` or a
    /// picked name, if any.
    pub(super) fn apply_font_inputs(&mut self, entered: Option<Field>, cx: &mut Context<Self>) {
        self.font_suggestions = None;
        let families = self.font_input.read(cx).value().to_string();
        let size = self.font_size_input.read(cx).value().to_string();
        let fallbacks = self.fallback_input.read(cx).value().to_string();
        let fields = crate::fonts::FontFields {
            families: &families,
            size: &size,
            fallbacks: &fallbacks,
            entered,
        };
        // Why on the next frame: the field shows the size kept, a clamped
        // or refused one included, and writing it needs the window.
        self.normalize_font_size = true;
        if !crate::fonts::apply_fields(&fields, &mut self.settings, &mut self.font_overrides) {
            cx.notify();
            return;
        }
        self.save_settings();
        let installed = self.installed_fonts(cx);
        let request = crate::fonts::choose(&self.font_overrides, &self.settings);
        let (choice, problem) = usable_font(request, &installed, cx.text_system());
        if let Some(problem) = problem {
            self.tell_font_problem(problem, &choice.family);
        }
        self.terminal
            .update(cx, |terminal, cx| terminal.set_font(&choice, cx));
        cx.notify();
    }

    /// Tells in a notification what was wrong with the fonts passed over;
    /// the status line names only the font used, so it stays one line.
    pub(super) fn tell_font_problem(&mut self, message: String, used: &str) {
        self.model.status = format!("font: using {used}");
        self.toasts.push(crate::model::Toast {
            title: "Font".into(),
            body: Some(message),
            machine: self.active,
            pane_id: None,
            editor_path: None,
            at: std::time::Instant::now(),
        });
    }

    /// The names offered under `field`, if it is the one being typed in.
    pub(super) fn render_font_suggestions(
        &self,
        field: Field,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let suggestions = self.font_suggestions.as_ref()?;
        if suggestions.field != field {
            return None;
        }
        Some(
            div()
                .ml(px(168.))
                .flex()
                .flex_col()
                .rounded_md()
                .border_1()
                .border_color(rgb(color::border()))
                .children(suggestions.names.iter().enumerate().map(|(index, name)| {
                    let chosen = name.clone();
                    div()
                        .id(("font-suggestion", index))
                        .px_2()
                        .py_0p5()
                        .text_sm()
                        .cursor_pointer()
                        .hover(|this| this.bg(rgb(color::hover())))
                        .child(name.clone())
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.choose_font_suggestion(field, &chosen, window, cx);
                                cx.stop_propagation();
                            }),
                        )
                }))
                .into_any_element(),
        )
    }
}
