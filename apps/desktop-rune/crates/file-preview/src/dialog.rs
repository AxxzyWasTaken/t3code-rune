//! A chat link opens the same document and draft as a tab, without selecting it in the tree.

use rune::{Cx, El, Tx, col, el, row, text};
use t3_core::{
    App, Slot,
    intent::{Navigate, OpenPanel, Panel},
};
use t3_markdown::PreviewFile;
use t3_prefs::t;
use t3_ui::{Button, ButtonKind, ButtonSize, Icon, font};

#[derive(Default)]
struct Dialog(Option<PreviewFile>);

pub fn register(app: &mut App) {
    app.insert_per_window::<Dialog>();
    app.on::<PreviewFile>(|app, tx, file| {
        if let Some(line) = file.line {
            crate::reveal(app, tx, &file.thread, &file.path, line);
        }
        app.get_mut::<Dialog>().0 = Some(file.clone());
        tx.animated();
    });
    app.on::<Navigate>(|app, tx, _| close(app, tx));
    app.on::<OpenPanel>(|app, tx, open| {
        if app.get::<Dialog>().0.as_ref().is_some_and(|file| file.thread == open.thread) {
            close(app, tx);
        }
    });
    app.fill(Slot::Overlay("chat-file"), view);
}

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(file) = app.get_mut::<Dialog>().0.take() {
        crate::flush(app, &file.thread, &file.path);
        tx.animated();
    }
}

fn open_panel(app: &mut App, tx: &mut Tx) {
    let Some(file) = app.get::<Dialog>().0.clone() else { return };
    app.emit(
        tx,
        OpenPanel { thread: file.thread, panel: Panel::File { path: file.path, line: file.line } },
    );
}

fn view(app: &App, cx: &mut Cx<App>) -> El {
    let Some(file) = &app.get::<Dialog>().0 else { return el().absolute(0.0, 0.0) };
    let name = crate::kind::file_name(&file.path);
    let title = text(name.to_owned())
        .font(font::ROW_MEDIUM)
        .color(app.colors.text)
        .truncate()
        .grow(1.0)
        .min_w(0.0)
        .help(file.path.clone());
    let panel = Button::new(t(app, "Open in panel", &[]))
        .key("file-open-panel")
        .lead(Icon::PanelRight)
        .kind(ButtonKind::Ghost)
        .size(ButtonSize::Sm)
        .on_press(open_panel)
        .build(app);
    let dismiss = Button::icon(Icon::X, t(app, "Close", &[]))
        .key("file-close")
        .size(ButtonSize::Sm)
        .on_press(close)
        .build(app);
    let bar = row()
        .w_full()
        .h(44.0)
        .items_center()
        .pl(16.0)
        .pr(8.0)
        .gap(6.0)
        .child(title)
        .child(panel)
        .child(dismiss);
    let page = match crate::locate(app, &file.thread, &file.path) {
        Some(key) => crate::page(app, cx, &file.thread, key, true),
        None => crate::states::loading(app),
    };
    let body = col()
        .w_full()
        .h_full()
        .child(bar)
        .child(el().w_full().h(1.0).fill(app.colors.hairline))
        .child(el().w_full().grow(1.0).min_h(0.0).child(page));
    t3_ui::page_dialog(app, cx, "chat-file", name, body, close)
}
