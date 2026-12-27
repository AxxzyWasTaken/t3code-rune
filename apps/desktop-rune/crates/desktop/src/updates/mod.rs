//! Finds, downloads and installs new versions of this app. It looks and, unless that is turned
//! off, downloads on its own. It installs only when asked.

#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
mod bundle;
#[cfg(target_os = "macos")]
pub(crate) use bundle::before_launch;
mod feed;
mod install;
mod prompt;

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rune::{QuitReason, Tx};
use serde_json::{Map, Value};
use t3_core::App;
use t3_prefs::{Arg, t};
use t3_sidebar_chrome::{AppUpdate, UpdateStage};
use t3_store::Timestamp;

use crate::WindowFocused;

use feed::{Policy, Release, Source};
use install::{Download, Kind, Next};
pub(crate) use prompt::check_from_menu;

const FIRST_CHECK: Duration = Duration::from_secs(1);
const EVERY: Duration = Duration::from_secs(5 * 60);
const ON_FOCUS: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(2 * 60);
/// In `desktop-settings.json`.
const AUTOMATIC: &str = "automaticUpdates";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    /// This build does not update. [`Updates::message`] says why.
    Off,
    Idle,
    Checking,
    UpToDate,
    Available,
    /// There is a newer version, but this copy has to be replaced by hand.
    Manual,
    Downloading,
    Ready,
    Installing,
    Failed,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cleanup {
    Done,
    Waiting,
    Retry,
}

/// Read it with [`updates`]. [`UpdateChanged`] is emitted after each change.
pub struct Updates {
    pub status: UpdateStatus,
    /// Whether a new version is downloaded without asking.
    pub automatic: bool,
    pub current: &'static str,
    /// The version on offer or downloaded.
    pub version: Option<String>,
    /// As the release's author wrote them, in Markdown or HTML.
    pub notes: Option<String>,
    pub percent: u8,
    receiving: bool,
    #[cfg(target_os = "macos")]
    cleanup: Cleanup,
    pub checked_at: Option<Timestamp>,
    /// Why it is off, or what went wrong last.
    pub message: Option<String>,
    /// Why a copy that could update itself cannot do so where it is.
    refusal: Option<&'static str>,
    /// macOS will take the next version for an app it has not met.
    is_unknown_to_system: bool,
    kind: Kind,
    source: Option<Source>,
    release: Option<Release>,
    download: Option<Download>,
    /// Whether the download ends in a question. One the person did not ask for waits in the sidebar.
    asks: bool,
    /// Checks from before the last one are ignored.
    turn: u64,
}

pub struct UpdateChanged;

/// For a copy that cannot replace itself.
const HOW_TO_UPDATE: &str = if cfg!(target_os = "macos") {
    "This copy can\u{2019}t install updates. Download the new version and move it to your Applications folder."
} else {
    "This copy can\u{2019}t install updates. Run the AppImage directly or install the .deb on Ubuntu or Debian."
};

impl Updates {
    /// Shared by the app update line and the multi-machine update progress.
    pub fn percent_label(&self) -> Arg<'static> {
        if self.receiving && self.percent == 0 {
            "<1".into()
        } else {
            u32::from(self.percent).into()
        }
    }

    /// What the person does about a [`UpdateStatus::Manual`] update.
    pub fn how_to_update(&self) -> &'static str {
        self.refusal.unwrap_or(HOW_TO_UPDATE)
    }

    /// Whether this copy can put a new version in its own place.
    pub fn can_install(&self) -> bool {
        self.status != UpdateStatus::Off && self.kind != Kind::Manual
    }

    /// Where a person downloads the app by hand.
    pub fn page(&self) -> Option<String> {
        self.source.as_ref().map(Source::page)
    }

    /// What to expect after the restart, when that is more than the restart.
    pub fn after_restart(&self) -> Option<&'static str> {
        self.is_unknown_to_system.then_some(
            "macOS may then ask for your password, and ask again for permissions such as screen recording.",
        )
    }
}

pub fn updates(app: &App) -> &Updates {
    app.get::<Updates>()
}

pub(crate) fn register(app: &mut App) {
    let current = t3_server_updates::app_version();
    let policy = feed::policy();
    let packaged = feed::resources()
        .and_then(|dir| std::fs::read_to_string(dir.join("app-update.yml")).ok())
        .as_deref()
        .and_then(Source::parse);
    let mut updates = Updates {
        status: UpdateStatus::Idle,
        automatic: read_settings().get(AUTOMATIC).and_then(Value::as_bool).unwrap_or(true),
        current,
        version: None,
        notes: None,
        percent: 0,
        receiving: false,
        #[cfg(target_os = "macos")]
        cleanup: Cleanup::Done,
        checked_at: None,
        message: None,
        refusal: None,
        is_unknown_to_system: false,
        kind: Kind::find(),
        source: packaged,
        release: None,
        download: None,
        asks: false,
        turn: 0,
    };
    #[cfg(windows)]
    if updates.kind == Kind::Windows {
        crate::windows::clear_download();
    }
    #[cfg(target_os = "macos")]
    if updates.kind == Kind::Mac {
        updates.refusal = bundle::Bundle::own().and_then(|bundle| bundle.refusal());
        if updates.refusal.is_some() {
            updates.kind = Kind::Manual;
        }
    }
    let mut off = None;
    match policy {
        Policy::Open => {}
        Policy::Off(message) => off = Some(message),
        Policy::From(url) => {
            updates.source = updates.source.take().map(|packaged| packaged.at(&url));
        }
    }
    let off = off.or_else(|| own_reason(&updates).map(str::to_owned));
    if let Some(message) = off {
        updates.status = UpdateStatus::Off;
        updates.message = Some(message);
    }
    app.insert(updates);
    prompt::register(app);
    show(app);
    #[cfg(target_os = "macos")]
    settle(app);
    if can_check(app) {
        later(app, FIRST_CHECK);
        app.on::<WindowFocused>(|app, tx, _| look_if_old(app, tx));
    }
}

/// Catch up on return from sleep or another app, without checking on every focus change.
fn look_if_old(app: &mut App, tx: &mut Tx) {
    let Some(last) = updates(app).checked_at else { return };
    if Timestamp::now().0 - last.0 >= ON_FOCUS.as_millis() as i64 && can_check(app) {
        look(app, tx, false, |_, _| {});
    }
}

/// The first thing the program does, so an update that got here counts as started.
#[cfg(target_os = "macos")]
pub(crate) fn mark_started() {
    if let Some(bundle) = bundle::Bundle::own() {
        bundle.mark_started();
    }
}

/// Lets go of the old app once this one has worked for a moment.
#[cfg(target_os = "macos")]
fn settle(app: &mut App) {
    const WORKS: Duration = Duration::from_secs(3);
    let Some(handle) = app.handle.clone() else { return };
    let Some(bundle) = bundle::Bundle::own() else { return };
    let cleanup = bundle.needs_cleanup();
    let started = handle.clone();
    let work = move || {
        let ended = if cleanup { bundle.settle() } else { bundle::Ended::Nothing };
        let is_unknown = bundle.is_unknown_to_system();
        handle.update(move |app: &mut App, tx: &mut Tx| {
            let updates = app.get_mut::<Updates>();
            updates.is_unknown_to_system = is_unknown;
            if ended == bundle::Ended::Pending {
                cleanup_failed(app, tx);
                return;
            }
            updates.cleanup = Cleanup::Done;
            if cleanup && updates.status == UpdateStatus::Downloading {
                start_download(app, tx);
            }
            if ended == bundle::Ended::PutBack {
                let words = "The new version did not start, so this one was put back.";
                let notice = t3_ui::Toast::error(t(app, "Update failed", &[]));
                let words = t(app, words, &[]);
                t3_ui::toast(app, tx, notice.description(words).persistent());
            }
        });
    };
    // The window must still be responsive before we dismiss the rollback copy.
    let check = move || {
        started.update(move |app: &mut App, tx: &mut Tx| {
            if rune::task::spawn("update-settle", work).is_err() && cleanup {
                cleanup_failed(app, tx);
            }
        });
    };
    let scheduled = rune::task::spawn_after("update-started", WORKS, check);
    app.get_mut::<Updates>().cleanup = if !cleanup {
        Cleanup::Done
    } else if scheduled.is_ok() {
        Cleanup::Waiting
    } else {
        Cleanup::Retry
    };
}

#[cfg(target_os = "macos")]
fn cleanup_failed(app: &mut App, tx: &mut Tx) {
    app.get_mut::<Updates>().cleanup = Cleanup::Retry;
    if updates(app).status == UpdateStatus::Downloading {
        downloaded(app, tx, Err("Could not finish the previous update.".into()));
    }
}

fn own_reason(updates: &Updates) -> Option<&'static str> {
    if cfg!(debug_assertions) || rune::is_headless() {
        return Some("Automatic updates are only available in packaged production builds.");
    }
    if updates.source.is_none() {
        return Some("Automatic updates are not available because no update feed is configured.");
    }
    let flag = std::env::var("T3CODE_DISABLE_AUTO_UPDATE").unwrap_or_default();
    matches!(flag.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
        .then_some("Automatic updates are disabled by the T3CODE_DISABLE_AUTO_UPDATE setting.")
}

fn can_check(app: &App) -> bool {
    use UpdateStatus::*;
    // Keep a verified installer and any install error visible until the user retries.
    !matches!(updates(app).status, Off | Checking | Downloading | Ready | Installing)
}

#[test]
fn scheduled_checks_leave_an_install_failure_available_to_retry() {
    let mut app = App::default();
    register(&mut app);
    let state = app.get_mut::<Updates>();
    state.status = UpdateStatus::Ready;
    state.message = Some("Install failed".into());
    assert!(!can_check(&app));
}

/// Skip a scheduled check if focus or a manual refresh just checked.
fn later(app: &App, wait: Duration) {
    let Some(handle) = app.handle.clone() else { return };
    // Without a thread to wait on, the menu still checks when asked.
    let _ = rune::task::spawn_after("update-check", wait, move || {
        handle.update_if(|app: &mut App, tx: &mut Tx| {
            later(app, EVERY);
            let recent = updates(app).checked_at.is_some_and(|last| {
                (0..ON_FOCUS.as_millis() as i64).contains(&(Timestamp::now().0 - last.0))
            });
            let can = !recent && can_check(app);
            if can {
                look(app, tx, true, |_, _| {});
            }
            can
        });
    });
}

fn change(app: &mut App, tx: &mut Tx, status: UpdateStatus) {
    app.get_mut::<Updates>().status = status;
    show(app);
    app.emit(tx, UpdateChanged);
}

/// Looks for a newer version now.
pub fn check(app: &mut App, tx: &mut Tx) {
    if can_check(app) {
        look(app, tx, false, |_, _| {});
    }
}

fn look(app: &mut App, tx: &mut Tx, retry: bool, done: fn(&mut App, &mut Tx)) {
    let Some(handle) = app.handle.clone() else { return };
    let updates = app.get_mut::<Updates>();
    let Some(source) = updates.source.clone() else { return };
    updates.turn += 1;
    updates.message = None;
    let turn = updates.turn;
    change(app, tx, UpdateStatus::Checking);
    let work = move || {
        let found = source.newest();
        handle.update(move |app: &mut App, tx: &mut Tx| {
            if app.get::<Updates>().turn != turn {
                return;
            }
            let failed = found.is_err();
            found_release(app, tx, found);
            if failed && retry {
                retry_once(app, turn);
            }
            done(app, tx);
        });
    };
    if rune::task::spawn("update-check", work).is_err() {
        found_release(app, tx, Err("Could not check for updates.".into()));
    }
}

/// One more try after a failed check, not one after every failure, so an outage stays quiet.
fn retry_once(app: &App, turn: u64) {
    let Some(handle) = app.handle.clone() else { return };
    let _ = rune::task::spawn_after("update-retry", RETRY, move || {
        handle.update_if(move |app: &mut App, tx: &mut Tx| {
            let again = updates(app).turn == turn && can_check(app);
            if again {
                look(app, tx, false, |_, _| {});
            }
            again
        });
    });
}

fn found_release(app: &mut App, tx: &mut Tx, found: Result<Release, String>) {
    let updates = app.get_mut::<Updates>();
    updates.checked_at = Some(Timestamp::now());
    let ready = updates.download.as_ref().map(|download| download.version.clone());
    let manual = updates.kind == Kind::Manual;
    let status = match found {
        // What is downloaded stays ready, whatever the server says now.
        Err(_) if ready.is_some() => UpdateStatus::Ready,
        Err(error) => {
            updates.message = Some(error);
            UpdateStatus::Failed
        }
        Ok(release) if release.is_newer_than(updates.current) => {
            let version = release.manifest.version.clone();
            let known = ready.as_ref() == Some(&version);
            updates.version = Some(version);
            updates.notes = release.manifest.release_notes.clone();
            updates.release = Some(release);
            if known {
                UpdateStatus::Ready
            } else if manual {
                UpdateStatus::Manual
            } else {
                updates.download = None;
                UpdateStatus::Available
            }
        }
        Ok(_) if ready.is_some() => UpdateStatus::Ready,
        Ok(_) => {
            (updates.version, updates.notes, updates.release) = (None, None, None);
            UpdateStatus::UpToDate
        }
    };
    let automatic = updates.automatic;
    change(app, tx, status);
    if status == UpdateStatus::Available && automatic {
        fetch(app, tx, false);
    }
}

/// Downloads the version on offer and verifies it. It installs with [`install`].
pub fn download(app: &mut App, tx: &mut Tx) {
    fetch(app, tx, true);
}

/// Has the version on offer downloaded without a question at the end, for a run that asked before
/// and calls [`install`] itself.
pub fn prepare(app: &mut App, tx: &mut Tx) {
    app.get_mut::<Updates>().asks = false;
    fetch(app, tx, false);
}

fn fetch(app: &mut App, tx: &mut Tx, asks: bool) {
    if app.handle.is_none() {
        return;
    }
    let updates = app.get_mut::<Updates>();
    if updates.status != UpdateStatus::Available || updates.release.is_none() {
        return;
    }
    updates.percent = 0;
    updates.receiving = false;
    updates.message = None;
    updates.asks = asks;
    change(app, tx, UpdateStatus::Downloading);
    // Keep the early manifest check. Only staging shares the previous Mac update's folder.
    #[cfg(target_os = "macos")]
    {
        if self::updates(app).cleanup == Cleanup::Retry {
            settle(app);
        }
        match self::updates(app).cleanup {
            Cleanup::Waiting => return,
            Cleanup::Retry => return cleanup_failed(app, tx),
            Cleanup::Done => {}
        }
    }
    start_download(app, tx);
}

fn start_download(app: &mut App, tx: &mut Tx) {
    let Some(handle) = app.handle.clone() else { return };
    let updates = updates(app);
    let (Some(release), kind) = (updates.release.clone(), updates.kind) else { return };
    let work = move || {
        let mut shown = None;
        let progress = |done: u64, total: u64| {
            if let Some(percent) = download_progress(&mut shown, done, total, Instant::now()) {
                handle.update(move |app: &mut App, tx: &mut Tx| {
                    let updates = app.get_mut::<Updates>();
                    updates.receiving = true;
                    updates.percent = percent;
                    change(app, tx, UpdateStatus::Downloading);
                });
            }
        };
        let result = install::download(&release, kind, progress);
        handle.update(move |app: &mut App, tx: &mut Tx| downloaded(app, tx, result));
    };
    if rune::task::spawn("update-download", work).is_err() {
        downloaded(app, tx, Err("Could not start the download.".into()));
    }
}

// Report the first bytes even below 1%. Reserve completion for the verified file.
fn download_progress(
    shown: &mut Option<(u8, Instant)>,
    done: u64,
    total: u64,
    now: Instant,
) -> Option<u8> {
    let percent = (done.saturating_mul(100) / total.max(1)).min(99) as u8;
    if let Some((previous, at)) = *shown
        && (percent <= previous
            || (previous > 0 && now.duration_since(at) < Duration::from_millis(200)))
    {
        return None;
    }
    *shown = Some((percent, now));
    Some(percent)
}

#[test]
fn progress_starts_with_the_first_chunk_and_waits_for_verification() {
    let mut shown = None;
    let now = Instant::now();
    let mut report = |done, ms| {
        download_progress(&mut shown, done, 100_000_000, now + Duration::from_millis(ms))
    };
    assert_eq!(report(8192, 0), Some(0));
    assert_eq!(report(16384, 1), None);
    assert_eq!(report(1_000_000, 10), Some(1));
    assert_eq!(report(2_000_000, 20), None);
    assert_eq!(report(3_000_000, 210), Some(3));
    assert_eq!(report(100_000_000, 800), Some(99));
}

fn downloaded(app: &mut App, tx: &mut Tx, result: Result<Download, String>) {
    let updates = app.get_mut::<Updates>();
    let status = match result {
        Ok(download) => {
            updates.download = Some(download);
            UpdateStatus::Ready
        }
        Err(error) => {
            updates.message = Some(error);
            UpdateStatus::Available
        }
    };
    change(app, tx, status);
    if status == UpdateStatus::Ready && app.get::<Updates>().asks {
        prompt::ask_to_restart(app, tx);
    }
}

/// Installs what [`download`] fetched and restarts. Ask first: running tasks stop.
pub fn install(app: &mut App, tx: &mut Tx) {
    let Some(handle) = app.handle.clone() else { return };
    let updates = app.get_mut::<Updates>();
    if updates.status != UpdateStatus::Ready {
        return;
    }
    let (Some(download), kind) = (updates.download.clone(), updates.kind) else { return };
    updates.message = None;
    change(app, tx, UpdateStatus::Installing);
    let work = move || {
        let intact = download.is_intact();
        let result = intact.then(|| install::install(&download, kind));
        handle.update(move |app: &mut App, tx: &mut Tx| match result {
            Some(Ok(Next::Relaunch)) => tx.request_relaunch_with_reason(QuitReason::Update),
            Some(Ok(Next::Quit)) => tx.request_quit_with_reason(QuitReason::Update),
            Some(Err(error)) => {
                app.get_mut::<Updates>().message = Some(error);
                change(app, tx, UpdateStatus::Ready);
            }
            None => {
                app.get_mut::<Updates>().download = None;
                change(app, tx, UpdateStatus::Available);
                self::download(app, tx);
            }
        });
    };
    if rune::task::spawn("update-install", work).is_err() {
        change(app, tx, UpdateStatus::Ready);
    }
}

/// Turning it on also downloads a version already on offer.
pub fn set_automatic(app: &mut App, tx: &mut Tx, on: bool) {
    if let Err(error) = save_automatic(on) {
        let failed = t3_ui::Toast::error(t(app, "Could not save settings", &[]));
        return t3_ui::toast(app, tx, failed.description(error.to_string()));
    }
    app.get_mut::<Updates>().automatic = on;
    app.emit(tx, UpdateChanged);
    if on {
        fetch(app, tx, false);
    }
}

/// Shows an update as if it had got this far, for examples.
#[doc(hidden)]
pub fn pretend(app: &mut App, tx: &mut Tx, status: UpdateStatus, version: &str, percent: u8) {
    let updates = app.get_mut::<Updates>();
    updates.receiving = status == UpdateStatus::Downloading;
    (updates.version, updates.percent) = (Some(version.to_owned()), percent);
    updates.message = None;
    updates.kind = Kind::AppImage;
    change(app, tx, status);
}

fn settings_file() -> PathBuf {
    t3_prefs::state_dir().join("desktop-settings.json")
}

fn read_settings() -> Map<String, Value> {
    let bytes = std::fs::read(settings_file()).unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_automatic(on: bool) -> io::Result<()> {
    let mut file = read_settings();
    file.insert(AUTOMATIC.into(), on.into());
    let path = settings_file();
    std::fs::create_dir_all(t3_prefs::state_dir())?;
    let next = path.with_extension("json.rune");
    std::fs::write(&next, serde_json::to_vec_pretty(&file)?)?;
    std::fs::rename(next, path)
}

/// What the sidebar says about updates, and what a press there does.
fn show(app: &mut App) {
    use UpdateStatus::*;
    let updates = app.get::<Updates>();
    if updates.status == Checking && updates.version.is_some() {
        // A known version stays on offer while the next check runs.
        return;
    }
    let version = updates.version.clone().unwrap_or_default();
    let versioned = |text: &str| t(app, text, &[("version", version.clone().into())]);
    let failed = updates.message.is_some();
    let (stage, tooltip) = match updates.status {
        Off | Idle | UpToDate => (UpdateStage::Idle, t(app, "Up to date", &[])),
        Manual => (UpdateStage::Available, t(app, "Manual update required", &[])),
        Checking => (UpdateStage::Checking, t(app, "Checking for updates", &[])),
        Available if failed => {
            (UpdateStage::Available, versioned("Download failed for {version}. Click to retry."))
        }
        Available => (UpdateStage::Available, versioned("Update {version} ready to download")),
        Downloading => (
            UpdateStage::Downloading(f32::from(updates.percent) / 100.0),
            t(app, "Downloading update ({percent}%)", &[("percent", updates.percent_label())]),
        ),
        Ready | Installing if failed => {
            (UpdateStage::Ready, versioned("Install failed for {version}. Click to retry."))
        }
        Ready | Installing => (
            UpdateStage::Ready,
            versioned("Update {version} downloaded. Click to restart and install."),
        ),
        Failed => (UpdateStage::Idle, updates.message.clone().unwrap_or_default()),
    };
    if updates.status == Off {
        // A build that cannot update has no button to offer.
        return;
    }
    let label = match updates.status {
        Manual => t(app, "Manual update required", &[]),
        Downloading => tooltip.clone(),
        Ready | Installing => t(app, "Restart to update", &[]),
        _ => t(app, "Update available", &[]),
    };
    let press = prompt::press;
    app.insert(AppUpdate { stage, label, failed, tooltip, press, warning: None });
}
