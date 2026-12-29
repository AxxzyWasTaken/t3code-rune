//! HTML files use the same isolated frame as an HTML message. A page can never
//! issue app commands, open links or ask for access to neighbouring files.

use std::collections::HashMap;

use rune::{Cx, El, col, el};
use t3_core::App;
use t3_web_view::{Content, Event, Framed, WebView};

use crate::asset::{self, Purpose};
use crate::{FileKey, OpenFile, TextFile, document, states};

#[derive(Default)]
pub struct Pages {
    next: u64,
    mounted: HashMap<String, Frame>,
}

struct Frame {
    turn: u64,
    view: Option<WebView>,
    loading: bool,
}

pub fn page(app: &App, cx: &mut Cx<App>, key: &FileKey, file: &OpenFile, text: &TextFile) -> El {
    let fallback = || {
        let Some(page) = &text.page else {
            let message = t3_prefs::t(app, "Could not load this page.", &[]);
            return states::failure(app, key, message, true);
        };
        let scroll = format!("{}:rendered:scroll", key.id());
        let width =
            cx.layout_size(&scroll).map_or(760.0, |[wide, _]| (wide - 48.0).clamp(1.0, 760.0));
        document(scroll, el().w(width).child(page.draw(app, width, 1.0)))
    };
    // The signed URL reads from disk. Never load the old file over a pending edit.
    if !t3_web_view::frames_supported() || file.has_draft() {
        return fallback();
    }
    let window = app.window().map(|id| id.to_string()).unwrap_or_default();
    let id = format!("{}:html:{window}:{}", key.id(), file.request);
    let (shown, hidden, key) = (id.clone(), id.clone(), key.clone());
    let host = el().w_full().grow(1.0).min_h(0.0);
    let frame = app.get::<Pages>().mounted.get(&id);
    let content = match frame.and_then(|frame| frame.view.as_ref()) {
        Some(view) => view.place(host, app.colors.is_dark(), std::rc::Rc::new(|_| false)),
        None if frame.is_none_or(|frame| frame.loading) => states::loading(app),
        None => fallback(),
    };
    col()
        .key(id)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_mount(move |app: &mut App, _| open(app, &key, &shown))
        .on_unmount(move |app: &mut App, _| {
            app.get_mut::<Pages>().mounted.remove(&hidden);
        })
        .child(content)
}

fn open(app: &mut App, key: &FileKey, id: &str) {
    let Some(file) = app.get::<crate::Files>().file(key) else { return };
    let thread = file.thread.clone();
    let pages = app.get_mut::<Pages>();
    pages.next += 1;
    let turn = pages.next;
    pages.mounted.insert(id.into(), Frame { turn, view: None, loading: true });
    let (id, title) = (id.to_owned(), key.name().to_owned());
    asset::create(app, &thread, key, Purpose::Page, move |app, _, result| {
        let Some(frame) = app.get_mut::<Pages>().mounted.get_mut(&id).filter(|f| f.turn == turn)
        else {
            return;
        };
        frame.loading = false;
        let Ok(asset) = result else { return };
        let page = framed(asset.url, title);
        let name = id.clone();
        let view = WebView::new(app, Content::Framed(page), move |app, _, event| {
            if matches!(
                event,
                Event::Failed { .. } | Event::Crashed | Event::Gone(_) | Event::Closed
            ) && let Some(frame) = app.get_mut::<Pages>().mounted.get_mut(&name)
                && frame.turn == turn
            {
                frame.view = None;
            }
        });
        if let Some(frame) = app.get_mut::<Pages>().mounted.get_mut(&id) {
            frame.view = view;
        }
    });
}

fn framed(url: String, title: String) -> Framed {
    Framed {
        url: format!("{url}#t3-inert-links"),
        title,
        permissions: Default::default(),
        proof: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_frame_keeps_the_signed_url_without_tool_privileges() {
        let page = framed("https://example.com/page?signature=abc".into(), "index.html".into());
        assert_eq!(page.url, "https://example.com/page?signature=abc#t3-inert-links");
        assert_eq!(page.permissions, Default::default());
        assert!(page.proof.is_none());
    }
}
