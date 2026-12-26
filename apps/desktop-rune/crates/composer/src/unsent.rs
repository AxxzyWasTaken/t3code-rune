//! New threads that were written but not sent, for lists of them.

use rune::Tx;
use t3_core::{App, Route, ThreadRef};
use t3_store::Id;

use crate::home::{self, Home};
use crate::{Composer, saved, tokens};

/// A new thread with something in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsent {
    pub thread: ThreadRef,
    pub project: Id,
    /// The first line of the message, as a person reads it. Empty when there are only files.
    pub line: String,
    pub attachments: usize,
}

/// Every new thread with something in it, the last used first.
pub fn unsent(app: &App) -> Vec<Unsent> {
    let composer = app.get::<Composer>();
    let read = |home: &Home| {
        let thread = home.thread_ref();
        let prompt = composer.drafts.get(&thread).filter(|it| !it.is_empty()).map(|it| it.prompt());
        let line = prompt.as_deref().map(line_of).unwrap_or_default();
        let attachments = t3_attachments::count(app, &thread);
        let written = !line.is_empty() || attachments > 0;
        written.then(|| Unsent { thread, project: home.project.clone(), line, attachments })
    };
    composer.homes.iter().filter_map(read).collect()
}

/// Throws a new thread away with everything in it. The home page gets an empty one.
pub fn discard_unsent(app: &mut App, tx: &mut Tx, thread: &ThreadRef) {
    app.get_mut::<Composer>().drafts.remove(thread);
    saved::forget(app, thread);
    t3_attachments::discard(app, tx, thread);
    t3_branch::end_draft(app, thread);
    t3_model_picker::discard_draft(app, thread);
    let was_shown = app.route == Route::Home && crate::current(app).as_ref() == Some(thread);
    home::remove(app, tx, thread);
    if was_shown {
        app.emit(tx, crate::NewThreadShown);
    }
    tx.animated();
}

/// Whether nothing is written or attached.
pub fn is_blank(app: &App, thread: &ThreadRef) -> bool {
    crate::is_empty(app, thread) && t3_attachments::count(app, thread) == 0
}

/// Lets go of a new thread that was begun in a tab and never written in.
pub fn discard_if_blank(app: &mut App, tx: &mut Tx, thread: &ThreadRef) {
    if home::is_in_tab(app, thread) && is_blank(app, thread) {
        discard_unsent(app, tx, thread);
    }
}

/// The first line of what is written in a thread's composer, as a person reads it.
pub fn first_line(app: &App, thread: &ThreadRef) -> String {
    let draft = app.get::<Composer>().drafts.get(thread).filter(|draft| !draft.is_empty());
    draft.map(|draft| line_of(&draft.prompt())).unwrap_or_default()
}

fn line_of(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or_default();
    let mut words = String::with_capacity(line.len());
    let mut at = 0;
    for token in tokens::find(line, false) {
        words.push_str(&line[at..token.range.start]);
        words.push_str(&token.label);
        at = token.range.end;
    }
    words.push_str(&line[at..]);
    words.chars().take(200).collect()
}
