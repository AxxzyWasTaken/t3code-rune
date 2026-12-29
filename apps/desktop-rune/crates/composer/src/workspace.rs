//! A failed turn can point at a folder which has since come back, or been replaced.

use std::collections::HashMap;

use rune::{El, Tx, col, el, row, text};
use serde_json::json;
use t3_core::{App, ThreadRef};
use t3_prefs::{server, t};
use t3_store::{Id, Store};
use t3_ui::{Button, ButtonKind, ButtonSize, Confirm, Icon, Toast, confirm, font, icon, toast};

const PREFIX: &str = "This thread's workspace folder no longer exists or is not a directory: ";
const LEGACY: &str = ". Restore the folder at this path before retrying.";

/// Also the request for the palette to choose a replacement on the thread's machine.
#[derive(Clone, Debug, PartialEq)]
pub struct MissingWorkspace {
    pub thread: ThreadRef,
    pub path: String,
    run: Option<Id>,
    project: Option<Id>,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Checking,
    Missing,
    Clear,
    Moving,
}

#[derive(Default)]
pub(crate) struct Recovery(HashMap<ThreadRef, (MissingWorkspace, State)>);

fn failure(app: &App, thread: &ThreadRef) -> Option<MissingWorkspace> {
    let store = app.get::<Store>();
    let row = store.thread(thread)?;
    let path = row.last_error.as_deref()?.strip_prefix(PREFIX)?;
    let path = path.strip_suffix(LEGACY).unwrap_or(path);
    let project = store.project(&thread.environment, &row.project_id)?;
    let root = &project.workspace_root;
    if path.is_empty() || row.worktree_path.as_deref().unwrap_or(root) != path {
        return None;
    }
    let change_project =
        row.worktree_path.is_none() && !server::is_scratch(app, &thread.environment, root);
    Some(MissingWorkspace {
        thread: thread.clone(),
        path: path.to_owned(),
        run: row.latest_run_id.clone(),
        project: change_project.then(|| row.project_id.clone()),
    })
}

impl MissingWorkspace {
    fn state(&self, app: &App) -> Option<State> {
        let (known, state) = app.get::<Recovery>().0.get(&self.thread)?;
        (known == self).then_some(*state)
    }

    fn set(&self, app: &mut App, state: State) {
        app.get_mut::<Recovery>().0.insert(self.thread.clone(), (self.clone(), state));
    }

    fn check(&self, app: &mut App, tx: &mut Tx) {
        if failure(app, &self.thread).as_ref() != Some(self)
            || matches!(self.state(app), Some(State::Checking | State::Moving))
        {
            return;
        }
        self.set(app, State::Checking);
        tx.animated();
        let request = self.clone();
        let input = json!({"paths":[self.path]});
        app.call(
            &self.thread.environment,
            "filesystem.getMetadata",
            input,
            move |app, tx, answer| {
                if request.state(app) != Some(State::Checking) {
                    return;
                }
                // A connection without filesystem read permission must still be able to send.
                let missing = answer
                    .ok()
                    .and_then(|value| Some(value.get("entries")?.get(0)?["kind"] != "directory"))
                    .unwrap_or(false);
                request.set(app, if missing { State::Missing } else { State::Clear });
                tx.animated();
            },
        );
    }

    fn can_move(&self, app: &App) -> bool {
        let Some(row) = app.get::<Store>().thread(&self.thread) else { return false };
        app.environments.contains_key(&self.thread.environment)
            && !row.is_archived()
            && !row.is_subagent()
            && row.handoff.as_ref().is_none_or(|it| &*it.state == "failed")
            && server::capability(app, &self.thread.environment, "threadWorkspaceMoves")
    }

    fn confirm_leave(&self, app: &mut App, tx: &mut Tx) {
        let request = self.clone();
        let body = "This thread will continue in an empty folder. Its conversation stays here.";
        let question = Confirm::new(t(app, "Continue without project", &[]))
            .body(t(app, body, &[]))
            .action(t(app, "Continue", &[]))
            .on_confirm(move |app, tx| request.choose(app, tx, None));
        confirm(app, tx, question);
    }

    /// The picker can outlive the failure that opened it.
    pub fn choose(&self, app: &mut App, tx: &mut Tx, folder: Option<String>) {
        if failure(app, &self.thread).as_ref() != Some(self)
            || !self.can_move(app)
            || self.state(app) != Some(State::Missing)
        {
            return;
        }
        let success = if self.project.is_some() && folder.is_some() {
            "Project folder updated"
        } else {
            "Thread workspace updated"
        };
        let target = match folder {
            Some(path) if self.project.is_some() => json!({"type":"project-directory","path":path}),
            Some(path) => json!({"type":"directory","path":path}),
            None if app
                .get::<Store>()
                .thread(&self.thread)
                .is_some_and(|it| it.lineage.side_chat) =>
            {
                return;
            }
            None => json!({"type":"scratch"}),
        };
        self.set(app, State::Moving);
        tx.animated();
        let request = self.clone();
        let input = json!({"threadId":self.thread.thread,"target":target});
        app.call(
            &self.thread.environment,
            "threads.moveWorkspace",
            input,
            move |app, tx, result| {
                if request.state(app) != Some(State::Moving) {
                    return;
                }
                let message = match result {
                    Ok(_) => {
                        request.set(app, State::Clear);
                        Toast::success(t(app, success, &[]))
                    }
                    Err(why) => {
                        request.set(app, State::Missing);
                        Toast::error(t(app, "Could not change the workspace.", &[]))
                            .description(why.to_string())
                    }
                };
                toast(app, tx, message);
                tx.animated();
            },
        );
    }
}

pub(crate) fn blocked(app: &App, thread: &ThreadRef) -> bool {
    failure(app, thread).is_some_and(|it| it.state(app) != Some(State::Clear))
}

pub(crate) fn banner(app: &App, thread: &ThreadRef) -> Option<El> {
    if !app.environments.contains_key(&thread.environment) {
        return None;
    }
    let request = failure(app, thread)?;
    let state = request.state(app);
    if state.is_none() {
        return Some(
            el().key("check-workspace")
                .on_mount(move |app: &mut App, tx: &mut Tx| request.check(app, tx)),
        );
    }
    if state == Some(State::Clear) {
        return None;
    }
    let c = &app.colors;
    let label = t(app, "Workspace folder missing", &[]);
    let title = row()
        .gap(8.0)
        .items_center()
        .child(icon(Icon::TriangleAlert, 16.0).color(c.attention))
        .child(text(label).font(font::ROW).color(c.text).wrap());
    let path = text(request.path.clone()).font(font::MONO).color(c.text_muted).wrap();
    let button = |key: &str, label: &str| {
        Button::new(t(app, label, &[]))
            .key(key)
            .size(ButtonSize::Sm)
            .disabled(state != Some(State::Missing))
    };
    let mut actions = row().w_full().gap(4.0).flex_wrap();
    if request.can_move(app) {
        let change = request.clone();
        let label =
            if change.project.is_some() { "Change project folder" } else { "Choose folder" };
        actions = actions.child(
            button("workspace-choose", label)
                .on_press(move |app, tx| app.emit(tx, change.clone()))
                .build(app),
        );
        if !app.get::<Store>().thread(thread)?.lineage.side_chat {
            let leave = request.clone();
            actions = actions.child(
                button("workspace-leave", "Continue without project")
                    .kind(ButtonKind::Outline)
                    .on_press(move |app, tx| leave.confirm_leave(app, tx))
                    .build(app),
            );
        }
    }
    let check = if state == Some(State::Checking) { "Checking…" } else { "Check again" };
    actions = actions.child(
        button("workspace-check", check)
            .kind(ButtonKind::Ghost)
            .on_press(move |app, tx| request.check(app, tx))
            .build(app),
    );
    Some(
        col()
            .w_full()
            .px(16.0)
            .py(8.0)
            .gap(6.0)
            .role("alert")
            .child(title)
            .child(path)
            .child(actions),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3_store::fixtures;

    #[test]
    fn only_the_current_failure_blocks_its_folder_until_recovery() {
        let mut app = App::default();
        t3_store::register(&mut app);
        t3_prefs::register_in(&mut app, &std::env::temp_dir().join(t3_store::new_id().as_ref()));
        app.insert(Recovery::default());
        let thread = fixtures::fill(&mut app).long;
        let mut tx = Tx::default();
        let path = "/home/dev/.worktrees/atlas/search";
        let patch = json!({"lastError":format!("{PREFIX}{path}{LEGACY}")});
        fixtures::patch(&mut app, &mut tx, &thread.thread, patch);
        let missing = failure(&app, &thread).unwrap();
        assert_eq!(missing.path, path);
        assert!(missing.project.is_none());
        assert!(blocked(&app, &thread));
        missing.set(&mut app, State::Clear);
        assert!(!blocked(&app, &thread));
        fixtures::patch(&mut app, &mut tx, &thread.thread, json!({"latestRunId":"new"}));
        assert!(blocked(&app, &thread));
        fixtures::patch(&mut app, &mut tx, &thread.thread, json!({"worktreePath":null}));
        assert!(!blocked(&app, &thread));
        fixtures::patch(
            &mut app,
            &mut tx,
            &thread.thread,
            json!({"lastError":format!("{PREFIX}/home/dev/atlas")}),
        );
        assert_eq!(failure(&app, &thread).unwrap().project.as_deref(), Some("atlas"));
    }
}
