//! Whether someone is at the app. It goes by the computer's clock, so time asleep counts as idle.

use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use rune::AppHandle;

use crate::App;

/// A shorter pause is not a break.
pub const BREAK: Duration = Duration::from_secs(120);

static LAST_INPUT: LazyLock<Mutex<SystemTime>> = LazyLock::new(|| Mutex::new(SystemTime::now()));

/// The person used the app again after a break of this length, at least [`BREAK`].
pub struct Returned(pub Duration);

/// Notes that the person pressed, typed, scrolled or moved the pointer in one of the windows.
pub fn touched(window: &AppHandle<App>) {
    let now = SystemTime::now();
    let mut last = LAST_INPUT.lock().unwrap_or_else(PoisonError::into_inner);
    let idle = since(std::mem::replace(&mut *last, now));
    if idle >= BREAK {
        window.update(move |app, tx| app.emit(tx, Returned(idle)));
    }
}

/// How long ago the person last used the app. Counts from the start before they ever did.
pub fn idle_for() -> Duration {
    since(*LAST_INPUT.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Whether the main window is on screen, not minimized or closed.
pub fn is_window_shown(app: &App) -> bool {
    let window = app.handle.as_ref();
    window.is_some_and(|it| it.is_visible() && it.is_minimized() != Some(true))
}

fn since(then: SystemTime) -> Duration {
    then.elapsed().unwrap_or_default()
}
