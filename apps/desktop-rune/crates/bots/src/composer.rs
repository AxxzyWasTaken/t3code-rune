//! Writing to the bot, in the composer every thread has.

use rune::Tx;
use t3_core::{App, RpcError, ThreadRef};
use t3_store::{Id, NewMessage};

use crate::data::{bots, state};
use crate::reply::{self, Reply};
use crate::{chat, copy};

fn open(app: &App) -> Option<ThreadRef> {
    bots(app).chat.as_ref().map(|chat| chat.thread.clone())
}

/// Types after what is there, for messages the user finishes.
pub fn write(app: &mut App, tx: &mut Tx, words: &str) {
    let Some(thread) = open(app) else { return };
    let written = t3_composer::text(app, &thread);
    let written = written.trim_end();
    let gap = if written.is_empty() { "" } else { " " };
    t3_composer::set_text(app, tx, &thread, &format!("{written}{gap}{words}"));
    t3_composer::focus(app, tx, &thread);
}

pub fn answer(app: &mut App, tx: &mut Tx, to: &Reply) {
    if let Some(thread) = open(app) {
        let record = reply::record(&thread, to);
        t3_composer::reply_to(app, tx, &thread, record);
    }
}

/// Sends words of the app's own: a starter or an offered answer.
pub fn say(app: &mut App, tx: &mut Tx, words: &str) {
    deliver(app, tx, NewMessage::text(words), |_, _, _| {});
}

/// Sends one of the answers the bot offered. They can be used once.
pub fn choose(app: &mut App, tx: &mut Tx, run: &Id, words: &str) {
    if let Some(chat) = &mut state(app).chat {
        chat.chosen = Some(run.clone());
        chat.revision += 1;
    }
    deliver(app, tx, NewMessage::text(words), |app, _, _| {
        if let Some(chat) = &mut state(app).chat {
            chat.chosen = None;
            chat.revision += 1;
        }
    });
}

pub fn deliver(
    app: &mut App,
    tx: &mut Tx,
    message: NewMessage,
    failed: impl FnOnce(&mut App, &mut Tx, &RpcError) + Send + 'static,
) {
    let Some(thread) = open(app) else { return };
    t3_store::send_message(app, tx, &thread, message, move |app: &mut App, tx: &mut Tx, sent| {
        if let Err(error) = sent {
            failed(app, tx, &error);
            copy::say_failed(app, tx, "Could not send the message", &error);
        }
    });
    tx.animated();
}

/// Shows what is sent, whoever sends it.
pub fn follow(app: &App, tx: &mut Tx, thread: &ThreadRef) {
    if open(app).as_ref() == Some(thread) {
        tx.scroll_to_bottom(chat::LIST);
    }
}
