//! Tells every connected server that someone is here, and which checkouts are on screen. Servers
//! read Git hosts, providers and usage limits on their own only for as long as they hear this.
//! Follows `apps/web/src/lib/backgroundActivityReporter.ts`.

use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rune::AppHandle;
use serde_json::{Value, json};
use t3_core::activity::{BREAK, Returned, idle_for, is_window_shown};
use t3_core::intent::{Connected, Disconnected};
use t3_core::{App, EnvironmentId};
use t3_store::{Timestamp, new_id};

use crate::{WindowFocused, is_focused};

const METHOD: &str = "server.reportClientActivity";
/// How long a server believes a report, which is the longest it agrees to.
const LEASE_MS: u32 = 120_000;
/// Leaves time for a report that has to be sent twice.
const RENEW: Duration = Duration::from_secs(75);
/// Changes often come together, such as a page that opens several checkouts.
const BURST: Duration = Duration::from_millis(250);
const RETRY: Duration = Duration::from_secs(2);
/// The same report again sooner than this says nothing new.
const SAME: Duration = Duration::from_secs(15);

/// What a server keeps up to date while it is on screen.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    Diagnostics,
    Checkout(String),
}

impl Scope {
    fn of(method: &str, input: &Value) -> Option<Self> {
        match method {
            "subscribeResourceTelemetry" => Some(Self::Diagnostics),
            "subscribeVcsStatus" if input["includeRemote"] != false => {
                Some(Self::Checkout(input["cwd"].as_str()?.to_owned()))
            }
            _ => None,
        }
    }

    fn payload(&self) -> Value {
        match self {
            Self::Diagnostics => json!({ "type": "diagnostics" }),
            Self::Checkout(cwd) => json!({ "type": "vcs-status", "cwd": cwd }),
        }
    }
}

/// How many open streams follow each scope.
type Scopes = Arc<Mutex<BTreeMap<(EnvironmentId, Scope), usize>>>;

struct Sent {
    id: u64,
    report: Value,
    at: Instant,
}

struct Presence {
    client: String,
    scopes: Scopes,
    /// Unknown on systems that do not say.
    low_power: Option<bool>,
    /// Goes up with each change, so only the last of a burst is told.
    changes: u64,
    reports: u64,
    /// The last report to each server, unless it failed.
    sent: HashMap<EnvironmentId, Sent>,
}

pub(crate) fn register(app: &mut App) {
    app.insert(Presence {
        client: new_id().to_string(),
        scopes: Scopes::default(),
        low_power: None,
        changes: 0,
        reports: 0,
        sent: HashMap::new(),
    });
    app.watch_streams = Some(follow);
    app.on::<Connected>(|app, _, Connected(environment)| {
        app.get_mut::<Presence>().sent.remove(environment);
        changed(app);
    });
    app.on::<Disconnected>(|app, _, Disconnected(environment)| {
        app.get_mut::<Presence>().sent.remove(environment);
    });
    app.on::<WindowFocused>(|app, _, _| changed(app));
    app.on::<Returned>(|app, _, _| changed(app));
    if let Some(window) = app.handle.clone() {
        renew(window, Duration::ZERO);
    }
}

fn renew(window: AppHandle<App>, wait: Duration) {
    let _ = rune::task::spawn_after("presence-renew", wait, move || {
        let low_power = low_power();
        let next = window.clone();
        window.update_if(move |app: &mut App, _| {
            app.get_mut::<Presence>().low_power = low_power;
            changed(app);
            renew(next, RENEW);
            false
        });
    });
}

/// Something a report says may be different now.
pub(crate) fn changed(app: &mut App) {
    let presence = app.get_mut::<Presence>();
    presence.changes += 1;
    let change = presence.changes;
    later(app, BURST, move |app| {
        if app.get::<Presence>().changes == change {
            let connected: Vec<_> = app.environments.keys().cloned().collect();
            for environment in connected {
                send(app, &environment, false);
            }
        }
    });
}

fn later(app: &App, wait: Duration, then: impl FnOnce(&mut App) + Send + 'static) {
    let Some(window) = app.handle.clone() else { return };
    let _ = rune::task::spawn_after("presence", wait, move || {
        window.update_if(move |app: &mut App, _| {
            then(app);
            false
        });
    });
}

fn send(app: &mut App, environment: &EnvironmentId, is_retry: bool) {
    if !app.environments.contains_key(environment) {
        return;
    }
    let report = report(app, environment);
    let is_visible = report["visible"] == true;
    let presence = app.get_mut::<Presence>();
    let last = presence.sent.get(environment);
    if last.is_some_and(|last| last.report == report && last.at.elapsed() < SAME) {
        return;
    }
    presence.reports += 1;
    let id = presence.reports;
    let mut payload = report.clone();
    payload["observedAt"] = Timestamp::now().to_iso().into();
    presence.sent.insert(environment.clone(), Sent { id, report, at: Instant::now() });
    let to = environment.clone();
    app.call(environment, METHOD, payload, move |app, _, result| {
        let sent = &mut app.get_mut::<Presence>().sent;
        if result.is_ok() || sent.get(&to).is_none_or(|last| last.id != id) {
            return;
        }
        sent.remove(&to);
        if is_visible && !is_retry {
            later(app, RETRY, move |app| send(app, &to, true));
        }
    });
}

fn report(app: &App, environment: &EnvironmentId) -> Value {
    let presence = app.get::<Presence>();
    let is_focused = is_focused(app);
    // Another window can have the focus while the main one is minimized.
    let is_visible = is_focused || is_window_shown(app);
    let scopes = presence.scopes.lock().unwrap_or_else(PoisonError::into_inner);
    let open = scopes.keys().filter(|(of, _)| of == environment).map(|(_, scope)| scope.payload());
    let mut report = json!({
        "clientId": presence.client,
        "clientKind": "desktop-renderer",
        "visible": is_visible,
        "focused": is_focused,
        "recentlyInteracted": idle_for() < BREAK,
        "appState": if is_visible { "active" } else { "background" },
        "scopes": std::iter::once(json!({ "type": "provider-status" })).chain(open)
            .collect::<Vec<_>>(),
        "ttlMs": LEASE_MS,
    });
    if let Some(is_low) = presence.low_power {
        report["lowPowerMode"] = is_low.to_string().into();
    }
    report
}

/// Counts for its scope until it is dropped, together with the stream it belongs to.
struct Following {
    scopes: Scopes,
    key: (EnvironmentId, Scope),
    window: AppHandle<App>,
}

fn follow(
    app: &App,
    environment: &str,
    method: &str,
    input: &Value,
) -> Option<Box<dyn Any + Send>> {
    let key = (environment.into(), Scope::of(method, input)?);
    let scopes = app.get::<Presence>().scopes.clone();
    Some(Box::new(Following::new(scopes, key, app.handle.clone()?)))
}

impl Following {
    fn new(scopes: Scopes, key: (EnvironmentId, Scope), window: AppHandle<App>) -> Self {
        let count = {
            let mut scopes = scopes.lock().unwrap_or_else(PoisonError::into_inner);
            let count = scopes.entry(key.clone()).or_default();
            *count += 1;
            *count
        };
        let following = Self { scopes, key, window };
        if count == 1 {
            following.tell();
        }
        following
    }

    fn tell(&self) {
        self.window.update_if(|app: &mut App, _| {
            changed(app);
            false
        });
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        let is_last = {
            let mut scopes = self.scopes.lock().unwrap_or_else(PoisonError::into_inner);
            let count = scopes.entry(self.key.clone()).or_default();
            *count = count.saturating_sub(1);
            let is_last = *count == 0;
            if is_last {
                scopes.remove(&self.key);
            }
            is_last
        };
        if is_last {
            self.tell();
        }
    }
}

/// Whether the computer is saving power.
#[cfg(target_os = "linux")]
fn low_power() -> Option<bool> {
    let profile = std::fs::read_to_string("/sys/firmware/acpi/platform_profile").ok()?;
    Some(profile.trim() == "low-power")
}

#[cfg(target_os = "macos")]
fn low_power() -> Option<bool> {
    Some(rune_objc::foundation::NSProcessInfo::process_info().is_low_power_mode_enabled())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn low_power() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc::{Receiver, channel};

    use rune::{AppSpec, el};
    use t3_core::Environment;
    use tungstenite::Message;

    use super::*;

    fn app() -> App {
        let window = rune::App::new(AppSpec::new("", (1.0, 1.0), App::default, |_, _| el()));
        let mut app = App::default();
        app.handle = Some(window.handle());
        t3_prefs::register_in(&mut app, &std::env::temp_dir().join("t3-presence-test"));
        t3_store::register(&mut app);
        crate::window::register(&mut app);
        register(&mut app);
        app
    }

    /// Connects a stand-in server and returns the requests it gets.
    fn connect(app: &mut App) -> (EnvironmentId, Receiver<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let (requests, received) = channel();
        std::thread::spawn(move || {
            let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            while let Ok(message) = socket.read() {
                if let Message::Text(frame) = message {
                    let _ = requests.send(serde_json::from_str(&frame).unwrap());
                }
            }
        });
        let client = t3_rpc::Client::connect(&url, |_| {}).unwrap();
        let (label, http_base, access_token) = Default::default();
        let environment = EnvironmentId::from("local");
        app.environments
            .insert(environment.clone(), Environment { label, http_base, access_token, client });
        (environment, received)
    }

    fn scopes(app: &App, environment: &EnvironmentId) -> Value {
        report(app, environment)["scopes"].take()
    }

    #[test]
    fn names_a_checkout_for_as_long_as_a_stream_follows_its_remote() {
        let app = app();
        let (here, other) = (EnvironmentId::from("here"), EnvironmentId::from("other"));
        let status = |input| follow(&app, "here", "subscribeVcsStatus", &input);
        let base = json!({ "type": "provider-status" });
        let checkout = json!({ "type": "vcs-status", "cwd": "/a" });

        assert!(status(json!({ "cwd": "/b", "includeRemote": false })).is_none());
        let first = status(json!({ "cwd": "/a" }));
        let second = status(json!({ "cwd": "/a", "includeRemote": true }));
        drop(first);
        assert_eq!(scopes(&app, &here), json!([base, checkout]));
        assert_eq!(scopes(&app, &other), json!([base]));
        drop(second);
        assert_eq!(scopes(&app, &here), json!([base]));
    }

    #[test]
    fn sends_a_report_again_only_once_it_says_something_new() {
        let mut app = app();
        let (environment, received) = connect(&mut app);
        send(&mut app, &environment, false);
        send(&mut app, &environment, false);
        app.get_mut::<crate::window::Window>().focused = false;
        send(&mut app, &environment, false);

        let next = || received.recv_timeout(Duration::from_secs(5)).unwrap();
        let (first, second) = (next(), next());
        assert_eq!(first["tag"], METHOD);
        assert_eq!(first["payload"]["focused"], true);
        assert_eq!(second["payload"]["focused"], false);
        assert_eq!(first["payload"]["clientId"], second["payload"]["clientId"]);
    }
}
