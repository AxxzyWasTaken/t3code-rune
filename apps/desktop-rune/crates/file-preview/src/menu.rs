//! Actions on a file mentioned in chat, before a preview has ever been opened.

use t3_core::{
    App, ThreadRef,
    intent::{OpenPanel, Panel},
};
use t3_files::open_in;
use t3_prefs::{t, t_in};
use t3_store::{Store, ThreadDetail};
use t3_ui::{Icon, Menu, MenuItem};

use crate::{actions, kind::Kind, state::locate};

pub fn items(app: &App, thread: &ThreadRef, path: &str, line: Option<u32>, mut menu: Menu) -> Menu {
    let Some(key) = locate(app, thread, path) else { return menu };
    let folder = path == "." || path.ends_with(['/', '\\']);
    let kind = Kind::of(path);
    let panel = |label, icon, panel: Panel| {
        let thread = thread.clone();
        MenuItem::new(t(app, label, &[])).icon(icon).on_select(move |app, tx| {
            app.emit(tx, OpenPanel { thread: thread.clone(), panel: panel.clone() });
        })
    };
    if matches!(kind, Kind::Image | Kind::Video | Kind::Audio) {
        menu = menu.item(panel(
            "Preview media",
            Icon::Eye,
            Panel::File { path: path.to_owned(), line: None },
        ));
    }
    if !key.is_host()
        && !folder
        && let Some(detail) = app.get::<Store>().detail(thread)
        && let Some(diff) = latest_diff(detail, &key.path)
    {
        menu = menu.item(panel("Open diff", Icon::FileDiff, diff));
    }
    let target = if folder {
        open_in::Target::folder(&thread.environment, key.absolute())
    } else {
        open_in::Target::file(&thread.environment, key.absolute(), line)
    };
    let editor = open_in::preferred_editor(app, &thread.environment);
    let label = match editor {
        Some(editor) => t3_prefs::t!(app, "Open in {editor}", editor = editor.name(app)),
        None => t(app, "Open in editor", &[]),
    };
    menu = menu.item(
        MenuItem::new(label).icon(Icon::ExternalLink).disabled(editor.is_none()).on_select(
            move |app, tx| {
                if let Some(editor) = editor {
                    open_in::open(app, tx, &target, editor);
                }
            },
        ),
    );
    if kind == Kind::Html || path.to_ascii_lowercase().ends_with(".pdf") {
        let (thread, of) = (thread.clone(), key.clone());
        menu = menu.item(
            MenuItem::new(t(app, "Open in integrated browser", &[]))
                .icon(Icon::Globe)
                .on_select(move |app, _| actions::open_in_browser(app, &thread, &of)),
        );
    }
    if !folder {
        let thread = thread.clone();
        menu = menu.item(
            MenuItem::new(t_in(app, "verb, saves a file", "Download", &[]))
                .icon(Icon::Download)
                .on_select(move |_, tx| actions::save_copy(tx, &thread, &key)),
        );
    }
    menu
}

fn latest_diff(detail: &ThreadDetail, path: &str) -> Option<Panel> {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./");
    let repositories: std::collections::HashSet<_> = detail
        .checkpoint_scopes
        .iter()
        .filter(|scope| scope.repository_path.is_some())
        .map(|scope| &scope.id)
        .collect();
    let mut turns: Vec<_> = detail
        .checkpoints
        .iter()
        .filter(|turn| {
            &*turn.status == "ready"
                && turn.app_run_ordinal.is_some()
                && turn.run_id.is_some()
                && !repositories.contains(&turn.scope_id)
        })
        .collect();
    turns.sort_by_key(|turn| std::cmp::Reverse(turn.app_run_ordinal));
    for turn in turns {
        let show = |file: &t3_store::CheckpointFile| {
            Some(Panel::Diff { turn: turn.run_id.clone(), path: Some(file.path.clone()) })
        };
        if let Some(file) = turn.files.iter().find(|file| file.path == path) {
            return show(file);
        }
        // A missing or ambiguous match here could hide a later edit than the next turn.
        if turn.files_total.as_ref().is_some_and(|total| total.count > turn.files.len() as u64) {
            return None;
        }
        if !path.contains('/') {
            let mut matches =
                turn.files.iter().filter(|file| crate::kind::file_name(&file.path) == path);
            if let Some(file) = matches.next() {
                return if matches.next().is_none() { show(file) } else { None };
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3_store::{Checkpoint, CheckpointFile, FileTotals};

    #[test]
    fn diff_uses_the_latest_change_and_does_not_guess_past_an_incomplete_or_ambiguous_turn() {
        let file = |path: &str| CheckpointFile { path: path.into(), ..Default::default() };
        let turn = |n: i64, path: &str| Checkpoint {
            app_run_ordinal: Some(n),
            run_id: Some(n.to_string().into()),
            status: "ready".into(),
            files: vec![file(path)],
            ..Default::default()
        };
        let mut detail = ThreadDetail::default();
        detail.checkpoints = vec![turn(2, "src/app.rs"), turn(1, "app.rs")];
        let expected =
            Some(Panel::Diff { turn: Some("2".into()), path: Some("src/app.rs".into()) });
        assert_eq!(latest_diff(&detail, "app.rs"), expected);
        detail.checkpoints[0].files.push(file("tests/app.rs"));
        assert_eq!(latest_diff(&detail, "app.rs"), None);
        assert_eq!(latest_diff(&detail, "./src/app.rs"), expected);
        detail.checkpoints[0].files.clear();
        detail.checkpoints[0].files_total = Some(FileTotals { count: 3, ..Default::default() });
        assert_eq!(latest_diff(&detail, "app.rs"), None);
    }
}
