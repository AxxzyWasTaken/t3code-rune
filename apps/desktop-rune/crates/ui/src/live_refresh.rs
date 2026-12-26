//! Pages that read themselves again while someone is there. Follows
//! `apps/web/src/hooks/useLiveRefresh.ts`.

use std::time::{Duration, SystemTime};

use rune::Tx;
use t3_core::activity::{Returned, idle_for, is_window_shown};
use t3_core::intent::Navigate;
use t3_core::{App, Route};

use crate::after;

const EVERY: Duration = Duration::from_secs(5 * 60);
/// Going back and forth between windows reads no more often than this.
const FLOOR: Duration = Duration::from_secs(10);
/// Nobody is there after this long without a key or the pointer.
const IDLE: Duration = Duration::from_secs(6 * 60);

struct Page {
    route: Route,
    read: fn(&mut App, &mut Tx),
    open: bool,
    /// When it was opened, or last read again from here.
    read_at: SystemTime,
    /// Goes up when the wait starts over, so an older timer does nothing.
    round: u64,
}

#[derive(Default)]
struct Pages(Vec<Page>);

pub(crate) fn register(app: &mut App) {
    app.insert(Pages::default());
    app.on::<Navigate>(|app, _, Navigate(to)| {
        for at in 0..app.get::<Pages>().0.len() {
            let page = &mut app.get_mut::<Pages>().0[at];
            let was_open = std::mem::replace(&mut page.open, page.route == *to);
            if page.open && !was_open {
                // Opening it reads it.
                start(app, at);
            }
        }
    });
    app.on::<Returned>(|app, tx, Returned(idle)| {
        if *idle >= IDLE {
            refresh_page(app, tx);
        }
    });
}

/// Reads the page at `route` again every five minutes, and when the person comes back to it. It
/// has to read itself when it opens. Call it once, from the page's `register`.
pub fn keep_fresh(app: &mut App, route: Route, read: fn(&mut App, &mut Tx)) {
    let page = Page { route, read, open: false, read_at: SystemTime::now(), round: 0 };
    app.get_mut::<Pages>().0.push(page);
}

/// Reads the open page again if that is due. For when the window comes to the front.
pub fn refresh_page(app: &mut App, tx: &mut Tx) {
    if let Some(at) = app.get::<Pages>().0.iter().position(|page| page.open) {
        read_if_due(app, tx, at);
    }
}

fn read_if_due(app: &mut App, tx: &mut Tx, at: usize) {
    let page = &app.get::<Pages>().0[at];
    let read = page.read;
    if is_due(is_window_shown(app), idle_for(), page.read_at.elapsed().unwrap_or_default()) {
        start(app, at);
        read(app, tx);
    }
}

fn is_due(shown: bool, idle: Duration, since_read: Duration) -> bool {
    shown && idle < IDLE && since_read >= FLOOR
}

/// Counts the page as read now, and waits for the next time.
fn start(app: &mut App, at: usize) {
    app.get_mut::<Pages>().0[at].read_at = SystemTime::now();
    wait(app, at);
}

fn wait(app: &mut App, at: usize) {
    let page = &mut app.get_mut::<Pages>().0[at];
    page.round += 1;
    let round = page.round;
    after(app, EVERY, move |app, tx| {
        let is_current = |app: &App| {
            let page = &app.get::<Pages>().0[at];
            page.open && page.round == round
        };
        if is_current(app) {
            read_if_due(app, tx, at);
            // Nobody was there. Look again later.
            if is_current(app) {
                wait(app, at);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_for_someone_and_not_in_bursts() {
        let minutes = |n: u64| Duration::from_secs(n * 60);
        assert!(is_due(true, minutes(5), EVERY));
        assert!(!is_due(true, IDLE, minutes(30)), "nobody is there");
        assert!(!is_due(false, Duration::ZERO, minutes(30)), "the window is minimized");
        assert!(!is_due(true, Duration::ZERO, Duration::from_secs(9)), "it was read just now");
    }
}
