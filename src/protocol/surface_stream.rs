//! Whole pane surfaces out of the optional surface encodings, for clients
//! that redraw a full frame each time. Why negotiate the encodings at all:
//! the TUI always does, so servers send their updates that way, and a
//! client declining them may see the first frames only.

use super::{PaneSurfaceFrame, PaneSurfacePatch, PaneSurfacePatchRow, ServerMessage};

/// What one server message means for the surface.
#[derive(Debug)]
pub enum SurfaceEvent {
    /// The surface as it now is.
    Surface(Box<PaneSurfaceFrame>),
    /// A message that is not about the surface, unchanged.
    Message(Box<ServerMessage>),
    /// The update does not fit the surface held; ask for a whole one.
    Resync(String),
}

/// Decodes reused, delta and scroll surfaces and applies patches, keeping
/// the last whole surface.
pub struct SurfaceStream {
    decoder: super::surface_reuse::Decoder,
    last: Option<PaneSurfaceFrame>,
}

impl Default for SurfaceStream {
    fn default() -> Self {
        Self {
            decoder: super::surface_reuse::Decoder::new(true, true),
            last: None,
        }
    }
}

fn apply_row(row: &PaneSurfacePatchRow, surface: &mut PaneSurfaceFrame) -> bool {
    let frame = &mut surface.frame;
    let len = row.cells.len().min(u16::MAX as usize) as u16;
    if row.y >= frame.height || row.x.saturating_add(len) > frame.width {
        return false;
    }
    let start = usize::from(row.y) * usize::from(frame.width) + usize::from(row.x);
    let end = start + row.cells.len();
    let Some(cells) = frame.cells.get_mut(start..end) else {
        return false;
    };
    cells.clone_from_slice(&row.cells);
    true
}

fn apply_patch(surface: &mut PaneSurfaceFrame, patch: &PaneSurfacePatch) -> bool {
    if surface.boot_id != patch.boot_id || surface.surface_revision != patch.base_surface_revision {
        return false;
    }
    let mut next = surface.clone();
    if !patch.rows.iter().all(|row| apply_row(row, &mut next)) {
        return false;
    }
    for updated in &patch.panes {
        let Some(existing) = next
            .panes
            .iter_mut()
            .find(|pane| pane.pane_id == updated.pane_id)
        else {
            return false;
        };
        *existing = updated.clone();
    }
    next.frame.cursor = patch.cursor.clone();
    next.projection_revision = patch.projection_revision;
    next.surface_revision = patch.surface_revision;
    *surface = next;
    true
}

impl SurfaceStream {
    /// The encodings a client using this stream accepts: reuse, delta and
    /// scroll, in the hello's field order.
    pub const ENCODINGS: (bool, bool, bool) = (true, true, true);

    pub fn accept(&mut self, message: ServerMessage) -> SurfaceEvent {
        match self.decoder.decode(message) {
            Err(error) => {
                self.last = None;
                SurfaceEvent::Resync(error)
            }
            Ok(ServerMessage::PaneSurface(surface)) => {
                self.last = Some(surface.clone());
                SurfaceEvent::Surface(Box::new(surface))
            }
            Ok(ServerMessage::PaneSurfacePatch(patch)) => {
                if let Some(last) = self.last.as_mut() {
                    if apply_patch(last, &patch) {
                        return SurfaceEvent::Surface(Box::new(last.clone()));
                    }
                }
                self.last = None;
                SurfaceEvent::Resync("a surface patch did not fit the surface held".into())
            }
            Ok(other) => SurfaceEvent::Message(Box::new(other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{CellData, FrameData, SurfaceGraphicsScene};

    fn cell(symbol: &str) -> CellData {
        CellData {
            symbol: symbol.into(),
            fg: 0,
            bg: 0,
            modifier: 0,
            skip: false,
            hyperlink: None,
        }
    }

    fn surface(revision: u64, text: &str) -> PaneSurfaceFrame {
        PaneSurfaceFrame {
            boot_id: "boot".into(),
            projection_revision: 1,
            surface_revision: revision,
            frame: FrameData {
                cells: text.chars().map(|c| cell(&c.to_string())).collect(),
                width: text.chars().count() as u16,
                height: 1,
                cursor: None,
                hyperlinks: Vec::new(),
                graphics: Vec::new(),
            },
            panes: Vec::new(),
            splits: Vec::new(),
            popup: None,
            graphics: SurfaceGraphicsScene::default(),
        }
    }

    fn patch(base: u64, x: u16, text: &str) -> PaneSurfacePatch {
        PaneSurfacePatch {
            boot_id: "boot".into(),
            projection_revision: 1,
            base_surface_revision: base,
            surface_revision: base + 1,
            rows: vec![PaneSurfacePatchRow {
                y: 0,
                x,
                cells: text.chars().map(|c| cell(&c.to_string())).collect(),
            }],
            panes: Vec::new(),
            cursor: None,
        }
    }

    fn text(event: &SurfaceEvent) -> String {
        match event {
            SurfaceEvent::Surface(surface) => surface
                .frame
                .cells
                .iter()
                .map(|cell| cell.symbol.as_str())
                .collect(),
            other => panic!("not a surface: {other:?}"),
        }
    }

    #[test]
    fn a_patch_is_applied_to_the_surface_it_was_made_against() {
        let mut stream = SurfaceStream::default();
        assert_eq!(
            text(&stream.accept(ServerMessage::PaneSurface(surface(4, "abcd")))),
            "abcd"
        );
        let patched = stream.accept(ServerMessage::PaneSurfacePatch(patch(4, 1, "XY")));
        assert_eq!(text(&patched), "aXYd");
        let again = stream.accept(ServerMessage::PaneSurfacePatch(patch(5, 3, "Z")));
        assert_eq!(text(&again), "aXYZ");
    }

    #[test]
    fn a_patch_against_another_revision_asks_for_a_whole_surface() {
        let mut stream = SurfaceStream::default();
        stream.accept(ServerMessage::PaneSurface(surface(4, "abcd")));
        assert!(matches!(
            stream.accept(ServerMessage::PaneSurfacePatch(patch(9, 0, "X"))),
            SurfaceEvent::Resync(_)
        ));
        assert!(
            matches!(
                stream.accept(ServerMessage::PaneSurfacePatch(patch(4, 0, "X"))),
                SurfaceEvent::Resync(_)
            ),
            "nothing is held after a resync"
        );
    }

    #[test]
    fn a_row_past_the_edge_is_refused() {
        let mut stream = SurfaceStream::default();
        stream.accept(ServerMessage::PaneSurface(surface(1, "ab")));
        assert!(matches!(
            stream.accept(ServerMessage::PaneSurfacePatch(patch(1, 1, "XYZ"))),
            SurfaceEvent::Resync(_)
        ));
    }

    #[test]
    fn other_messages_pass_through() {
        let mut stream = SurfaceStream::default();
        let SurfaceEvent::Message(message) =
            stream.accept(ServerMessage::ServerShutdown { reason: None })
        else {
            panic!("not passed through");
        };
        assert!(matches!(*message, ServerMessage::ServerShutdown { .. }));
    }
}
