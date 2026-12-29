//! The thread's own status follows the last message and any background work.

use rune::{El, row, text};
use t3_core::{App, ThreadRef};
use t3_prefs::{t, t_in, tr};
use t3_store::Timestamp;
use t3_ui::{Icon, font, icon, text_button};

use crate::{clock, problem};

#[derive(Clone, Copy, PartialEq)]
enum State {
    Snoozed(Timestamp),
    Settled(Option<Timestamp>),
    Woke(Timestamp),
}

fn state(app: &App, key: &ThreadRef) -> Option<State> {
    let facts = t3_sidebar_row::facts(app, key)?;
    let thread = facts.thread;
    if facts.snoozed {
        // The recovery banner already has its own Wake now.
        if problem::snoozed_for_limit(thread) {
            return None;
        }
        return Some(State::Snoozed(thread.snoozed_until?));
    }
    if thread.is_settled() {
        return Some(State::Settled(thread.settled_at));
    }
    facts.woke.then_some(State::Woke(thread.snoozed_until?))
}

fn allowed(app: &App, key: &ThreadRef, state: State) -> bool {
    app.environments.contains_key(&key.environment)
        && (matches!(state, State::Woke(_))
            || t3_settings_connections::permission(app, &key.environment, "orchestration:operate")
                == Some(true))
}

pub fn thread_status(app: &App, key: &ThreadRef) -> Option<El> {
    let current = state(app, key)?;
    let now = Timestamp::now();
    let minute = now.0 + 60_000 - now.0.rem_euclid(60_000);
    let (mark, label, action) = match current {
        State::Snoozed(until) => {
            let label = if Timestamp::parse(t3_sidebar_row::INDEFINITE) == Some(until) {
                t_in(app, "thread status", "Snoozed", &[])
            } else {
                clock::redraw_at(app, minute.min(until.0));
                let left = t3_sidebar_row::wake_label(&tr(app), until, now);
                t(app, "Snoozed, {remaining} left", &[("remaining", left.into())])
            };
            (Icon::AlarmClock, label, "Wake now")
        }
        State::Settled(at) => {
            let label = if let Some(at) = at {
                clock::redraw_at(app, minute);
                let ago = tr(app).ago(at.0, now.0);
                t(app, "Settled {time}", &[("time", ago.into())])
            } else {
                t_in(app, "thread status", "Settled", &[])
            };
            (Icon::CheckCircle2, label, "Un-settle")
        }
        State::Woke(_) => (Icon::AlarmClock, t(app, "Woke from snooze", &[]), "Dismiss"),
    };
    let c = &app.colors;
    let action = t(app, action, &[]);
    let button = if allowed(app, key, current) {
        let key = key.clone();
        text_button(app, "thread-status-action", action, move |app, tx| {
            // A new snooze can replace the one under the pointer.
            if state(app, &key) != Some(current) || !allowed(app, &key, current) {
                return;
            }
            match current {
                State::Snoozed(_) => t3_sidebar_row::wake(app, tx, std::slice::from_ref(&key)),
                State::Settled(_) => t3_sidebar_row::unsettle(app, tx, std::slice::from_ref(&key)),
                State::Woke(_) => t3_sidebar_row::dismiss_woke(app, tx, &key),
            }
        })
    } else {
        text(action).font(font::SMALL_MEDIUM).color(c.text_faint).role("button").disabled(true)
    };
    Some(
        row()
            .w_full()
            .min_h(24.0)
            .gap(6.0)
            .items_center()
            .child(icon(mark, 14.0).color(c.text_muted))
            .child(text(label).font(font::SMALL).color(c.text_muted).truncate().shrink().min_w(0.0))
            .child(text("·").font(font::SMALL).color(c.text_faint))
            .child(button),
    )
}
