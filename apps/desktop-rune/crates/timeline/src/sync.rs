//! A quick load stays silent. Once visible, the line stays long enough to read.

use rune::{Cx, El, row, text};
use t3_core::{App, ChatPane, ThreadRef};
use t3_prefs::t;
use t3_store::{DetailState, Store};
use t3_ui::{Icon, font, icon};

use crate::state::Timeline;

const DELAY_MS: i64 = 400;
const MIN_VISIBLE_MS: i64 = 400;
const LOADING: &str = "Loading messages...";
const SYNCING: &str = "Syncing messages...";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Idle,
    Pending(i64),
    Shown {
        label: &'static str,
        until: i64,
    },
}

impl Status {
    fn step(self, label: Option<&'static str>, now: i64) -> Self {
        match (self, label) {
            (Self::Idle, Some(_)) => Self::Pending(now + DELAY_MS),
            (Self::Pending(at), Some(_)) if now < at => self,
            (Self::Shown { label, .. }, Some(next)) if label == next => self,
            (_, Some(label)) => Self::Shown { label, until: now + MIN_VISIBLE_MS },
            (Self::Shown { until, .. }, None) if now < until => self,
            (_, None) => Self::Idle,
        }
    }
}

pub fn line(app: &App, cx: &Cx<App>, thread: &ThreadRef) -> Option<El> {
    let status = &ChatPane::of(app, thread).get::<Timeline>(app).sync;
    let store = app.get::<Store>();
    let now = cx.unix_ms();
    // A saved preview supplies rows but only the live subscription knows when they are current.
    let next = match store.detail(thread).map(|detail| &detail.state) {
        Some(DetailState::Loading) if store.thread(thread).is_some() => {
            let cached = store.timeline(thread).is_some_and(|detail| detail.is_loaded());
            status.get().step(Some(if cached { SYNCING } else { LOADING }), now)
        }
        Some(DetailState::Live) => status.get().step(None, now),
        _ => Status::Idle,
    };
    status.set(next);
    match next {
        Status::Idle => None,
        Status::Pending(at) => {
            cx.wake_at_unix(at);
            None
        }
        Status::Shown { label, until } => {
            if now < until {
                cx.wake_at_unix(until);
            }
            let color = app.colors.text_muted;
            Some(
                row()
                    .role("status")
                    .items_center()
                    .min_h(24.0)
                    .gap(6.0)
                    .child(icon(Icon::RefreshCw, 14.0).color(color))
                    .child(
                        text(t(app, label, &[])).font(font::SMALL).color(color).truncate().shrink(),
                    ),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_load_never_shows_and_a_slow_one_does_not_flash() {
        let waiting = Status::Idle.step(Some(LOADING), 0);
        assert_eq!(waiting.step(Some(LOADING), 399), Status::Pending(400));
        assert_eq!(waiting.step(None, 399), Status::Idle);
        let shown = waiting.step(Some(LOADING), 400);
        assert_eq!(shown, Status::Shown { label: LOADING, until: 800 });
        assert_eq!(shown.step(None, 401), shown);
        assert_eq!(shown.step(None, 800), Status::Idle);
    }

    #[test]
    fn cached_messages_change_the_label_without_restarting_the_wait() {
        let waiting = Status::Idle.step(Some(LOADING), 0).step(Some(SYNCING), 300);
        let shown = waiting.step(Some(SYNCING), 400);
        assert_eq!(shown, Status::Shown { label: SYNCING, until: 800 });
        assert_eq!(shown.step(Some(SYNCING), 950).step(None, 951), Status::Idle);
    }
}
