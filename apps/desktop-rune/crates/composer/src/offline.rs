//! The notice over the message box while the thread's machine is out of reach.

use std::collections::HashMap;
use std::sync::Arc;

use rune::{Cx, El, Tx, col, row, text};
use t3_backend::{ConnectionInfo, ConnectionKind, FailureKind, Phase};
use t3_core::{App, EnvironmentId, Route, ThreadRef, intent};
use t3_prefs::{now_ms, server, t};
use t3_ui::{Button, ButtonKind, ButtonSize, Icon, font, icon};

/// A connection that comes back this quickly is not worth a word.
const GRACE: i64 = 2_000;
/// After this long it may be for good, so the notice offers to let the machine go.
const LONG: i64 = 20_000;

/// Why a machine is out of reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Away {
    Reconnecting,
    /// Someone has to let this device in there first.
    WaitingForApproval,
    /// T3 Connect could not be asked who is signed in.
    SignInMissing,
    Offline,
}

impl Away {
    /// None while it is connected.
    pub fn of(info: &ConnectionInfo) -> Option<Self> {
        let failure = info.status.failure.as_ref().map(|failure| failure.kind);
        match info.status.phase {
            Phase::Connected => None,
            _ if !info.enabled => Some(Self::Offline),
            _ if failure == Some(FailureKind::ApprovalPending) => Some(Self::WaitingForApproval),
            Phase::Connecting | Phase::Reconnecting => Some(Self::Reconnecting),
            Phase::Available | Phase::Blocked => Some(Self::Offline),
        }
    }

    pub fn title(self, app: &App, machine: &str) -> String {
        let words = match self {
            Self::Reconnecting => "{environment} is reconnecting",
            Self::WaitingForApproval => "{environment} is waiting to approve this device",
            Self::SignInMissing => "T3 Connect sign-in did not load",
            Self::Offline => "{environment} is offline",
        };
        t(app, words, &[("environment", machine.into())])
    }

    /// What the button that tries again is called.
    pub fn retry(self) -> &'static str {
        match self {
            Self::Reconnecting | Self::WaitingForApproval => "Retry now",
            Self::SignInMissing => "Reload",
            Self::Offline => "Reconnect",
        }
    }
}

/// Which feature keeps the connection.
#[derive(Clone)]
enum Way {
    Backend(Arc<str>),
    Connect,
}

struct Lost {
    away: Away,
    way: Way,
    machine: String,
    reason: Option<String>,
    /// Only the person can change it.
    has_failed: bool,
    is_trying: bool,
    /// This app does not run it, so it can be let go.
    is_foreign: bool,
}

/// When each machine was lost.
struct Since {
    lost: HashMap<EnvironmentId, i64>,
    started: i64,
}

pub(crate) fn register(app: &mut App) {
    app.insert(Since { lost: HashMap::new(), started: now_ms() });
    app.on::<intent::Disconnected>(|app, _, intent::Disconnected(environment)| {
        app.get_mut::<Since>().lost.insert(environment.clone(), now_ms());
    });
    app.on::<intent::Connected>(|app, _, intent::Connected(environment)| {
        app.get_mut::<Since>().lost.remove(environment);
    });
}

fn find(app: &App, environment: &EnvironmentId) -> Option<Lost> {
    if app.environments.contains_key(environment) {
        return None;
    }
    // The name set on the machine is kept while it is away.
    let named = server::settings(app, environment).environment_name.trim();
    let name = |known: &str| if named.is_empty() { known } else { named }.to_owned();
    if let Some(info) = t3_backend::connection(app, environment) {
        return Some(Lost {
            away: Away::of(info)?,
            way: Way::Backend(info.id.clone()),
            machine: name(&info.label),
            reason: info.status.failure.as_ref().map(|failure| failure.message.show(app)),
            has_failed: info.status.phase == Phase::Blocked,
            is_trying: info.status.phase == Phase::Connecting,
            is_foreign: info.enabled
                && !matches!(info.kind, ConnectionKind::Local | ConnectionKind::Wsl),
        });
    }
    let connections = t3_cloud::connections(app);
    let Some((_, label, phase)) = connections.into_iter().find(|(id, ..)| *id == &**environment)
    else {
        // Until the sign-in has loaded, nobody knows which machines the account has.
        let missing = matches!(t3_cloud::status(app), t3_cloud::Status::LoadFailed(_));
        let machine = name("");
        let args = [("environment", machine.as_str().into())];
        let reason =
            (!machine.is_empty()).then(|| t(app, "Reload to reconnect {environment}.", &args));
        return missing.then_some(Lost {
            away: Away::SignInMissing,
            way: Way::Connect,
            machine,
            reason,
            has_failed: false,
            is_trying: false,
            is_foreign: false,
        });
    };
    let (away, failure) = match phase {
        t3_cloud::Phase::Connected => return None,
        t3_cloud::Phase::Connecting => (Away::Reconnecting, None),
        t3_cloud::Phase::Reconnecting(failure) => (Away::Reconnecting, Some(failure)),
        t3_cloud::Phase::WaitingForApproval(failure) => (Away::WaitingForApproval, Some(failure)),
        t3_cloud::Phase::Failed(failure) => (Away::Offline, Some(failure)),
    };
    Some(Lost {
        away,
        way: Way::Connect,
        machine: name(label),
        reason: failure.map(|failure| failure.text(app)),
        has_failed: matches!(phase, t3_cloud::Phase::Failed(_)),
        is_trying: *phase == t3_cloud::Phase::Connecting,
        is_foreign: true,
    })
}

pub(crate) fn banner(app: &App, cx: &Cx<App>, thread: &ThreadRef) -> Option<El> {
    let environment = &thread.environment;
    let lost = find(app, environment)?;
    let since = app.get::<Since>();
    let since = since.lost.get(environment).copied().unwrap_or(since.started);
    let held_for = |wait: i64| {
        let is_over = now_ms() >= since + wait;
        if !is_over {
            cx.wake_at_unix(since + wait);
        }
        is_over
    };
    let is_updating = t3_server_updates::is_running(app, environment);
    if lost.away == Away::Reconnecting && (is_updating || !held_for(GRACE)) {
        return None;
    }
    let c = &app.colors;
    let title = text(lost.away.title(app, &lost.machine)).font(font::ROW).color(c.text).wrap();
    let reason = lost.reason.as_ref().map(|reason| {
        text(reason.clone())
            .font(font::SMALL)
            .color(c.text_muted)
            .wrap()
            .max_lines(3)
            .help_when_truncated(reason.clone())
    });
    let button = |label: &str, key: &str| {
        Button::new(t(app, label, &[])).key(key).kind(ButtonKind::Ghost).size(ButtonSize::Sm)
    };
    // The button that tries again stays last, so that this one never slides under the pointer.
    let let_go = (lost.is_foreign && held_for(LONG)).then(|| {
        let (way, environment) = (lost.way.clone(), environment.clone());
        let button = button("Disconnect server", "offline-disconnect");
        let help = "Hide this server's threads. Switch it on again in Environments.";
        let button = match way {
            Way::Backend(_) => button.tooltip(t(app, help, &[])),
            Way::Connect => button,
        };
        let machine = lost.machine.clone();
        button.on_press(move |app, tx| disconnect(app, tx, &way, &environment, &machine)).build(app)
    });
    let (away, way, id) = (lost.away, lost.way, environment.clone());
    let retry = button(away.retry(), "offline-retry")
        .disabled(lost.is_trying)
        .on_press(move |app, tx| retry(app, tx, away, &way, &id))
        .build(app);
    let key = format!("offline-{}-{}", environment, thread.thread);
    let narrow = cx.layout_size(&key).is_some_and(|[width, _]| width < 480.0);
    let mark = icon(Icon::WifiOff, 16.0).color(if lost.has_failed { c.error } else { c.attention });
    let lines = col().grow(1.0).w(0.0).child(title).children(reason);
    let ends = row().gap(4.0).items_center().children(let_go).child(retry);
    let words = row().w_full().gap(8.0).items_center().child(mark).child(lines);
    let (words, below) =
        if narrow { (words, Some(ends.w_full().justify_end())) } else { (words.child(ends), None) };
    Some(
        col()
            .key(key)
            .w_full()
            .pl(16.0)
            .pr(8.0)
            .py(8.0)
            .gap(4.0)
            .role("alert")
            .child(words)
            .children(below),
    )
}

fn retry(app: &mut App, tx: &mut Tx, away: Away, way: &Way, environment: &EnvironmentId) {
    match way {
        Way::Connect if away == Away::SignInMissing => t3_cloud::retry(app, tx),
        Way::Connect => t3_cloud::reconnect(app, tx, environment),
        // Trying again does nothing for a connection that is switched off.
        Way::Backend(id) if t3_backend::connection(app, id).is_some_and(|it| !it.enabled) => {
            t3_backend::set_enabled(app, tx, id, true);
        }
        Way::Backend(id) => t3_backend::retry(app, tx, id),
    }
    tx.animated();
}

fn disconnect(app: &mut App, tx: &mut Tx, way: &Way, environment: &EnvironmentId, machine: &str) {
    if app.environments.contains_key(environment) {
        return;
    }
    match way {
        Way::Backend(id) => {
            t3_backend::set_enabled(app, tx, id, false);
            leave(app, tx, environment);
        }
        Way::Connect => {
            let gone = environment.clone();
            let removed = move |app: &mut App, tx: &mut Tx| leave(app, tx, &gone);
            t3_cloud::ask_remove(app, tx, environment.to_string(), machine, removed);
        }
    }
}

fn leave(app: &mut App, tx: &mut Tx, environment: &EnvironmentId) {
    if matches!(&app.route, Route::Thread(thread) if thread.environment == *environment) {
        app.emit(tx, intent::Navigate(Route::Home));
    }
    tx.animated();
}
