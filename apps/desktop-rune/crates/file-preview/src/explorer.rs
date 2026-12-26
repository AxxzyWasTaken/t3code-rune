//! The file tree beside an open file.

use rune::{Cx, El, Tx, el, row};
use t3_core::intent::{OpenPanel, Panel};
use t3_core::{App, ThreadRef};
use t3_prefs::{t, ui_state};
use t3_ui::{Icon, SplitAxis, SplitHandle};

use crate::header::tool;
use crate::state::{FileKey, Files};

const OPEN: &str = "t3code.fileExplorerOpen";
const WIDTH: &str = "t3code.fileExplorerWidth";
const DEFAULT_WIDTH: f32 = 256.0;
const NARROWEST: f32 = 160.0;
const WIDEST: f32 = 560.0;
/// What the file keeps, whatever the tree asks for.
const FILE_WIDTH: f32 = 256.0;

/// The row the file and the tree share.
pub const ROW: &str = "file-and-tree";

/// The person's choice, the same for every file.
pub struct Explorer {
    open: bool,
    width: f32,
}

impl Default for Explorer {
    fn default() -> Self {
        Self { open: true, width: DEFAULT_WIDTH }
    }
}

impl Explorer {
    pub fn saved(app: &App) -> Self {
        let start = Self::default();
        Self {
            open: ui_state::get(app, OPEN).unwrap_or(start.open),
            width: ui_state::get(app, WIDTH).unwrap_or(start.width),
        }
    }
}

/// The widest the tree may be in a row of this width. None where there is no room for both.
fn widest(row: f32) -> Option<f32> {
    let left = row - FILE_WIDTH;
    (left >= NARROWEST).then(|| left.min(WIDEST))
}

fn room(cx: &Cx<App>) -> Option<f32> {
    cx.layout_with(ROW, |[_, _, width, _]: [f32; 4]| widest(width)).unwrap_or(Some(WIDEST))
}

/// The tree with the edge that resizes it. A file outside the project is in no tree.
pub fn beside(app: &App, cx: &Cx<App>, thread: &ThreadRef, key: &FileKey) -> Option<El> {
    let explorer = &app.get::<Files>().explorer;
    if key.is_host() || !explorer.open {
        return None;
    }
    let widest = room(cx)?;
    let width = explorer.width.clamp(NARROWEST, widest);
    let edge = SplitHandle::new("file-tree-edge", SplitAxis::Horizontal, width, NARROWEST..=widest)
        .resizes_next()
        .reset(DEFAULT_WIDTH.min(widest))
        .on_resize(resize)
        .build(app);
    let tree = el().grow(1.0).min_w(0.0).h_full().child(t3_files::beside(app, thread, &key.path));
    let tree = tree.key("tree").role("complementary").label(t(app, "File explorer", &[]));
    Some(row().key("explorer").w(width).h_full().child(edge).child(tree))
}

fn resize(app: &mut App, width: f32, done: bool, _: &mut Tx) {
    app.get_mut::<Files>().explorer.width = width;
    if done {
        ui_state::set(app, WIDTH, &width);
    }
}

/// Shows and hides the tree. Where it does not fit beside the file it opens in its own tab.
pub fn button(app: &App, cx: &Cx<App>, thread: &ThreadRef) -> El {
    let fits = room(cx).is_some();
    let open = fits && app.get::<Files>().explorer.open;
    let label = if open { "Hide file explorer" } else { "Show file explorer" };
    let thread = thread.clone();
    let button = tool("files", Icon::FolderTree, t(app, label, &[])).pressed(open);
    let button = button.on_press(move |app, tx| {
        if !fits {
            return app.emit(tx, OpenPanel { thread: thread.clone(), panel: Panel::Files });
        }
        app.get_mut::<Files>().explorer.open = !open;
        ui_state::set(app, OPEN, &!open);
        // The file takes its new width at once. Its lines would wrap again on the way there.
        tx.instant();
    });
    button.build(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_folds_away_before_the_file_gets_too_narrow() {
        assert_eq!(widest(415.0), None);
        assert_eq!(widest(416.0), Some(NARROWEST));
        assert_eq!(widest(540.0), Some(284.0));
        assert_eq!(widest(2000.0), Some(WIDEST));
    }
}
