//! Two threads side by side. The page's own thread is in the half its tab stands for, and the other
//! half shows the second conversation the timeline and the composer can hold.

use rune::{Cx, El, Tx, col, el, row, text};
use t3_core::{App, ChatPane, Split, ThreadRef};
use t3_prefs::{t, ui_state};
use t3_ui::{Button, ButtonSize, Icon, SplitAxis, SplitHandle, font};

use crate::{ThreadTabs, is_on, project_of, separate, show, tabs, view};

pub const PAGE: &str = "page";
pub const SHARE: &str = "threadTabs.share";
/// What each half needs. Without room for both only the page's own thread shows.
const LEAST: f32 = 340.0;
/// As tall as the header beside it.
const HEADER: f32 = 52.0;
/// How far below the tabs one has to be dragged to be over the page.
const CLEAR: f32 = 16.0;

pub fn has_room([_, _, width, _]: &[f32; 4]) -> bool {
    *width >= 2.0 * LEAST
}

/// The half of the page under a point, true for the right one.
pub fn half_at([x, y, width, _]: [f32; 4], [at, down]: [f32; 2]) -> Option<bool> {
    (down > y + CLEAR).then_some(at > x + width / 2.0)
}

/// What stands under the tabs: `main`, and beside it the other half of a split view.
pub fn page(app: &App, cx: &mut Cx<App>, main: El) -> El {
    let page = row().key(PAGE).w_full().grow(1.0).min_h(0.0);
    let main = col().key("page-main").min_w(0.0).h_full().child(main);
    let place = cx.layout(PAGE).filter(has_room).filter(|_| is_on(app));
    let Some([_, _, width, height]) = place else { return page.child(main.grow(1.0)) };
    let halves = app.get::<ThreadTabs>();
    let target = halves.strip.over().map(|right| {
        let half = width / 2.0;
        el().key("split-target")
            .absolute(if right { half + 8.0 } else { 8.0 }, 8.0)
            .size(half - 16.0, height - 16.0)
            .radius(12.0)
            .fill(app.colors.accent_soft())
            .border(1.0, app.colors.focus)
            .a11y_hidden()
    });
    let here = t3_composer::current(app);
    let other = here.as_ref().and_then(|here| tabs(app).partner(here));
    let Some((other, is_right)) = other.filter(|(other, _)| Split::thread(app) == Some(*other))
    else {
        return page.child(main.grow(1.0)).children(target);
    };
    let left = (width * halves.share).clamp(LEAST, width - LEAST).round();
    let edge = SplitHandle::new("split-edge", SplitAxis::Horizontal, left, LEAST..=width - LEAST)
        .reset(width / 2.0)
        .on_resize(move |app, size, done, _| {
            let share = size / width;
            app.get_mut::<ThreadTabs>().share = share;
            if done {
                ui_state::set(app, SHARE, &share);
            }
        })
        .build(app);
    let other = col().key("page-other").min_w(0.0).h_full().child(half(app, cx, other));
    let (first, second) = if is_right { (main, other) } else { (other, main) };
    page.child(first.w(left).shrink_by(0.0)).child(edge).child(second.grow(1.0)).children(target)
}

fn half(app: &App, cx: &mut Cx<App>, thread: &ThreadRef) -> El {
    let is_unsent = t3_composer::is_unsent(app, thread);
    let is_popped = t3_popout::is_open(app, thread);
    let content = if is_popped {
        t3_popout::placeholder(app, thread)
    } else if ChatPane::Side.thread(app) != Some(thread) {
        el()
    } else {
        let above = if is_unsent { el().grow(1.0) } else { t3_timeline::embedded(app, cx, thread) };
        let chat = col().w_full().h_full().child(above);
        let chat = chat.child(t3_composer::embedded(app, cx, thread));
        t3_composer::drop_target(app, thread, chat)
    };
    // Its first message gives a new thread a conversation to follow, so it starts over then.
    let key = format!("half-{}-{}-{is_unsent}-{is_popped}", thread.environment, thread.thread);
    let mut body = col().key(key).w_full().h_full();
    if !is_popped {
        let (opened, closed) = (thread.clone(), thread.clone());
        body = body
            .on_mount(move |app: &mut App, tx: &mut Tx| {
                if t3_composer::is_unsent(app, &opened) {
                    t3_timeline::hold_side(app, &opened);
                } else {
                    t3_timeline::open_side(app, tx, &opened);
                }
                tx.instant();
            })
            .on_unmount(move |app: &mut App, _: &mut Tx| t3_timeline::close_side(app, &closed));
    }
    let content = col().w_full().grow(1.0).min_h(0.0).child(content);
    let side = col().key(ChatPane::SIDE_KEY).focusable(true).w_full().h_full();
    body.child(side.child(header(app, thread)).child(content))
}

/// Its name, which makes it the page's own thread with everything the header has for that, and a
/// way out.
fn header(app: &App, thread: &ThreadRef) -> El {
    let c = &app.colors;
    let title = view::title(app, thread);
    let project = project_of(app, thread);
    let store = app.get::<t3_store::Store>();
    let project = project.and_then(|id| store.project(&thread.environment, &id));
    let mark = project.map(|it| t3_images::project(app, &thread.environment, it, 16.0));
    let (target, stays) = (thread.clone(), t3_composer::current(app));
    let name = row()
        .key("split-title")
        .shrink()
        .min_w(0.0)
        .h(28.0)
        .px(6.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .hover_fill(c.hover())
        .focus_ring(1.5, -1.5, c.focus)
        .role("button")
        .label(title.clone())
        .focusable(true)
        .press_on_return()
        .on_press(move |app: &mut App, tx: &mut Tx| show(app, tx, &target))
        .children(mark)
        .child(
            text(title.clone())
                .font(font::BODY_MEDIUM)
                .color(c.text_muted)
                .truncate()
                .shrink()
                .help_when_truncated(title),
        );
    let close = Button::icon(Icon::X, t(app, "Close split view", &[]))
        .key("split-close")
        .size(ButtonSize::Compact)
        .on_press(move |app, tx| {
            if let Some(stays) = &stays {
                separate(app, tx, stays);
            }
        });
    let line = row().w_full().h(HEADER).pl(14.0).pr(20.0).gap(8.0).items_center();
    line.child(name).child(el().grow(1.0)).child(close.build(app))
}
