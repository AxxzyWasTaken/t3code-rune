//! What happens when something in a message is clicked.

use rune::{Cx, El, Tx, el};
use rune_kit::{ImageZoom, Preview};
use serde_json::json;
use t3_core::intent::{Navigate, OpenPanel, OpenPicture, Panel};
use t3_core::{App, Route, ThreadRef};
use t3_prefs::client::BrowserLinkTarget;
use t3_prefs::client::settings;
use t3_prefs::t;
use t3_ui::{Icon, Menu, MenuItem, Toast};

use crate::links::{self, Change, Target};
use crate::paths::{self, FileLink};
use crate::state::{LinkMenu, State, Viewer};
use crate::style;
use crate::view::Look;

const LINK_MENU: &str = "markdown-link";
/// How wide an enlarged diagram may spread before it is laid out in more rows.
const DIAGRAM_WIDTH: f32 = 1200.0;
const DIAGRAM_EDGE: f32 = 24.0;
/// What the preview keeps free above and below, for its bar.
const VIEWER_BAND: f32 = 44.0;

/// The folder a thread works in.
pub fn root(app: &App, thread: Option<&ThreadRef>) -> Option<String> {
    let thread = thread?;
    let store = app.try_get::<t3_store::Store>()?;
    let shown = store.thread(thread)?;
    shown.worktree_path.as_ref().map(|path| path.to_string()).or_else(|| {
        let project = store.project(&thread.environment, &shown.project_id)?;
        Some(project.workspace_root.to_string())
    })
}

pub fn follow(app: &mut App, tx: &mut Tx, look: &Look, href: &str) {
    let thread = look.thread.as_ref();
    match links::target(href) {
        Target::File(file) | Target::NamedFile(file) => {
            let Some(thread) = thread else { return };
            let root = root(app, Some(thread));
            let path = paths::relative_to(&file.path, root.as_deref()).to_owned();
            open_file(app, tx, thread, path, file.line, look.message);
        }
        Target::Thread(thread) => app.emit(tx, Navigate(Route::Thread(thread))),
        Target::Image(source) => enlarge(app, tx, look, &source, ""),
        Target::Fragment(name) => tx.scroll_into_view(place(&look.key, &name)),
        Target::Web(url) => web(app, tx, thread, &url),
    }
}

pub fn web(app: &mut App, tx: &mut Tx, thread: Option<&ThreadRef>, url: &str) {
    let Some(thread) = thread else { return t3_ui::open_link(app, tx, url) };
    if let Some(panel) = links::workflow_run(url) {
        return show(app, tx, thread, panel);
    }
    let change = links::change(url);
    if change.is_some() && (tx.mods().cmd || tx.mods().ctrl) {
        return t3_ui::open_link(app, tx, url);
    }
    let environment = thread.environment.clone();
    match change.filter(|_| settings(app).pull_request_links_open_in_app) {
        Some(Change::PullRequest) => {
            show(app, tx, thread, Panel::PullRequest { environment, url: url.to_owned() });
        }
        Some(Change::Issue) => {
            show(app, tx, thread, Panel::Issue { environment, url: url.to_owned() });
        }
        None if in_app(url) && settings(app).browser_link_target == BrowserLinkTarget::App => {
            show(app, tx, thread, Panel::Browser { url: Some(url.to_owned()) });
        }
        None => t3_port_forward::open_link(app, tx, &environment, url),
    }
}

/// Opens what `#12` names. GitHub writes pull requests as issues too, so its server says which.
pub fn reference(app: &mut App, tx: &mut Tx, thread: Option<&ThreadRef>, url: &str) {
    if tx.mods().cmd || tx.mods().ctrl {
        return web(app, tx, thread, url);
    }
    let asked = thread.filter(|_| settings(app).pull_request_links_open_in_app).and_then(|it| {
        let project = app.try_get::<t3_store::Store>()?.thread(it)?.project_id.clone();
        let (host, repository, number) = links::bare_issue(url)?;
        let which = json!({
            "projectId": project, "host": host, "repository": repository, "number": number,
        });
        Some((it.clone(), which))
    });
    let Some((thread, which)) = asked else { return web(app, tx, thread, url) };
    let url = url.to_owned();
    let environment = thread.environment.clone();
    app.call(&environment, "pullRequests.preview", which, move |app, tx, reply| {
        let found = reply.ok().and_then(|found| Some(found.get("url")?.as_str()?.to_owned()));
        web(app, tx, Some(&thread), &found.unwrap_or(url));
    });
}

fn in_app(url: &str) -> bool {
    links::web_host(url).is_some()
}

fn show(app: &mut App, tx: &mut Tx, thread: &ThreadRef, panel: Panel) {
    app.emit(tx, OpenPanel { thread: thread.clone(), panel });
}

fn open_file(
    app: &mut App,
    tx: &mut Tx,
    thread: &ThreadRef,
    path: String,
    line: Option<u32>,
    message: bool,
) {
    if message
        && settings(app).file_link_open_target == t3_prefs::client::FileLinkTarget::Dialog
        && path != "."
        && !path.ends_with(['/', '\\'])
    {
        app.emit(tx, crate::PreviewFile { thread: thread.clone(), path, line });
    } else {
        show(app, tx, thread, Panel::File { path, line });
    }
}

/// The key of a heading or footnote a link in message `key` can point at.
pub fn place(key: &str, name: &str) -> String {
    format!("{key}#{}", name.to_lowercase())
}

pub fn enlarge(app: &mut App, tx: &mut Tx, look: &Look, source: &str, alt: &str) {
    let thread = look.thread.as_ref();
    let key = look.picture_key(source);
    let Some(image) = look.media.get(&key) else {
        return;
    };
    let Some(from) = links::image_source(source, root(app, thread).as_deref()) else { return };
    let file = from.file_name();
    let name = if file.is_empty() { alt.to_owned() } else { file };
    let picture = OpenPicture { thread: thread.cloned(), name, from, image };
    if let Some((environment, resource)) = look.media.upload(&key) {
        app.emit(tx, crate::OpenUpload { picture, environment, resource });
    } else {
        app.emit(tx, picture);
    }
}

pub fn enlarge_diagram(app: &mut App, diagram: String) {
    app.get_mut::<State>().viewer = Some(Viewer { zoom: ImageZoom::new(), diagram });
}

pub fn link_menu(
    app: &mut App,
    tx: &mut Tx,
    thread: Option<&ThreadRef>,
    href: &str,
    point: [f32; 2],
) {
    if matches!(links::target(href), Target::Fragment(_) | Target::Image(_) | Target::Thread(_)) {
        return;
    }
    app.get_mut::<State>().menu = Some(LinkMenu { href: href.to_owned(), thread: thread.cloned() });
    t3_ui::open_menu_at(app, tx, LINK_MENU, point);
}

fn fill(app: &App, open: &LinkMenu, menu: Menu) -> Menu {
    let thread = open.thread.clone();
    match links::target(&open.href) {
        Target::File(file) | Target::NamedFile(file) => file_items(app, thread, file, menu),
        Target::Web(url) => web_items(app, thread, url, menu),
        _ => menu,
    }
}

fn file_items(app: &App, thread: Option<ThreadRef>, file: FileLink, menu: Menu) -> Menu {
    let root = root(app, thread.as_ref());
    let relative = paths::relative_to(&file.path, root.as_deref()).to_owned();
    let full = match &root {
        Some(root) if !paths::is_absolute(&file.path) => paths::join(root, &file.path),
        _ => file.path,
    };
    let reveal = full.clone();
    let menu = match thread {
        Some(thread) if paths::is_absolute(&full) => menu
            .item(
                MenuItem::new(t!(app, "Reveal in file manager"))
                    .icon(Icon::FolderOpen)
                    .on_select(move |app, _| reveal_file(app, &thread, &reveal)),
            )
            .separator(),
        _ => menu,
    };
    let copy = |label: String, path: String| {
        MenuItem::new(label).icon(Icon::Copy).on_select(move |_, tx| t3_ui::copy(tx, path.clone()))
    };
    menu.item(copy(t!(app, "Copy relative path"), relative))
        .item(copy(t!(app, "Copy full path"), full))
}

fn reveal_file(app: &App, thread: &ThreadRef, path: &str) {
    let how = json!({ "cwd": path, "editor": "file-manager", "position": {}, "reveal": true });
    let failed = t!(app, "Unable to reveal file");
    app.call(&thread.environment, "shell.openInEditor", how, move |app, tx, reply| match reply {
        Ok(_) => tx.live_only(),
        Err(error) => {
            t3_ui::toast(app, tx, Toast::error(failed).description(error.to_string()));
        }
    });
}

fn web_items(app: &App, thread: Option<ThreadRef>, url: String, menu: Menu) -> Menu {
    let environment = thread.as_ref().map(|thread| thread.environment.clone());
    let menu = match thread.filter(|_| in_app(&url)) {
        Some(thread) => {
            let url = url.clone();
            menu.item(
                MenuItem::new(t!(app, "Open in integrated browser")).icon(Icon::Globe).on_select(
                    move |app, tx| {
                        show(app, tx, &thread, Panel::Browser { url: Some(url.clone()) });
                    },
                ),
            )
        }
        None => menu,
    };
    let outside = url.clone();
    menu.item(MenuItem::new(t!(app, "Open in system browser")).icon(Icon::ExternalLink).on_select(
        move |app, tx| match &environment {
            Some(environment) => t3_port_forward::open_link(app, tx, environment, &outside),
            None => t3_ui::open_link(app, tx, &outside),
        },
    ))
    .item(
        MenuItem::new(t!(app, "Copy Link"))
            .icon(Icon::Copy)
            .on_select(move |_, tx| t3_ui::copy(tx, url.clone())),
    )
}

/// Menus and the enlarged diagram, which any message can open.
pub fn overlay(app: &App, cx: &mut Cx<App>) -> El {
    let state = app.get::<State>();
    let mut layer = el().absolute(0.0, 0.0);
    if let Some(open) = &state.menu {
        layer =
            layer.child(t3_ui::context_menu(app, LINK_MENU, el(), |menu| fill(app, open, menu)));
    }
    if let Some(open) = &state.table {
        layer = layer.child(crate::table::menu(app, cx, open));
    }
    if let Some(shot) = &state.picture {
        layer = layer.child(crate::picture::draw(app, shot));
    }
    if let Some(viewer) = &state.viewer
        && let Some(preview) = preview(app, cx, viewer)
    {
        app.popups(|popups| popups.push(preview));
    }
    layer
}

fn zoom(app: &mut App) -> &mut ImageZoom {
    let state = app.get_mut::<State>();
    match &mut state.viewer {
        Some(viewer) => &mut viewer.zoom,
        None => &mut state.spare,
    }
}

fn preview(app: &App, cx: &mut Cx<App>, viewer: &Viewer) -> Option<El> {
    let style = style::style(app, style::BODY, app.colors.text_prose);
    let drawing = rune_kit::mermaid::drawing(&viewer.diagram, &style, DIAGRAM_WIDTH)?;
    let [w, h] = drawing.size;
    let size = [w + 2.0 * DIAGRAM_EDGE, h + 2.0 * DIAGRAM_EDGE];
    // The preview measures later in this call, too late to scale the drawing by.
    let window = viewer.zoom.measured_size().unwrap_or_default();
    let (_, fitted) = viewer.zoom.measure(window, size, VIEWER_BAND);
    let scale = fitted[0] / size[0] * viewer.zoom.scale();
    let edge = DIAGRAM_EDGE * scale;
    let inner = el().absolute(edge, edge).size(w, h).scale(scale).origin(0.0, 0.0);
    let card = el().radius(12.0).fill(style::code_fill(&app.colors));
    let content = card.child(inner.child(drawing.el));
    if viewer.zoom.gliding()
        && let Some(handle) = &app.handle
    {
        handle.update(|app: &mut App, tx: &mut Tx| {
            zoom(app).poll(tx.clock(), tx);
        });
    }
    let preview = Preview::new(zoom, size, content)
        .on_close(|app: &mut App, _| app.get_mut::<State>().viewer = None)
        .label(t!(app, "Mermaid diagram"))
        .labels(t!(app, "Zoom out"), t!(app, "Fit image"), t!(app, "Zoom in"), t!(app, "Close"))
        .bar_fill(app.colors.overlay)
        .build_auto(&viewer.zoom, &app.kit, cx.is_reduced_motion());
    // The preview fills whatever holds it, and the popup layer has no size of its own.
    let window = el().key("markdown-viewer").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    Some(window.fill(app.kit.c.scrim).transition(rune::Transition::opacity()).child(preview))
}

#[cfg(test)]
mod tests {
    use super::*;
    use t3_prefs::client::{self, FileLinkTarget};

    #[test]
    fn chat_previews_files_at_the_requested_line_until_the_panel_is_preferred() {
        let mut app = App::default();
        let dir = std::env::temp_dir().join(format!("file-link-{}", t3_store::new_id()));
        t3_prefs::register_in(&mut app, &dir);
        let mut tx = Tx::default();
        let thread = ThreadRef { environment: "local".into(), thread: "chat".into() };
        app.insert(Vec::<Panel>::new());
        app.on::<OpenPanel>(|app, _, open| app.get_mut::<Vec<Panel>>().push(open.panel.clone()));
        app.on::<crate::PreviewFile>(|app, _, file| app.insert(file.clone()));
        open_file(&mut app, &mut tx, &thread, "src/main.rs".into(), Some(19), true);
        let preview = app.get::<crate::PreviewFile>();
        assert_eq!(preview.thread, thread);
        assert_eq!(preview.path, "src/main.rs");
        assert_eq!(preview.line, Some(19));
        assert!(app.get::<Vec<Panel>>().is_empty());
        open_file(&mut app, &mut tx, &thread, "src/".into(), None, true);
        open_file(&mut app, &mut tx, &thread, "from-doc.rs".into(), None, false);
        client::update(&mut app, &mut tx, |settings| {
            settings.file_link_open_target = FileLinkTarget::Panel
        });
        open_file(&mut app, &mut tx, &thread, "src/main.rs".into(), Some(19), true);
        assert_eq!(
            app.get::<Vec<Panel>>(),
            &[
                Panel::File { path: "src/".into(), line: None },
                Panel::File { path: "from-doc.rs".into(), line: None },
                Panel::File { path: "src/main.rs".into(), line: Some(19) },
            ]
        );
        t3_prefs::flush(&app);
        let _ = std::fs::remove_dir_all(dir);
    }
}
