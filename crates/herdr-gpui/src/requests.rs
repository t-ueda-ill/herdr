//! What the window asks the server, as endpoint methods. Each function
//! decides between the host methods and the pane methods that reach into an
//! ssh host or a container, from what the snapshot says about the space.

use herdr::api::schema::DirectoryEntry;
use herdr::api::schema::{
    DirectoryListParams, FileChange, FileCollision, FileOperation, FileReadParams,
    FilesOperateParams, FilesReplaceParams, FilesSearchParams, Method, PaneDirectoryListParams,
    PaneFileReadParams, PaneScrollParams, PaneTarget, ResponseResult, TabTarget, WorkspaceTarget,
};
use herdr::protocol::{ClientShellSnapshot, PaneSurfacePane};

/// The pane whose environment holds a space's files when that is not the
/// server's host: the focused pane of the space's active tab.
pub fn off_host_pane(snapshot: &ClientShellSnapshot, workspace_id: &str) -> Option<String> {
    let workspace = snapshot
        .workspaces
        .iter()
        .find(|w| w.workspace_id == workspace_id)?;
    snapshot
        .panes
        .iter()
        .filter(|pane| pane.workspace_id == workspace_id && pane.tab_id == workspace.active_tab_id)
        .max_by_key(|pane| pane.focused)
        .filter(|pane| pane.ssh_host.is_some() || pane.container.is_some())
        .map(|pane| pane.pane_id.clone())
}

/// Lists `path`, or the space's root when `None`.
pub fn list_directory(
    snapshot: &ClientShellSnapshot,
    workspace_id: &str,
    path: Option<String>,
) -> Method {
    match off_host_pane(snapshot, workspace_id) {
        Some(pane_id) => Method::PaneDirectoryList(PaneDirectoryListParams {
            pane_id,
            path,
            trust_repository: false,
        }),
        None => Method::DirectoryList(DirectoryListParams {
            workspace_id: Some(workspace_id.to_owned()),
            pane_id: None,
            path,
            trust_repository: false,
        }),
    }
}

pub fn read_file(
    snapshot: &ClientShellSnapshot,
    workspace_id: &str,
    path: &str,
    revision: Option<String>,
) -> Method {
    match off_host_pane(snapshot, workspace_id) {
        Some(pane_id) => Method::PaneFileRead(PaneFileReadParams {
            pane_id,
            path: path.to_owned(),
            revision,
            poll: false,
        }),
        None => Method::FileRead(FileReadParams {
            path: path.to_owned(),
            revision,
        }),
    }
}

/// Writes `text` over the revision it was edited from; the server refuses a
/// file that changed since, so an agent's edit is never overwritten.
pub fn save_file(path: &str, revision: &str, text: &str) -> Method {
    Method::FilesReplace(FilesReplaceParams {
        changes: vec![FileChange {
            path: path.to_owned(),
            revision: revision.to_owned(),
            text: text.to_owned(),
        }],
    })
}

pub fn search(root: &str, query: &str, search_id: &str, generation: u64) -> Method {
    Method::FilesSearch(FilesSearchParams {
        root: root.to_owned(),
        query: query.to_owned(),
        include: String::new(),
        exclude: String::new(),
        regex: false,
        case_sensitive: false,
        whole_word: false,
        include_ignored: false,
        search_id: search_id.to_owned(),
        generation,
    })
}

pub fn operate(
    operation: FileOperation,
    paths: Vec<String>,
    destination: Option<String>,
) -> Method {
    Method::FilesOperate(FilesOperateParams {
        operation,
        paths,
        destination,
        collision: FileCollision::Skip,
        confirmed: true,
    })
}

pub fn focus_workspace(workspace_id: &str) -> Method {
    Method::WorkspaceFocus(WorkspaceTarget {
        workspace_id: workspace_id.to_owned(),
    })
}

pub fn focus_pane(pane_id: &str) -> Method {
    Method::PaneFocus(PaneTarget {
        pane_id: pane_id.to_owned(),
    })
}

pub fn focus_tab(tab_id: &str) -> Method {
    Method::TabFocus(TabTarget {
        tab_id: tab_id.to_owned(),
    })
}

/// A listing answer of either kind as (root, path, entries).
pub fn listing(result: ResponseResult) -> Option<(String, String, Vec<DirectoryEntry>)> {
    match result {
        ResponseResult::DirectoryList {
            root,
            path,
            entries,
            ..
        } => Some((root, path, entries)),
        ResponseResult::PaneDirectoryList(listing) => {
            Some((listing.root, listing.path, listing.entries))
        }
        _ => None,
    }
}

/// A file answer of either kind as (path, text, revision); `None` text when
/// the file did not change since `revision`.
pub fn document(result: ResponseResult) -> Option<(String, Option<String>, String)> {
    let document = match result {
        ResponseResult::FileDocument { document } => document,
        ResponseResult::PaneFileDocument(content) => content.document,
        _ => return None,
    };
    let text = (!document.unchanged).then_some(document.text);
    Some((document.path, text, document.revision))
}

/// The pane at a surface cell.
pub fn pane_at(panes: &[PaneSurfacePane], column: u16, row: u16) -> Option<&PaneSurfacePane> {
    panes.iter().find(|pane| {
        let rect = pane.inner_rect;
        column >= rect.x
            && column < rect.x + rect.width
            && row >= rect.y
            && row < rect.y + rect.height
    })
}

/// What a wheel step over a pane does.
#[derive(Debug, PartialEq)]
pub enum Wheel {
    /// The application asked for the mouse: send it the wheel.
    Forward,
    /// Scroll the pane's history to this offset from the bottom.
    Scroll(Box<Method>),
    /// Already at the end the wheel points to.
    Nothing,
}

const WHEEL_LINES: u64 = 3;

pub fn wheel(pane: &PaneSurfacePane, up: bool) -> Wheel {
    if pane.mouse_reporting || pane.alternate_screen_active {
        return Wheel::Forward;
    }
    let Some(scroll) = pane.scroll else {
        return Wheel::Nothing;
    };
    let offset = if up {
        (scroll.offset_from_bottom + WHEEL_LINES).min(scroll.max_offset_from_bottom)
    } else {
        scroll.offset_from_bottom.saturating_sub(WHEEL_LINES)
    };
    if offset == scroll.offset_from_bottom {
        return Wheel::Nothing;
    }
    Wheel::Scroll(Box::new(Method::PaneScroll(PaneScrollParams {
        pane_id: pane.pane_id.clone(),
        offset_from_bottom: offset,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use herdr::protocol::{PaneSurfaceScrollMetrics, SurfaceRect};

    fn surface_pane(
        id: &str,
        x: u16,
        reporting: bool,
        scroll: Option<(u64, u64)>,
    ) -> PaneSurfacePane {
        let rect = SurfaceRect {
            x,
            y: 0,
            width: 10,
            height: 5,
        };
        PaneSurfacePane {
            pane_id: id.into(),
            content_revision: 0,
            rect,
            inner_rect: rect,
            scrollbar_rect: None,
            scroll: scroll.map(|(offset, max)| PaneSurfaceScrollMetrics {
                offset_from_bottom: offset,
                max_offset_from_bottom: max,
                viewport_rows: 5,
            }),
            focused: false,
            mouse_reporting: reporting,
            sgr_pixel_mouse: false,
            alternate_screen_active: false,
            pixel_width: 0,
            pixel_height: 0,
        }
    }

    #[test]
    fn a_host_space_lists_through_the_host_and_an_ssh_space_through_its_pane() {
        let mut snapshot = crate::model::tests_support::snapshot();
        assert!(matches!(
            list_directory(&snapshot, "a", None),
            Method::DirectoryList(params) if params.workspace_id.as_deref() == Some("a")
        ));
        snapshot.panes[0].ssh_host = Some("buildbox".into());
        assert!(matches!(
            list_directory(&snapshot, "a", Some("/srv".into())),
            Method::PaneDirectoryList(params) if params.pane_id == "pa" && params.path.as_deref() == Some("/srv")
        ));
        assert!(matches!(
            read_file(&snapshot, "a", "/srv/x", None),
            Method::PaneFileRead(params) if params.pane_id == "pa"
        ));
    }

    #[test]
    fn a_save_names_the_revision_it_was_edited_from() {
        let Method::FilesReplace(params) = save_file("/r/a", "rev7", "text") else {
            panic!("a save replaces the file");
        };
        assert_eq!(params.changes[0].revision, "rev7");
    }

    #[test]
    fn the_cell_under_the_pointer_names_its_pane() {
        let panes = [
            surface_pane("left", 0, false, None),
            surface_pane("right", 11, false, None),
        ];
        assert_eq!(
            pane_at(&panes, 3, 2).map(|p| p.pane_id.as_str()),
            Some("left")
        );
        assert_eq!(
            pane_at(&panes, 12, 2).map(|p| p.pane_id.as_str()),
            Some("right")
        );
        assert!(pane_at(&panes, 10, 2).is_none(), "the border between them");
    }

    #[test]
    fn the_wheel_scrolls_history_unless_the_application_wants_the_mouse() {
        assert_eq!(
            wheel(&surface_pane("p", 0, true, Some((0, 50))), true),
            Wheel::Forward
        );
        assert!(matches!(
            wheel(&surface_pane("p", 0, false, Some((0, 50))), true),
            Wheel::Scroll(method)
                if matches!(&*method, Method::PaneScroll(params) if params.offset_from_bottom == 3)
        ));
        assert!(matches!(
            wheel(&surface_pane("p", 0, false, Some((49, 50))), true),
            Wheel::Scroll(method)
                if matches!(&*method, Method::PaneScroll(params) if params.offset_from_bottom == 50)
        ));
        assert_eq!(
            wheel(&surface_pane("p", 0, false, Some((0, 50))), false),
            Wheel::Nothing
        );
    }
}
