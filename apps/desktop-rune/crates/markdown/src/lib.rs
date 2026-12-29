//! Streaming chat markdown: code blocks, tables, file links, media, math and mermaid.

mod attached;
mod chips;
mod code;
mod document;
mod emoji;
mod formats;
mod html;
mod inline;
mod links;
mod media;
mod open;
mod page;
mod paths;
mod picture;
mod plain;
mod references;
mod state;
mod style;
mod table;
mod view;

pub use attached::{Video, VideoPlayer};
pub use links::push_address;
pub use media::{OpenUpload, written_out};
pub use page::Page;
pub use plain::{comment_preview, plain_text};
use rune::{Cx, El, Tx};
use state::State;
pub use style::code_fill;
use t3_core::intent::{Connected, Navigate};
use t3_core::{App, Route, Slot, ThreadRef};
use t3_thread_find::Marks;
use view::Source;

pub fn register(app: &mut App) {
    let state = State::new(app);
    app.insert(state);
    app.on::<Connected>(|app, _, _| media::reconnected(app));
    app.on::<Navigate>(|app, _, Navigate(route)| {
        if !route.is_modal() {
            app.get::<State>().media.trim();
        }
    });
    app.fill(Slot::Overlay("markdown"), open::overlay);
}

/// Draws a message. `key` must be stable for the message, and `streaming` true while it grows.
/// File links open against `thread`.
///
/// A caller that caches the row in `rune::memo` must put [`revision`] in its version, or toggles
/// inside the message and pictures that arrive late will not show.
pub fn markdown(
    app: &App,
    cx: &mut Cx<App>,
    key: &str,
    text: &str,
    streaming: bool,
    thread: Option<&ThreadRef>,
) -> El {
    view::draw(app, cx, key, text, streaming, (thread, Source::Message), None)
}

/// What someone wrote in a pull request or issue, as its host shows it.
pub fn written_in(
    app: &App,
    cx: &mut Cx<App>,
    key: &str,
    text: &str,
    thread: Option<&ThreadRef>,
    page: &Page<'_>,
) -> El {
    view::draw(app, cx, key, text, false, (thread, Source::Page(page)), None)
}

/// [`written_in`] a temporary panel. Keep the parsed document, but release the view with the panel.
pub fn preview(
    app: &App,
    cx: &mut Cx<App>,
    key: &str,
    text: &str,
    thread: Option<&ThreadRef>,
    page: &Page<'_>,
) -> El {
    view::draw(app, cx, key, text, false, (thread, Source::Preview(page)), None)
}

/// A Markdown file in full. Its links and images start at `folder`, where the file is.
pub fn document(
    app: &App,
    cx: &mut Cx<App>,
    key: &str,
    text: &str,
    thread: Option<&ThreadRef>,
    folder: &str,
) -> El {
    let text = without_front_matter(text);
    view::draw(app, cx, key, text, false, (thread, Source::File(folder)), None)
}

/// The text after a leading block of YAML between `---` lines.
fn without_front_matter(text: &str) -> &str {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = body.split_inclusive('\n');
    if lines.next().is_none_or(|first| first.trim_end() != "---") {
        return text;
    }
    let mut end = body.find('\n').map_or(body.len(), |at| at + 1);
    for line in lines {
        end += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return &body[end..];
        }
    }
    text
}

/// [`markdown`] with what find looks for marked, and nothing folded that may hold a match.
pub fn searched(
    app: &App,
    cx: &mut Cx<App>,
    key: &str,
    text: &str,
    streaming: bool,
    thread: Option<&ThreadRef>,
    marks: Option<&Marks>,
) -> El {
    view::draw(app, cx, key, text, streaming, (thread, Source::Message), marks)
}

/// Highlight source ranges without altering the reply or its selection.
pub fn reading(
    app: &App,
    cx: &mut Cx<App>,
    key: &str,
    text: &str,
    thread: &ThreadRef,
    paragraph: &std::ops::Range<usize>,
    word: &std::ops::Range<usize>,
) -> El {
    view::draw(app, cx, key, text, false, (Some(thread), Source::Reading { paragraph, word }), None)
}

pub const CURRENT_WORD: &str = "read-aloud-word";

/// Only ask Rune for the words' bounds on a click. Read the resulting marks
/// after layout so wrapping, scrolling and inline styles are accounted for.
pub fn clicked_word(
    app: &App,
    tx: &mut Tx,
    key: &str,
    viewport: String,
    words: Vec<std::ops::Range<usize>>,
    clicked: impl FnOnce(&mut App, &mut Tx, usize) + 'static,
) {
    let Some(point) = tx.press_point() else { return };
    if tx.text_selection().is_some_and(|selection| !selection.text().is_empty()) {
        return;
    }
    let message = app.get::<State>().message(key);
    locate_word(message, tx, viewport, [point.window_x, point.window_y], words, clicked);
}

fn locate_word(
    message: std::rc::Rc<state::Message>,
    tx: &mut Tx,
    viewport: String,
    point: [f32; 2],
    words: Vec<std::ops::Range<usize>>,
    clicked: impl FnOnce(&mut App, &mut Tx, usize) + 'static,
) {
    // On a long reply, narrow down the clicked region before asking for individual
    // word bounds. This limits each layout pass to 512 temporary highlights.
    let group = words.len().div_ceil(512).max(1);
    let targets = words
        .chunks(group)
        .map(|chunk| chunk[0].start..chunk[chunk.len() - 1].end)
        .collect::<Vec<_>>();
    let keys = (0..targets.len()).map(|i| format!("read-at-{i}"));
    message.hit_test.replace(targets);
    tx.read_highlights_after_layout(viewport.clone(), keys, move |app: &mut App, batch, tx| {
        message.hit_test.take();
        for (chunk, hit) in words.chunks(group).zip(&batch.highlights) {
            let Some(hit) = hit else { continue };
            if batch.window_lines(hit).iter().any(|&[x, y, w, h]| {
                (x..x + w).contains(&point[0]) && (y..y + h).contains(&point[1])
            }) {
                if chunk.len() == 1 {
                    clicked(app, tx, chunk[0].start);
                } else {
                    locate_word(message, tx, viewport, point, chunk.to_vec(), clicked);
                }
                break;
            }
        }
    });
}

/// Changes when message `key` must be drawn again although its text is the same.
pub fn revision(app: &App, key: &str) -> u64 {
    let state = app.get::<State>();
    let choices = state.choices(key).revision;
    // The three only ever count up, so their sum changes whenever one of them does.
    choices + state.media.arrived.get() + state.formulas
}

/// Opens an address something in a thread asked for, where a link in one of its messages would.
pub fn open_address(app: &mut App, tx: &mut Tx, thread: &ThreadRef, url: &str) {
    match links::thread_link(url) {
        Some(link) => {
            let environment =
                link.environment.map_or_else(|| thread.environment.clone(), Into::into);
            let thread = ThreadRef { environment, thread: link.thread.into() };
            app.emit(tx, Navigate(Route::Thread(thread)));
        }
        None => open::web(app, tx, Some(thread), url),
    }
}

#[cfg(test)]
mod tests {
    use super::without_front_matter;

    #[test]
    fn only_a_closed_leading_block_is_front_matter() {
        assert_eq!(without_front_matter("---\ntitle: A\n---\n# A"), "# A");
        assert_eq!(without_front_matter("---\n\ntext"), "---\n\ntext");
        assert_eq!(without_front_matter("# A\n---\nb\n---\n"), "# A\n---\nb\n---\n");
    }
}
