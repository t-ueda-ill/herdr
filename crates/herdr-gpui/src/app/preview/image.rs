//! Images, from the bytes the window read for them.
use super::*;

impl HerdrApp {
    pub(super) fn render_image_preview(&self, path: &str) -> AnyElement {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        match (self.images.get(path), self.image_errors.get(path)) {
            (Some(image), _) => div()
                .id("image-view")
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p_4()
                .overflow_hidden()
                .child(gpui::img(image.clone()).max_w_full().max_h_full())
                .into_any_element(),
            (None, Some(error)) => div()
                .p_4()
                .text_color(rgb(color::blocked()))
                .child(format!("{name} cannot be shown: {error}"))
                .into_any_element(),
            (None, None) => div()
                .p_4()
                .text_color(rgb(color::muted()))
                .child("loading image…")
                .into_any_element(),
        }
    }
}
