//! Internal drops land on the editor. The rest of the page still takes split-view drops.

use rune::{El, PayloadHoverPhase, Tx, row, text};
use t3_composer_menus::{Pill, PullRequest};
use t3_core::{App, ChatPane, ThreadRef};
use t3_files::FileDrag;
use t3_prefs::t;
use t3_store::Store;
use t3_ui::{Toast, font};

use crate::{Composer, EditorMotion, focus, input};

fn target(app: &App, at: [f32; 2]) -> Option<ThreadRef> {
    let places = app.try_get::<EditorMotion>()?.places.borrow();
    [ChatPane::Side.thread(app).cloned(), crate::current(app)].into_iter().flatten().find(
        |thread| {
            let Some(place) = places.get(thread).filter(|place| !place.away) else { return false };
            let [x, y, w, h] = place.bounds.get();
            at[0] >= x
                && at[0] < x + w
                && at[1] >= y
                && at[1] < y + h
                && !crate::read_only(app, thread)
                && !crate::asks(app, thread)
        },
    )
}

pub fn hold_thread(app: &mut App, at: Option<[f32; 2]>) -> bool {
    if app.try_get::<EditorMotion>().is_none() {
        return false;
    }
    let onto = at.and_then(|at| target(app, at));
    let over = onto.is_some();
    app.get_mut::<EditorMotion>().over = onto;
    over
}

pub fn drop_thread(app: &mut App, tx: &mut Tx, source: &ThreadRef, at: [f32; 2]) -> bool {
    let Some(onto) = target(app, at) else { return false };
    if source == &onto {
        return true;
    }
    if source.environment == onto.environment {
        mention(app, tx, source, &onto);
    } else if t3_composer_menus::links_available(app, &onto.environment) {
        let source = source.clone();
        let environment = onto.environment.clone();
        app.call(&environment, "peerLinks.names", serde_json::json!({}), move |app, tx, answer| {
            if !visible(app, &onto) {
                return;
            }
            let Ok(value) = answer else { return failed(app, tx) };
            let Some(links) = value["links"].as_array() else { return failed(app, tx) };
            if links.iter().any(|link| link["environmentId"].as_str() == Some(&*source.environment))
            {
                mention(app, tx, &source, &onto);
            } else {
                transcript(app, tx, &source, onto);
            }
        });
    } else {
        transcript(app, tx, source, onto);
    }
    true
}

fn visible(app: &App, thread: &ThreadRef) -> bool {
    (crate::current(app).as_ref() == Some(thread) || ChatPane::Side.thread(app) == Some(thread))
        && !crate::read_only(app, thread)
        && !crate::asks(app, thread)
}

fn failed(app: &mut App, tx: &mut Tx) {
    let title = t(app, "Could not attach thread", &[]);
    t3_ui::toast(app, tx, Toast::error(title));
}

fn transcript(app: &mut App, tx: &mut Tx, source: &ThreadRef, onto: ThreadRef) {
    t3_store::transcript(app, tx, source, move |app, tx, answer| {
        if !visible(app, &onto) {
            return;
        }
        let Some((name, data)) = answer else { return failed(app, tx) };
        t3_attachments::attach_transcript(app, tx, &onto, name, data);
        focus(app, tx, &onto);
    });
}

fn mention(app: &mut App, tx: &mut Tx, source: &ThreadRef, onto: &ThreadRef) {
    let Some(thread) = app.get::<Store>().thread(source) else { return failed(app, tx) };
    let link = t3_composer_menus::thread_link(&source.environment, thread);
    context(app, tx, onto, link);
}

pub(super) fn context(app: &mut App, tx: &mut Tx, onto: &ThreadRef, (link, pill): (String, Pill)) {
    let Pill::Context { record } = pill else { return };
    app.get_mut::<Composer>().draft_mut(onto).add_context(record);
    insert(app, tx, onto, &link);
}

fn insert(app: &mut App, tx: &mut Tx, onto: &ThreadRef, link: &str) {
    let draft = app.get_mut::<Composer>().draft_mut(onto);
    // Append so a slow peer lookup cannot replace a later selection.
    let start = draft.edit.text.len();
    let space = if start > 0 && !draft.edit.text.ends_with(char::is_whitespace) { " " } else { "" };
    input::replace(app, tx, onto, start..start, &format!("{space}{link}"));
    focus(app, tx, onto);
}

pub fn editor(app: &App, thread: &ThreadRef, content: El) -> El {
    let [here, over, files, pr] = std::array::from_fn(|_| thread.clone());
    let hint = (app.get::<EditorMotion>().over.as_ref() == Some(thread)).then(|| {
        let c = &app.colors;
        row()
            .key("drop-context")
            .pin(Some(3.0), Some(3.0), Some(3.0), Some(3.0))
            .items_center()
            .px(16.0)
            .radius(12.0)
            .fill(c.overlay)
            .border(2.0, c.accent.alpha(0.65))
            .border_dash(6.0, 5.0)
            .child(text(t(app, "Drop to add context", &[])).font(font::BODY_MEDIUM).color(c.text))
    });
    content
        .accepts_payload(move |_: &App, payload| {
            payload.is::<PullRequest>()
                || payload.downcast_ref::<FileDrag>().is_some_and(|drag| drag.thread == here)
        })
        .on_payload_hover(move |app: &mut App, event, tx| {
            app.get_mut::<EditorMotion>().over =
                (event.phase() != PayloadHoverPhase::Leave).then(|| over.clone());
            tx.animated();
        })
        .on_payload_drop_as(move |app: &mut App, drag: &FileDrag, _, tx| {
            app.get_mut::<EditorMotion>().over = None;
            if files == drag.thread {
                insert(app, tx, &files, &format!("{} ", drag.mentions()));
            }
        })
        .on_payload_drop_as(move |app: &mut App, pull: &PullRequest, _, tx| {
            app.get_mut::<EditorMotion>().over = None;
            context(app, tx, &pr, t3_composer_menus::pull_request_context(pull));
        })
        .children(hint)
}
