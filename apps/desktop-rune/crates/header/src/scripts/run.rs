//! Running a script in a terminal of the thread, and knowing when it still runs.

use rune::Tx;
use serde_json::json;
use t3_core::intent::{OpenPanel, Panel};
use t3_core::{App, ThreadRef};
use t3_prefs::ui_state;
use t3_store::{Id, ProjectScript};
use t3_ui::{Toast, toast};

use super::last_run_key;
use crate::{Header, folder, thread_and_project};

pub fn is_running(app: &App, thread: &ThreadRef, script: &Id) -> bool {
    let ran_in = &app.get::<Header>().scripts.ran_in;
    let id = ran_in.get(&(thread.clone(), script.clone()));
    id.is_some_and(|id| t3_terminal::is_busy(app, thread, id))
}

pub fn run(app: &mut App, tx: &mut Tx, thread: &ThreadRef, script: &ProjectScript) {
    let Some((found, project)) = thread_and_project(app, thread) else { return };
    let cwd = folder(found, project);
    let mut variables = json!({ "T3CODE_PROJECT_ROOT": project.workspace_root });
    if let Some(worktree) = &found.worktree_path {
        variables["T3CODE_WORKTREE_PATH"] = json!(worktree);
    }
    let (worktree, project) = (found.worktree_path.clone(), project.id.clone());
    let ends_with_thread = script.stop_on_settle == Some(true);

    let terminal = t3_terminal::script_terminal(app, thread, ends_with_thread);
    let ran_in = &mut app.get_mut::<Header>().scripts.ran_in;
    ran_in.insert((thread.clone(), script.id.clone()), terminal.clone());
    ui_state::set(app, &last_run_key(&project), &script.id.to_string());
    tx.animated();

    let mut open = json!({
        "threadId": thread.thread,
        "terminalId": terminal,
        "cwd": cwd,
        "worktreePath": worktree,
        "cols": 120,
        "rows": 30,
        "env": variables,
    });
    if ends_with_thread {
        open["stopOnSettle"] = json!(true);
    }
    // The space keeps the command out of the shell's history.
    let typed = format!(" {}\r", script.command.replace("\r\n", "\r").replace('\n', "\r"));
    let write = json!({ "threadId": thread.thread, "terminalId": terminal, "data": typed });
    let (thread, script) = (thread.clone(), script.clone());
    app.call(&thread.environment.clone(), "terminal.open", open, move |app, tx, opened| {
        if let Err(error) = opened {
            return failed(app, tx, &script, error.to_string());
        }
        let panel = Panel::Terminal { terminal: Some(terminal) };
        app.emit(tx, OpenPanel { thread: thread.clone(), panel });
        app.call(&thread.environment.clone(), "terminal.write", write, move |app, tx, written| {
            if let Err(error) = written {
                return failed(app, tx, &script, error.to_string());
            }
            let preview = script.preview_url.filter(|_| script.auto_open_preview == Some(true));
            if let Some(url) = preview {
                app.emit(tx, OpenPanel { thread, panel: Panel::Browser { url: Some(url) } });
            }
        });
    });
}

fn failed(app: &mut App, tx: &mut Tx, script: &ProjectScript, why: String) {
    let title = t3_prefs::t!(app, "Failed to run script \"{name}\".", name = script.name.clone());
    toast(app, tx, Toast::error(title).description(why));
}
