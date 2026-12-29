//! Tabs the person opens on this computer's own server, where the app can show the page itself in
//! the system's web view. The server and its agents never hear of them.

use std::collections::{HashMap, HashSet};

use rune::{El, TextEdit, Tx, el, row};
use serde_json::Value;
use t3_core::{App, EnvironmentId, ThreadRef, WindowKey};
use t3_prefs::{client, t};
use t3_store::Timestamp;
use t3_thread_find::{Count, find_bar};
use t3_web_view::{
    Content, Event, Live, Popup, Profile, Room, State, Stored, WebView, app_shortcuts,
};

use crate::sessions::{Nav, Session, TabId};
use crate::state::{self, browser, browser_mut};
use crate::stream::Size;
use crate::surface::{PAGE, Placed};
use crate::{annotate, capture, float, history, toolbar};

/// Each page is a process of its own. The others load again when their tab is picked.
const MOST_RUNNING: usize = 6;
const FIND: &str = "browser-find";

pub struct WebTabs {
    live: Live,
    views: HashMap<TabId, View>,
    shown: Option<TabId>,
    /// The window the panel is in. A web view is part of the window it was made in.
    window: Option<WindowKey>,
    find: Find,
    pub own_for_scenes: Option<EnvironmentId>,
}

struct View {
    page: WebView,
    screenshots: HashSet<t3_store::Id>,
    window: Option<WindowKey>,
    /// What it said last. After a page that did not open, this is the one before it.
    last: State,
}

impl View {
    fn new(page: WebView, window: Option<WindowKey>) -> Self {
        Self { page, window, screenshots: HashSet::new(), last: State::default() }
    }
}

#[derive(Default)]
struct Find {
    open: bool,
    query: TextEdit,
    found: Option<bool>,
}

pub enum PictureFor {
    Screenshot,
    Annotation,
}

impl Default for WebTabs {
    fn default() -> Self {
        Self {
            live: Live::new(MOST_RUNNING),
            views: HashMap::new(),
            shown: None,
            window: None,
            find: Find::default(),
            own_for_scenes: None,
        }
    }
}

/// Whether a page can open here: its `localhost` is then the one the thread's work runs on.
pub fn usable(app: &App, environment: &str) -> bool {
    let is_own = || {
        let own = t3_backend::connection(app, t3_backend::LOCAL);
        own.is_some_and(|own| own.environment.as_deref() == Some(environment))
    };
    let for_scene = browser(app).web.own_for_scenes.as_deref() == Some(environment);
    t3_web_view::supported() && (for_scene || is_own())
}

/// Opens a new tab, which takes after the one a page opened it from.
pub fn open(app: &mut App, tx: &mut Tx, thread: &ThreadRef, url: &str, opener: Option<Session>) {
    add(app, thread, t3_store::new_id(), url, opener);
    state::sync(app, tx);
}

/// Shows the window a page opened as a tab. The two pages stay linked, so a sign-in in it can
/// report back.
fn open_popup(app: &mut App, tx: &mut Tx, thread: &ThreadRef, popup: &Popup, opener: Session) {
    let (tab, window) = (t3_store::new_id(), browser(app).web.window.clone());
    let hears = hears(thread, &tab);
    let page = app.within(window.as_ref(), |app| WebView::popup(app, popup, hears));
    if let Some(page) = page {
        add(app, thread, tab.clone(), "", Some(opener));
        browser_mut(app).web.views.insert(tab, View::new(page, window));
        state::sync(app, tx);
    }
}

fn hears(thread: &ThreadRef, tab: &TabId) -> impl Fn(&mut App, &mut Tx, Event) + use<> {
    let (thread, tab) = (thread.clone(), tab.clone());
    move |app, tx, event| hear(app, tx, &thread, &tab, event)
}

fn add(app: &mut App, thread: &ThreadRef, tab: TabId, url: &str, opener: Option<Session>) {
    let settings = client::settings(app);
    let like = opener.unwrap_or_else(|| Session {
        viewport: settings.browser_default_viewport.clone(),
        color_scheme: Some(settings.browser_default_appearance.as_str().into()),
        zoom_factor: Some(settings.browser_default_zoom_factor),
        profile_id: Some(settings.browser_default_profile_id.clone()),
        ..Session::default()
    });
    let session = Session {
        opener_tab_id: Some(like.tab_id.clone()).filter(|tab| !tab.is_empty()),
        tab_id: tab,
        nav_status: Nav::Loading { url: url.into(), title: String::new() },
        can_go_back: false,
        can_go_forward: false,
        updated_at: Timestamp::now().to_iso(),
        ..like
    };
    let entry = browser_mut(app).threads.entry(thread.clone()).or_default();
    entry.tabs.open_own(session);
    entry.blank = false;
}

/// Forgets the page of a closed tab.
pub fn end(app: &mut App, tab: &str) {
    let web = &mut browser_mut(app).web;
    web.live.end(tab);
    web.views.remove(tab);
}

/// The panel came on screen in the window whose turn it is.
pub fn shown_in(app: &mut App) {
    let window = app.window().cloned();
    browser_mut(app).web.window = window;
}

pub fn is_shown_in_this_window(app: &App) -> bool {
    browser(app).web.window.as_ref() == app.window()
}

/// The page on screen, when it is one of these.
pub fn shown(app: &App) -> Option<&WebView> {
    let tab = browser(app).tab().filter(|tab| tab.is_own())?;
    let web = &browser(app).web;
    let view = web.views.get(&tab.tab_id)?;
    (view.window == web.window).then_some(&view.page)
}

/// Starts the page of the tab on screen, unless it runs already.
pub fn settle(app: &mut App) {
    let tab = browser(app).tab().filter(|tab| tab.is_own());
    let wanted = tab.map(|tab| (tab.tab_id.clone(), tab.url().unwrap_or_default().to_owned()));
    let profile = tab.map(|tab| profile(app, tab.profile_id.as_deref())).unwrap_or_default();
    let state = browser_mut(app);
    let next = wanted.as_ref().map(|(tab, _)| tab);
    if state.web.shown.as_ref() != next {
        if let Some(old) = state.web.shown.take() {
            state.web.live.leave(&old);
            if let Some(view) = state.web.views.get_mut(&old) {
                view.screenshots.clear();
            }
        }
        state.web.shown = next.cloned();
        state.web.find = Find::default();
        (state.annotation, state.error_details) = (None, false);
        state.device = Default::default();
    }
    let (Some((tab, url)), Some(thread)) = (wanted, state.shown.clone()) else {
        return;
    };
    if let Room::InPlaceOf(other) = state.web.live.enter(&tab, true) {
        state.web.views.remove(other.as_str());
    }
    let window = browser(app).web.window.clone();
    if browser(app).web.views.get(&tab).is_some_and(|view| view.window == window) {
        return;
    }
    let content = Content::Browser(t3_web_view::Browser { url, profile });
    let hears = hears(&thread, &tab);
    let page = app.within(window.as_ref(), |app| WebView::new(app, content, hears));
    if let Some(page) = page {
        browser_mut(app).web.views.insert(tab, View::new(page, window));
    }
}

fn profile(app: &App, id: Option<&str>) -> Profile {
    match id {
        None | Some("default") => Profile::Main,
        Some(id) if state::is_incognito(app, Some(id)) => Profile::Private(id.into()),
        Some(id) => Profile::Named(id.into()),
    }
}

#[cfg(any(target_os = "macos", windows))]
pub fn clear_profile(
    app: &mut App,
    tx: &mut Tx,
    id: &str,
    remove: bool,
    done: impl Fn(bool) + 'static,
) {
    let profile = profile(app, Some(id));
    if remove && app.try_get::<state::Browser>().is_some() {
        close_profile(browser_mut(app), id);
        state::sync(app, tx);
    }
    t3_web_view::clear_profile(&profile, remove, done);
}

#[cfg(any(target_os = "macos", windows, test))]
fn named_destination(profiles: &[client::BrowserProfile], id: &str) -> bool {
    if matches!(id, "" | "default" | "incognito") {
        return false;
    }
    let mut matches = profiles.iter().filter(|profile| profile.id == id);
    matches.next().is_some_and(|profile| profile.kind == client::BrowserProfileKind::Persistent)
        && matches.next().is_none()
}

/// An unknown local policy or a missing profile must never fall back to the default store.
#[cfg(any(target_os = "macos", windows))]
pub fn can_import(app: &App, id: &str) -> bool {
    if !named_destination(&client::settings(app).browser_profiles, id)
        || !t3_web_view::keeps_named_profiles()
    {
        return false;
    }
    let Some(local) =
        t3_backend::connections(app).find(|c| c.kind == t3_backend::ConnectionKind::Local)
    else {
        return false;
    };
    let Some(env) = local.environment.as_deref() else { return false };
    if !app.environments.contains_key(env) {
        return false;
    }
    let Some(config) = t3_prefs::server::config(app, env) else { return false };
    import_allowed(config.get("managedPolicy"))
}

#[cfg(any(target_os = "macos", windows, test))]
fn import_allowed(policy: Option<&Value>) -> bool {
    let Some(policy) = policy else { return true };
    let Some(policy) = policy.as_object() else { return false };
    let Some(limits) = policy.get("limits") else { return true };
    let Some(limits) = limits.as_object() else { return false };
    limits.get("browserCookieImport").is_none_or(|allowed| allowed == true)
}

/// The browsers installed on this computer that can be imported from, with their profiles.
pub fn import_sources() -> Vec<t3_browser_import::Source> {
    t3_browser_import::installed_sources()
}

/// What an import wrote into a profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    pub imported: usize,
    pub skipped: usize,
}

/// Reads a source browser's cookies on a background thread (the Keychain prompt and SQLite read can
/// block), then writes them into the profile's jar on the UI thread. `done` hears the outcome.
#[cfg(any(target_os = "macos", windows))]
pub fn import_cookies(
    app: &mut App,
    tx: &mut Tx,
    profile_id: &str,
    source_id: &str,
    source_profile_dir: &str,
    done: impl Fn(&mut App, &mut Tx, Result<ImportSummary, t3_browser_import::ImportError>)
    + Send
    + Sync
    + 'static,
) {
    use t3_browser_import::ImportError::DestinationUnavailable;
    let Some(handle) = app.handle.clone().filter(|_| can_import(app, profile_id)) else {
        return done(app, tx, Err(DestinationUnavailable));
    };
    let window = app.window().cloned();
    let profile_id = profile_id.to_owned();
    let source_id = source_id.to_owned();
    let source_dir = source_profile_dir.to_owned();
    let done = std::sync::Arc::new(done);
    std::thread::spawn(move || {
        let outcome = t3_browser_import::import(&source_id, &source_dir);
        let inject_handle = handle.clone();
        handle.update(move |app: &mut App, tx: &mut Tx| {
            // A system prompt can outlive the initiating window or a change in policy.
            let open = app.within(window.as_ref(), |app| app.window() == window.as_ref());
            if !open || !can_import(app, &profile_id) {
                return (*done)(app, tx, Err(DestinationUnavailable));
            }
            let profile = Profile::Named(profile_id);
            let read = match outcome {
                Ok(read) => read,
                Err(error) => return (*done)(app, tx, Err(error)),
            };
            let total = read.undecryptable + read.cookies.len();
            let cookies: Vec<t3_web_view::Cookie> =
                read.cookies.into_iter().map(to_web_cookie).collect();
            let done = std::sync::Arc::clone(&done);
            t3_web_view::set_cookies(&profile, cookies, move |imported| {
                let done = std::sync::Arc::clone(&done);
                inject_handle.update(move |app: &mut App, tx: &mut Tx| {
                    let skipped = total.saturating_sub(imported);
                    (*done)(app, tx, Ok(ImportSummary { imported, skipped }));
                });
            });
        });
    });
}

#[cfg(any(target_os = "macos", windows))]
fn to_web_cookie(cookie: t3_browser_import::ImportedCookie) -> t3_web_view::Cookie {
    use t3_browser_import::SameSite;
    use t3_web_view::CookieSameSite;
    t3_web_view::Cookie {
        url: cookie.url,
        name: cookie.name,
        value: cookie.value,
        domain: cookie.domain,
        path: cookie.path,
        secure: cookie.secure,
        http_only: cookie.http_only,
        expiration: cookie.expiration,
        same_site: match cookie.same_site {
            SameSite::Unspecified => CookieSameSite::Unspecified,
            SameSite::NoRestriction => CookieSameSite::NoRestriction,
            SameSite::Lax => CookieSameSite::Lax,
            SameSite::Strict => CookieSameSite::Strict,
        },
    }
}

#[cfg(any(target_os = "macos", windows, test))]
fn close_profile(browser: &mut state::Browser, id: &str) {
    for thread in browser.threads.values_mut() {
        let tabs: Vec<_> = thread
            .tabs
            .visible()
            .filter(|tab| tab.is_own() && tab.profile_id.as_deref() == Some(id))
            .map(|tab| tab.tab_id.clone())
            .collect();
        for tab in tabs {
            thread.tabs.remove(&tab);
            browser.web.live.end(&tab);
            browser.web.views.remove(&tab);
        }
    }
}

fn hear(app: &mut App, tx: &mut Tx, thread: &ThreadRef, tab: &TabId, event: Event) {
    let browser = browser_mut(app);
    let session = browser.threads.get_mut(thread).and_then(|entry| entry.tabs.own_mut(tab));
    let (Some(session), Some(view)) = (session, browser.web.views.get_mut(tab)) else {
        return;
    };
    match event {
        Event::State(now) => {
            view.last = now.clone();
            let before = session.nav_status.clone();
            if now.loading {
                session.nav_status = Nav::Loading { url: now.url, title: now.title };
            } else if !matches!(before, Nav::LoadFailed { .. }) {
                session.nav_status = Nav::Success { url: now.url, title: now.title };
            }
            settle_history(session, &view.last);
            let arrived = matches!(session.nav_status, Nav::Success { .. });
            if arrived && session.nav_status != before {
                remember(app, thread, tab);
            }
            state::sync(app, tx);
        }
        Event::Failed { url, message } => {
            session.nav_status = failure(url, message);
            settle_history(session, &view.last);
            state::sync(app, tx);
        }
        Event::Crashed => {
            session.nav_status = failure(view.last.url.clone(), "The page stopped working".into());
            state::sync(app, tx);
        }
        Event::OpenElsewhere(url) => {
            if url.starts_with("http:") || url.starts_with("https:") {
                let opener = session.clone();
                open(app, tx, thread, &url, Some(opener));
            } else if view.page.is_in_use() {
                // A page's script can press its own links, and must not start another app.
                t3_ui::open_link(app, tx, &url);
            }
        }
        Event::Popup(popup) => {
            let opener = session.clone();
            open_popup(app, tx, thread, &popup, opener);
        }
        // As in a browser, a page can only close a tab that another page opened.
        Event::Closed if session.opener_tab_id.is_none() => {}
        Event::Closed => {
            browser.threads.entry(thread.clone()).or_default().tabs.remove(tab);
            end(app, tab);
            state::sync(app, tx);
        }
        Event::Downloaded(path) => capture::downloaded(app, tx, thread.clone(), path),
        Event::DownloadFailed(name) => {
            state::failed(app, tx, "Could not download file", &name);
        }
        Event::Found(found) => {
            let find = &mut browser.web.find;
            find.found = (!find.query.text.is_empty()).then_some(found);
        }
        Event::Picture(request, png) => {
            if browser.shown.as_ref() != Some(thread) || browser.web.shown.as_ref() != Some(tab) {
                return;
            }
            let png = png.map(Into::into);
            if view.screenshots.remove(&request) {
                capture::save_screenshot(app, tx, thread.clone(), tab.clone(), png);
            } else if let Some(mark) = &mut browser.annotation
                && mark.request.as_ref() == Some(&request)
            {
                mark.request = None;
                annotate::pictured(app, tx, png);
            }
        }
        Event::Picked(request, found) => {
            if browser.shown.as_ref() == Some(thread) && browser.web.shown.as_ref() == Some(tab) {
                annotate::picked(app, tx, &request, found.as_ref());
            }
        }
        Event::Key(event) => {
            if let Some(on_key) = app.on_key {
                on_key(app, &event, tx);
            }
        }
        Event::Selection(..)
        | Event::Message(_)
        | Event::Loaded
        | Event::Gone(_)
        | Event::Escape
        | Event::Hovered(_) => tx.live_only(),
    }
}

/// A page that did not open is not in the web view's history: back means the one before it.
fn settle_history(session: &mut Session, last: &State) {
    let failed = matches!(session.nav_status, Nav::LoadFailed { .. });
    let covers = failed && !last.url.is_empty() && session.url() != Some(&last.url);
    session.can_go_back = last.can_go_back || covers;
    session.can_go_forward = last.can_go_forward;
}

fn failure(url: String, message: String) -> Nav {
    let description = message.trim_end_matches('.').to_owned();
    Nav::LoadFailed { url, title: String::new(), code: 0, description, download: None }
}

fn remember(app: &mut App, thread: &ThreadRef, tab: &TabId) {
    let session = browser(app).threads.get(thread).and_then(|entry| entry.tabs.get(tab));
    let Some((session, url)) = session.and_then(|session| Some((session, session.url()?))) else {
        return;
    };
    if !state::is_incognito(app, session.profile_id.as_deref()) {
        let (url, title) = (url.to_owned(), session.title().map(str::to_owned));
        history::visit(app, thread, &url, title);
    }
}

/// The tab on screen, when it is one of these.
pub fn tab_mut(app: &mut App) -> Option<&mut Session> {
    let tab = browser(app).tab()?.tab_id.clone();
    let browser = browser_mut(app);
    browser.threads.get_mut(browser.shown.as_ref()?)?.tabs.own_mut(&tab)
}

/// Draws the page, in its device's size when it has one.
pub fn view(app: &App, tab: &Session) -> El {
    let area = el()
        .key(PAGE)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .shrink()
        .clip_rounded(0.0)
        .fill(app.colors.canvas)
        .on_layout_tx(|app: &mut App, [_, _, width, height], tx| {
            state::measured(app, [width, height], tx.scale());
        });
    let (Some(page), Some(size)) = (shown(app), page_size(app)) else {
        return area;
    };
    let placed = Placed::new(browser(app).room, &tab.viewport, size);
    page.set_zoom(placed.scale(size)[0]);
    let host = el().key(tab.tab_id.to_string());
    let host = match toolbar::size(&tab.viewport) {
        None => host.absolute(0.0, 0.0).w_full().h_full(),
        Some(_) => host.absolute(placed.x, placed.y).size(placed.width, placed.height),
    };
    let dark = match tab.color_scheme.as_deref() {
        Some("light") => false,
        Some("dark") => true,
        _ => app.colors.is_dark(),
    };
    let marking = browser(app).annotation.as_ref();
    area.child(page.place(host, dark, app_shortcuts(app)))
        .children(marking.map(|it| annotate::overlay(app, it, placed, size)))
        .children(find_view(app))
}

/// How large the page thinks it is, once the panel has a size.
pub fn page_size(app: &App) -> Option<Size> {
    let tab = browser(app).tab().filter(|tab| tab.is_own())?;
    let browser = browser(app);
    let floats = browser.float().map(|_| browser.panel_room.unwrap_or(float::USUAL_ROOM));
    let room = floats.unwrap_or(browser.room);
    let [width, height] =
        toolbar::size(&tab.viewport).map_or(room, |size| size.map(|side| side as f32));
    let zoom = tab.zoom_factor.unwrap_or(1.0) as f32;
    let has_room = room.iter().all(|side| *side >= 1.0);
    has_room.then_some(Size { width: width / zoom, height: height / zoom })
}

/// Whether there is a page on screen to take a picture of.
pub fn is_drawn(app: &App) -> bool {
    let failed = |tab: &Session| matches!(tab.nav_status, Nav::LoadFailed { .. });
    shown(app).is_some() && !browser(app).tab().is_some_and(failed)
}

pub fn go_through_history(app: &mut App, tx: &mut Tx, delta: i32) {
    let failed = browser(app).tab().and_then(|tab| match &tab.nav_status {
        Nav::LoadFailed { url, .. } => Some((tab.tab_id.clone(), url.clone())),
        _ => None,
    });
    if let Some((tab, url)) = failed.filter(|_| delta < 0)
        && let Some(last) = browser(app).web.views.get(&tab).map(|view| view.last.clone())
        && last.url != url
        && let Some(session) = tab_mut(app)
    {
        session.nav_status = Nav::Success { url: last.url.clone(), title: last.title.clone() };
        settle_history(session, &last);
        return state::sync(app, tx);
    }
    if let Some(page) = shown(app) {
        if delta < 0 { page.back() } else { page.forward() }
    }
}

pub fn go(app: &mut App, url: &str) {
    if let Some(page) = shown(app) {
        page.open(url);
        page.focus();
    }
    if let Some(tab) = tab_mut(app) {
        tab.nav_status = Nav::Loading { url: url.into(), title: String::new() };
    }
}

pub fn reload(app: &mut App, fresh: bool) {
    let Some(page) = shown(app) else {
        return;
    };
    // The page before it is the one the web view would load again.
    match browser(app).tab().map(|tab| &tab.nav_status) {
        Some(Nav::LoadFailed { url, .. }) => page.open(url),
        _ => page.reload(fresh),
    }
}

/// Does what `preview.adjust` does on the server, if the tab on screen is one of these.
pub fn adjust(app: &mut App, change: &Value) -> bool {
    match change["clear"].as_str().zip(shown(app)) {
        Some(("cookies", page)) => page.clear(Stored::Cookies),
        Some((_, page)) => page.clear(Stored::Cache),
        None => {}
    }
    let Some(tab) = tab_mut(app) else {
        return false;
    };
    if let Some(scheme) = change["colorScheme"].as_str() {
        tab.color_scheme = Some(scheme.into());
    }
    tab.zoom_factor = change["zoomFactor"].as_f64().or(tab.zoom_factor);
    true
}

pub fn take_picture(app: &mut App, purpose: PictureFor) {
    let browser = browser_mut(app);
    let web = &mut browser.web;
    let Some(view) = web.shown.as_ref().and_then(|tab| web.views.get_mut(tab)) else { return };
    let request = t3_store::new_id();
    match purpose {
        PictureFor::Screenshot => {
            view.screenshots.insert(request.clone());
        }
        PictureFor::Annotation => {
            let Some(mark) = &mut browser.annotation else { return };
            mark.request = Some(request.clone());
        }
    }
    view.page.take_picture(request);
}

pub fn open_find(app: &mut App, tx: &mut Tx) {
    if is_drawn(app) {
        browser_mut(app).web.find.open = true;
        tx.focus_when_shown(format!("{FIND}-field"), false);
    }
}

pub fn find_for(app: &mut App, tx: &mut Tx, query: &str) {
    open_find(app, tx);
    browser_mut(app).web.find.query = TextEdit::new(query);
    find(app, false);
}

pub fn found(app: &App) -> Option<bool> {
    browser(app).web.find.found
}

fn find(app: &mut App, backwards: bool) {
    let query = browser(app).web.find.query.text.clone();
    if query.is_empty() {
        browser_mut(app).web.find.found = None;
    } else if let Some(page) = shown(app) {
        page.find(&query, backwards);
    }
}

pub fn close_find(app: &mut App) {
    browser_mut(app).web.find = Find::default();
    if let Some(page) = shown(app) {
        page.focus();
    }
}

/// Over the top right corner of the page.
fn find_view(app: &App) -> Option<El> {
    let state = Some(&browser(app).web.find).filter(|find| find.open)?;
    let count = match state.found {
        None => Count::Idle,
        Some(true) => Count::Found,
        Some(false) => Count::Matches { active: 0, total: 0 },
    };
    let bar = find_bar(FIND, t(app, "Find in page", &[]), &state.query)
        .on_edit(|app| &mut browser_mut(app).web.find.query)
        .on_change(|app, _| find(app, false))
        .on_step(|app, _, delta| find(app, delta < 0))
        .on_close(|app, _| close_find(app))
        .count(count)
        .build(app);
    let bar = el().grow(1.0).shrink().max_w(320.0).child(bar);
    let place = row().key("browser-find-place").justify_end().child(bar);
    Some(place.pin(Some(12.0), Some(8.0), Some(12.0), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(any(target_os = "macos", windows)))]
    #[test]
    fn a_late_picture_cannot_fill_a_new_annotation_or_follow_a_thread_switch() {
        let mut app = App::default();
        let host =
            rune::App::new(rune::AppSpec::new("test", (320.0, 240.0), App::default, |_, _| el()));
        app.handle = Some(host.handle());
        app.insert(state::Browser::default());
        t3_web_view::pretend();
        let thread = ThreadRef { environment: "local".into(), thread: "one".into() };
        let tab: TabId = "page".into();
        let browser = browser_mut(&mut app);
        browser.shown = Some(thread.clone());
        browser
            .threads
            .entry(thread.clone())
            .or_default()
            .tabs
            .open_own(Session { tab_id: tab.clone(), ..Default::default() });
        settle(&mut app);
        let mut tx = Tx::default();
        let mark = |app: &mut App| {
            browser_mut(app).annotation = Some(annotate::Annotation::default());
            take_picture(app, PictureFor::Annotation);
            state::browser(app).annotation.as_ref().unwrap().request.clone().unwrap()
        };
        let old = mark(&mut app);
        take_picture(&mut app, PictureFor::Screenshot);
        let new = mark(&mut app);
        hear(&mut app, &mut tx, &thread, &tab, Event::Picture(old, None));
        assert_eq!(state::browser(&app).annotation.as_ref().unwrap().request, Some(new));
        assert_eq!(state::browser(&app).web.views[&tab].screenshots.len(), 1);
        browser_mut(&mut app).shown = None;
        settle(&mut app);
        assert!(state::browser(&app).web.views[&tab].screenshots.is_empty());
        assert!(state::browser(&app).annotation.is_none());
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    #[test]
    fn a_popup_is_a_tab_that_gives_way_to_its_page_when_it_closes_itself() {
        let mut app = App::default();
        let host =
            rune::App::new(rune::AppSpec::new("test", (320.0, 240.0), App::default, |_, _| el()));
        app.handle = Some(host.handle());
        app.insert(state::Browser::default());
        t3_web_view::pretend();
        let thread = ThreadRef { environment: "local".into(), thread: "one".into() };
        let (page, mut tx): (TabId, _) = ("page".into(), Tx::default());
        browser_mut(&mut app).shown = Some(thread.clone());
        let own = |tab: &TabId, profile: &str| Session {
            tab_id: tab.clone(),
            profile_id: Some(profile.into()),
            ..Default::default()
        };
        let entry = browser_mut(&mut app).threads.entry(thread.clone()).or_default();
        entry.tabs.open_own(own(&"other".into(), "default"));
        entry.tabs.open_own(own(&page, "work"));
        settle(&mut app);
        hear(&mut app, &mut tx, &thread, &page, t3_web_view::pretend_popup());
        let popup = browser(&app).tab().unwrap().clone();
        assert_eq!(popup.opener_tab_id.as_ref(), Some(&page));
        assert_eq!(popup.profile_id.as_deref(), Some("work"));
        // Loading an address would cut the link to the page that opened it.
        assert!(shown(&app).unwrap().asked().is_empty());
        hear(&mut app, &mut tx, &thread, &popup.tab_id, Event::Closed);
        assert_eq!(browser(&app).tab().map(|tab| &tab.tab_id), Some(&page));
        assert!(!browser(&app).web.views.contains_key(&popup.tab_id));
    }

    #[test]
    fn policy_blocks_disabled_or_malformed_import_permissions() {
        use serde_json::json;
        assert!(import_allowed(None));
        assert!(import_allowed(Some(&json!({"limits": {}}))));
        assert!(import_allowed(Some(&json!({"limits": {"browserCookieImport": true}}))));
        for denied in [json!(false), json!("true"), Value::Null] {
            assert!(!import_allowed(Some(&json!({"limits": {"browserCookieImport": denied}}))));
        }
        assert!(!import_allowed(Some(&json!({"limits": []}))));
        assert!(!import_allowed(Some(&Value::Null)));
    }

    #[test]
    fn import_requires_one_existing_named_persistent_profile() {
        use client::{BrowserProfile, BrowserProfileKind};
        let mut work = BrowserProfile { id: "work".into(), ..Default::default() };
        assert!(named_destination(std::slice::from_ref(&work), "work"));
        assert!(!named_destination(&[], "work"));
        assert!(!named_destination(&[work.clone(), work.clone()], "work"));
        work.kind = BrowserProfileKind::Incognito;
        assert!(!named_destination(&[work], "work"));
        for id in ["", "default", "incognito"] {
            let reserved = BrowserProfile { id: id.into(), ..Default::default() };
            assert!(!named_destination(&[reserved], id));
        }
    }

    #[test]
    fn removing_a_profile_closes_its_tabs_even_in_hidden_threads() {
        let mut browser = state::Browser::default();
        for id in ["one", "two"] {
            let thread = ThreadRef { environment: "local".into(), thread: id.into() };
            let tabs = &mut browser.threads.entry(thread).or_default().tabs;
            for profile in ["keep", "remove"] {
                tabs.open_own(Session {
                    tab_id: format!("{id}-{profile}").into(),
                    profile_id: Some(profile.into()),
                    ..Default::default()
                });
            }
        }
        close_profile(&mut browser, "remove");
        for thread in browser.threads.values() {
            assert_eq!(thread.tabs.visible().count(), 1);
            assert_eq!(thread.tabs.active().unwrap().profile_id.as_deref(), Some("keep"));
        }
    }
}
