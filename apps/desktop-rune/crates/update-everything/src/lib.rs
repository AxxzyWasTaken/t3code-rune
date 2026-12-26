//! One button that updates every server, the providers on them and this app in one run. Nothing
//! starts before the person has pressed "Update" in the dialog that lists what will happen.

mod capsule;
mod dialog;
mod plan;
mod progress;
mod run;
mod words;

use std::collections::HashSet;

use rune::{El, Tx};
use t3_backend::ConnectionKind;
use t3_core::{App, Slot};
use t3_desktop::{UpdateStatus, updates};
use t3_prefs::{server, t};
use t3_server_updates as server_updates;
use t3_sidebar_chrome::{AppUpdate, UpdateLine, UpdateStage, update_line};
use t3_store::{Status, Store};

use plan::{Link, Machine, Plan};

#[derive(Default)]
struct State {
    run: Option<progress::Run>,
    /// How many runs there were, to tell the timers of one from the next.
    runs: u64,
    /// The dialog lists the machines it leaves alone.
    shows_skipped: bool,
}

/// After the features it updates: servers, providers and this app.
pub fn register(app: &mut App) {
    app.insert(State::default());
    app.insert(UpdateLine(line));
    app.fill(Slot::Overlay("update-everything"), dialog::view);
    run::register(app);
}

/// The version this app can move to by itself.
fn app_version(app: &App) -> Option<String> {
    use UpdateStatus::{Available, Checking, Downloading, Ready};
    let updates = updates(app);
    let is_offered = matches!(updates.status, Available | Checking | Downloading | Ready);
    updates.version.clone().filter(|_| is_offered && updates.can_install())
}

fn plan(app: &App) -> Plan {
    Plan::new(app_version(app), machines(app))
}

/// Every machine this app knows, by name.
fn machines(app: &App) -> Vec<Machine> {
    let mut found = Vec::new();
    for info in t3_backend::connections(app) {
        let is_own = matches!(info.kind, ConnectionKind::Local | ConnectionKind::Wsl);
        if is_own && !info.enabled {
            continue;
        }
        let failure = info.status.failure.as_ref().map(|failure| failure.message.show(app));
        let link = if info.enabled { Link::Down(failure) } else { Link::TurnedOff };
        let id = info.environment.clone().unwrap_or_else(|| info.id.clone());
        found.push((id, info.label.clone(), link, is_own));
    }
    for (id, label, phase) in t3_cloud::connections(app) {
        use t3_cloud::Phase::{Connected, Connecting, Failed, Reconnecting, WaitingForApproval};
        let failure = match phase {
            Connecting | Connected => None,
            WaitingForApproval(why) | Reconnecting(why) | Failed(why) => Some(why.text(app)),
        };
        found.push((id.into(), label.to_owned(), Link::Down(failure), false));
    }
    let others = app.environments.iter();
    found.extend(others.map(|(id, it)| (id.clone(), it.label.clone(), Link::Connected, false)));
    // The first of several ways to reach one machine speaks for it.
    let mut seen = HashSet::new();
    found.retain(|(id, ..)| seen.insert(id.clone()));
    let mut machines: Vec<Machine> = found
        .into_iter()
        .map(|(id, label, link, is_own)| {
            let is_connected = app.environments.contains_key(&id);
            let named = server_updates::label(app, &id);
            let may = t3_settings_connections::permission(app, &id, "providers:manage");
            let providers = if is_connected && may != Some(false) {
                t3_settings_providers::outdated(app, &id)
            } else {
                Vec::new()
            };
            Machine {
                label: if named.is_empty() { label } else { named },
                link: if is_connected { Link::Connected } else { link },
                is_own,
                has_version: server_updates::has_version(app, &id),
                offer: server_updates::offer(app, &id),
                is_updating: server_updates::is_running(app, &id),
                providers: providers.into_iter().map(str::to_owned).collect(),
                running: if is_connected { running(app, &id) } else { 0 },
                continues: server::settings(app, &id).continue_threads_after_server_update,
                id,
            }
        })
        .collect();
    machines.sort_by_cached_key(|machine| (machine.label.to_lowercase(), machine.id.clone()));
    machines
}

/// Threads with a turn under way.
fn running(app: &App, environment: &str) -> usize {
    let shell = app.try_get::<Store>().and_then(|store| store.shell(environment));
    let threads = shell.into_iter().flat_map(|shell| shell.threads());
    let is_running =
        |status| matches!(status, Status::Preparing | Status::Starting | Status::Running);
    threads.filter(|thread| !thread.is_archived() && is_running(thread.status)).count()
}

/// The line above the sidebar's footer: how a run goes, or that there is something to update. This
/// app's own update on its own keeps the line it has, unless other machines would stay behind.
fn line(app: &App) -> Option<El> {
    if let Some(run) = &app.get::<State>().run {
        return Some(capsule::view(app, run));
    }
    let plan = plan(app);
    let counts = plan.counts();
    let is_more = counts.servers + counts.providers > 0;
    let leaves_some = updates(app).status != UpdateStatus::Downloading
        && counts.app
        && plan.skipped().next().is_some();
    if !is_more && !leaves_some {
        return None;
    }
    let own = app.try_get::<AppUpdate>().filter(|_| !is_more);
    let update = match own {
        Some(own) => AppUpdate {
            stage: own.stage,
            label: own.label.clone(),
            failed: own.failed,
            tooltip: own.tooltip.clone(),
            press: ask,
            warning: None,
        },
        None => AppUpdate {
            stage: UpdateStage::Available,
            label: t(app, "Update available", &[]),
            failed: false,
            tooltip: words::sentence(app, words::update(counts)?, counts),
            press: ask,
            warning: None,
        },
    };
    Some(update_line(app, &update))
}

/// Opens the dialog, and looks once more for what else is new while it is open.
fn ask(app: &mut App, tx: &mut Tx) {
    app.get_mut::<State>().shows_skipped = false;
    t3_ui::open(app, tx, dialog::KEY);
    t3_settings_providers::check_all(app, tx);
    if app_version(app).is_none() {
        t3_desktop::check_for_updates(app, tx);
    }
}
