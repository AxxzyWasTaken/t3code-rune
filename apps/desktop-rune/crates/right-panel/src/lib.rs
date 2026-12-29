//! The panel on the right of a thread: its tabs, size and place in the window. Other crates draw
//! what is inside a tab. Open one with [`t3_core::intent::OpenPanel`].

mod add;
mod drag;
mod frame;
mod linked;
mod page_notes;
mod reopen;
mod state;
mod subagents;
mod tabs;
mod thread_pane;
mod titles;

use std::collections::HashMap;

use rune::{Cx, Spring, Tx};
use t3_core::intent::{Navigate, OpenPanel};
use t3_core::{App, ChatPane, Route, Slot, Split, ThreadRef};
use t3_prefs::{keys, ui_state};

pub use frame::{Drawer, HALF_WIDTH, drawer, drawer_width, leaves_card};
use state::{Surface, Tabs};

const THREADS: &str = "rightPanel.thread.";
const WIDTH: &str = "rightPanel.width";
const SPLIT_WIDTH: &str = "rightPanel.splitWidth";

struct RightPanel {
    /// By `environment:thread`. Threads without tabs or an open panel are left out.
    threads: HashMap<String, Tabs>,
    /// As the person left it; a narrow window shows less without changing it.
    width: f32,
    /// The same beside a split view, where there is less to share.
    split_width: f32,
}

/// The panel as one window has it on screen.
#[derive(Default)]
struct Shown {
    focused: bool,
    deleting: std::collections::HashSet<ThreadRef>,
    /// Tabs picked with a shift click, to close or move together.
    selected: Vec<String>,
    dragging: Option<tabs::Dragging>,
    rename: Option<rune::TextEdit>,
    strip: tabs::Strip,
    widths: frame::Widths,
    /// The row of the empty panel's list that Enter opens.
    highlight: Option<char>,
}

pub fn register(app: &mut App) {
    let saved: Vec<String> = ui_state::keys(app, THREADS).map(str::to_owned).collect();
    let threads = saved.into_iter().filter_map(|key| {
        let tabs = ui_state::get(app, &key)?;
        Some((key[THREADS.len()..].to_owned(), tabs))
    });
    let threads = threads.collect();
    let width = ui_state::get(app, WIDTH).unwrap_or(frame::DEFAULT_WIDTH);
    let split_width = ui_state::get(app, SPLIT_WIDTH).unwrap_or(frame::SPLIT_DEFAULT_WIDTH);
    app.insert(RightPanel { threads, width, split_width });
    app.insert_per_window::<Shown>();
    reopen::register(app);
    page_notes::register(app);
    app.fill(Slot::RightPanel, frame::docked);
    app.fill(Slot::Overlay("right-panel"), frame::sheet);
    app.on::<OpenPanel>(|app, tx, open| {
        let (owner, surface) = destination(app, &open.thread, (&open.panel).into());
        show(app, tx, &owner, surface);
    });
    app.on::<t3_preview::Revealed>(|app, tx, page| {
        let (owner, surface) = destination(app, &page.thread, Surface::Browser);
        let known = tabs(app, &owner).filter(|tabs| tabs.surface(&surface.id()).is_some());
        if known.is_some_and(|tabs| tabs.is_showing(&surface)) {
            return;
        }
        if known.is_some() && page.force {
            t3_preview::select_tab(app, tx, &page.thread, &page.tab);
            show(app, tx, &owner, surface);
        } else {
            t3_preview::float(app, tx, &owner, &page.thread, &page.tab);
        }
    });
    app.on::<t3_preview::FloatRequested>(|app, tx, asked| {
        let owner = panel_owner(app, &asked.0);
        update(app, tx, &owner, Tabs::hide);
        t3_preview::float_current(app, tx, &owner, &asked.0);
    });
    app.on::<t3_files::PreviewFile>(|app, tx, file| {
        let surface = Surface::File { path: file.path.clone() };
        let (owner, surface) = destination(app, &file.thread, surface);
        // The outgoing preview may have been edited in another chat sharing this folder.
        let keep = preview_has_draft(app, &owner);
        let pending = t3_file_preview::is_pending(app, &file.thread, &file.path);
        update(app, tx, &owner, |tabs| {
            if keep {
                tabs.preview = None;
            }
            if pending { tabs.show(surface) } else { tabs.preview(surface) }
        });
    });
    app.on::<t3_file_preview::Editing>(|app, tx, editing| {
        let owner = panel_owner(app, &editing.0);
        if preview_has_draft(app, &owner) {
            update(app, tx, &owner, |tabs| tabs.preview = None);
        }
    });
    app.on::<t3_branch::DraftMoved>(|app, tx, moved| {
        // The draft keeps its id, but a relative path now names a different file.
        update(app, tx, &moved.from, |tabs| {
            if matches!(tabs.active(), Some(Surface::File { .. })) {
                let open = tabs.open;
                tabs.show(Surface::Files);
                tabs.open = open;
            }
            tabs.preview = None;
            tabs.surfaces.retain(|tab| !matches!(tab, Surface::File { .. }));
        });
        if moved.from != moved.to
            && tabs(app, &moved.from).is_some_and(|tabs| tabs.is_showing(&Surface::Files))
        {
            update(app, tx, &moved.from, Tabs::hide);
            show(app, tx, &moved.to, Surface::Files);
        }
    });
    app.on_per_window::<Navigate>(|app, _, _| {
        let shown = app.get_mut::<Shown>();
        shown.selected.clear();
        shown.highlight = None;
        shown.dragging = None;
        shown.rename = None;
    });

    app.command("rightPanel.toggle", |app, tx| {
        if let Some(thread) = current(app) {
            toggle(app, tx, &thread);
        }
    });
    app.command("rightPanel.toggleMaximized", |app, tx| {
        if let Some(thread) = current(app) {
            update(app, tx, &thread, Tabs::toggle_maximized);
        }
    });
    app.command("rightPanel.new", |app, tx| {
        if current(app).is_some_and(|thread| is_open(app, &thread)) {
            add::open_menu(app, tx);
        }
    });
    app.command("rightPanel.close", |app, tx| {
        // Holding the key would otherwise empty the panel.
        if let Some(thread) = current(app).filter(|_| !tx.key_repeat()) {
            tabs::close_picked(app, tx, &thread);
        }
    });
    app.command("diff.toggle", |app, tx| toggle_surface(app, tx, Surface::Diff));
    app.command("preview.toggle", |app, tx| toggle_surface(app, tx, Surface::Browser));

    keys::when(app, "rightPanelOpen", |app, _| {
        current(app).is_some_and(|thread| is_open(app, &thread))
    });
    // The contents rather than the panel itself, as a sheet has only those.
    keys::when(app, "rightPanelFocus", |_, tx| tx.focus_within(keys::RIGHT_PANEL));
    keys::only_when(app, "rightPanel.close", |app, tx| {
        !tx.focus_within("sidebar") && current(app).is_some_and(|thread| is_open(app, &thread))
    });
    keys::only_when(app, "diff.toggle", |app, _| {
        current(app).is_some_and(|thread| tabs::has_project(app, &thread))
    });
    for command in ["rightPanel.toggle", "rightPanel.toggleMaximized", "preview.toggle"] {
        keys::only_when(app, command, |app, _| current(app).is_some());
    }
}

/// The thread whose panel is on screen, or would be. A split view has one panel beside both
/// halves, and it stays while they trade places.
fn current(app: &App) -> Option<ThreadRef> {
    let here = t3_composer::current(app)?;
    if is_open(app, &here) {
        return Some(here);
    }
    let other = Split::thread(app).filter(|other| is_open(app, other));
    Some(other.cloned().unwrap_or(here))
}

/// The other half of the split view a thread is in, on screen.
fn other_half(app: &App, thread: &ThreadRef) -> Option<ThreadRef> {
    let (here, other) = (t3_composer::current(app)?, Split::thread(app)?);
    if here == *thread {
        return Some(other.clone());
    }
    (other == thread).then_some(here)
}

/// The panel that stands beside or over a thread, which either half of a split view can own.
fn beside<'a>(app: &'a App, thread: &ThreadRef) -> Option<&'a Tabs> {
    let owner = other_half(app, thread).and_then(|_| current(app));
    tabs(app, owner.as_ref().unwrap_or(thread)).filter(|tabs| tabs.open)
}

fn preview_has_draft(app: &App, owner: &ThreadRef) -> bool {
    let Some(tabs) = tabs(app, owner) else { return false };
    let Some(preview) = tabs.preview.as_deref().and_then(|id| tabs.surface(id)) else {
        return false;
    };
    let source = preview.source();
    preview.file().is_some_and(|path| {
        t3_file_preview::is_pending(app, source.as_ref().unwrap_or(owner), path)
    })
}

/// Supplied by the tabs, whose bar runs over the panel and has its button while this is true.
pub struct ButtonAbove(pub fn(&App) -> bool);

fn has_button_above(app: &App) -> bool {
    app.try_get::<ButtonAbove>().is_some_and(|above| (above.0)(app))
}

/// Whether the panel has the keyboard, for the tab strip above the chat.
pub fn has_focus(app: &App) -> bool {
    app.try_get::<Shown>().is_some_and(|shown| shown.focused)
}

/// The panel is the only available pane while it covers the chats.
pub fn covers_chats(app: &App, thread: &ThreadRef) -> bool {
    is_maximized(app, thread) || app.get::<Shown>().widths.is_sheet()
}

/// Give the visible panel the keyboard without changing which chat owns it.
pub fn focus_panel(app: &App, tx: &mut Tx) {
    if let Some(owner) = current(app) {
        focus_active(app, tx, &owner);
    }
}

/// Whether the panel is open for a thread or, in a split view, for the other half.
pub fn is_open_beside(app: &App, thread: &ThreadRef) -> bool {
    beside(app, thread).is_some()
}

/// Whether the thread's panel is open, docked or as a sheet.
pub fn is_open(app: &App, thread: &ThreadRef) -> bool {
    tabs(app, thread).is_some_and(|tabs| tabs.open)
}

/// Whether the thread's panel is open beside or over the conversation, not as a sheet.
pub fn is_docked(app: &App, cx: &Cx<App>, thread: &ThreadRef) -> bool {
    beside(app, thread).is_some_and(|tabs| !frame::is_sheet(app, cx, tabs))
}

/// System links arrive in the main window, even when a pop-out has focus.
pub fn front_browser(app: &mut App) -> Option<ThreadRef> {
    let window = app.window_of(app.front_route()).cloned();
    app.within(window.as_ref(), |app| {
        let owner = current(app)?;
        let surface = tabs(app, &owner).filter(|tabs| tabs.open)?.active()?;
        surface.is_browser().then(|| surface.source().unwrap_or(owner))
    })
}

#[test]
fn incoming_links_follow_the_front_window_browser() {
    let mut app = App::default();
    let main = ThreadRef { environment: "local".into(), thread: "main".into() };
    let other = ThreadRef { environment: "local".into(), thread: "other".into() };
    let mut tabs = Tabs::default();
    tabs.show(Surface::Browser);
    app.insert(RightPanel {
        threads: HashMap::from([(storage_key(&main), tabs.clone()), (storage_key(&other), tabs)]),
        width: frame::DEFAULT_WIDTH,
        split_width: frame::SPLIT_DEFAULT_WIDTH,
    });
    app.route = Route::Thread(main.clone());
    let key = t3_core::WindowKey::from("popout");
    app.add_window(&mut Tx::default(), key.clone(), Route::Thread(other.clone()));
    app.within(Some(&key), App::set_front);
    assert_eq!(front_browser(&mut app), Some(other.clone()));
    assert_eq!(app.route, Route::Thread(main.clone()));
    app.get_mut::<RightPanel>().threads.get_mut(&storage_key(&other)).unwrap().hide();
    assert_eq!(front_browser(&mut app), None);
    app.set_front();
    assert_eq!(front_browser(&mut app), Some(main));
}

/// Whether the panel covers the conversation.
pub fn is_maximized(app: &App, thread: &ThreadRef) -> bool {
    beside(app, thread).is_some_and(|tabs| tabs.maximized)
}

/// Opens the file the panel shows in the preferred editor. False when it shows none, or one that
/// editor cannot open.
pub fn open_file_in_editor(app: &mut App, tx: &mut Tx) -> bool {
    let shown = current(app).and_then(|thread| {
        let surface = tabs(app, &thread).filter(|tabs| tabs.open)?.active()?;
        Some((surface.source().unwrap_or(thread), surface.file()?.to_owned()))
    });
    shown.is_some_and(|(thread, path)| t3_file_preview::open_in_editor(app, tx, &thread, &path))
}

/// Opens or closes the thread's panel. Its tabs stay.
pub fn toggle(app: &mut App, tx: &mut Tx, thread: &ThreadRef) {
    update(app, tx, thread, Tabs::toggle);
    focus_active(app, tx, thread);
}

/// The panel may belong to the other half of a split. Return to the chat that was active.
fn focus_active(app: &App, tx: &mut Tx, owner: &ThreadRef) {
    if let Some(tabs) = tabs(app, owner).filter(|tabs| tabs.open) {
        if let Some(id) = &tabs.active {
            tx.focus_when_shown(tabs::tab_key(id), false);
        } else {
            tx.focus_when_shown(add::LAUNCHER, false);
        }
    } else if let Some(thread) = t3_composer::current(app) {
        t3_composer::focus(app, tx, &thread);
    }
}

fn storage_key(thread: &ThreadRef) -> String {
    format!("{}:{}", thread.environment, thread.thread)
}

fn tabs<'a>(app: &'a App, thread: &ThreadRef) -> Option<&'a Tabs> {
    app.try_get::<RightPanel>()?.threads.get(&storage_key(thread))
}

fn panel_owner(app: &App, source: &ThreadRef) -> ThreadRef {
    if other_half(app, source).is_some() {
        // Beside the tabs that are open already, for whichever half that was.
        return current(app).filter(|owner| is_open(app, owner)).unwrap_or(source.clone());
    }
    let Some(main) = ChatPane::Main.thread(app) else { return source.clone() };
    // Follow links from the side chat and from a tab that has since replaced it.
    if ChatPane::Side.thread(app) == Some(source)
        || tabs(app, main)
            .filter(|tabs| tabs.open)
            .and_then(Tabs::active)
            .and_then(Surface::source)
            .as_ref()
            == Some(source)
    {
        main.clone()
    } else {
        source.clone()
    }
}

fn destination(app: &App, source: &ThreadRef, surface: Surface) -> (ThreadRef, Surface) {
    if matches!(surface, Surface::WorkflowRun { .. })
        && let Some(owner) = current(app)
    {
        return (owner, surface);
    }
    let owner = panel_owner(app, source);
    let surface = if owner == *source { surface } else { surface.in_chat(source) };
    (owner, surface)
}

fn show(app: &mut App, tx: &mut Tx, thread: &ThreadRef, surface: Surface) {
    let child = surface.child();
    // The other half has the only place for a second conversation.
    if let Some(child) = child.clone().filter(|_| Split::thread(app).is_some()) {
        return app.emit(tx, Navigate(Route::Thread(child)));
    }
    // A thread beside itself would only repeat what is already on screen.
    if child.as_ref() != Some(thread) {
        let review = matches!(surface, Surface::PullRequest { .. } | Surface::Issue { .. });
        update(app, tx, thread, |tabs| tabs.show(surface));
        if review && current(app).as_ref() == Some(thread) {
            focus_active(app, tx, thread);
        }
    }
}

fn toggle_surface(app: &mut App, tx: &mut Tx, surface: Surface) {
    if let Some(thread) = t3_composer::current(app)
        && (surface != Surface::Diff || tabs::has_project(app, &thread))
    {
        update(app, tx, &thread, |tabs| tabs.toggle_surface(surface));
    }
}

/// Every change to a thread's tabs goes through here, so it is saved and seen.
fn update(app: &mut App, tx: &mut Tx, thread: &ThreadRef, change: impl FnOnce(&mut Tabs)) {
    let toggled = apply(app, tx, thread, change);
    // The halves of a split view share one panel. Closed, it must not uncover another.
    if let Some(other) = other_half(app, thread).filter(|_| toggled) {
        apply(app, tx, &other, Tabs::hide);
    }
}

/// Whether the panel opened or closed.
fn apply(app: &mut App, tx: &mut Tx, thread: &ThreadRef, change: impl FnOnce(&mut Tabs)) -> bool {
    let key = storage_key(thread);
    let before = app.get::<RightPanel>().threads.get(&key).cloned().unwrap_or_default();
    let mut after = before.clone();
    change(&mut after);
    if after == before {
        return false;
    }
    if current(app).as_ref() == Some(thread) {
        let shown = app.get_mut::<Shown>();
        if after.active != before.active || !after.open {
            shown.selected.clear();
        } else {
            shown.selected.retain(|id| after.surface(id).is_some());
        }
        if !after.open || !after.surfaces.contains(&Surface::Device) {
            shown.rename = None;
        }
    }
    if let Some(active) = after.active.as_ref().filter(|_| after.active != before.active) {
        tx.scroll_into_view_in(tabs::STRIP, tabs::tab_key(active));
    }
    let empty = after.open && after.active().is_none();
    // The tab is still there, so its page can stay on screen over the chat.
    let closed_on = before.active().filter(|active| {
        before.open && !after.open && after.surfaces.contains(active) && active.is_browser()
    });
    let page = closed_on.map(|surface| surface.source().unwrap_or_else(|| thread.clone()));
    let toggled = after.open != before.open;
    let saved = format!("{THREADS}{key}");
    for closed in before.surfaces.iter().filter(|surface| !after.surfaces.contains(surface)) {
        if let Some(path) = closed.file() {
            t3_file_preview::flush(app, closed.source().as_ref().unwrap_or(thread), path);
        }
    }
    if after.is_blank() {
        app.get_mut::<RightPanel>().threads.remove(&key);
        ui_state::remove(app, &saved);
    } else {
        ui_state::set(app, &saved, &after);
        app.get_mut::<RightPanel>().threads.insert(key, after);
    }
    if let Some(page) = page {
        t3_preview::panel_closed(app, tx, thread, &page);
    }
    tx.animated();
    if toggled {
        // The conversation takes its new width at once. Its rows would overlap on the way there.
        tx.motion(Spring::NONE);
    }
    if empty {
        tx.focus_when_shown(add::LAUNCHER, false);
    }
    toggled
}
