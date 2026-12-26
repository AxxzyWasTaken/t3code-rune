//! The row of tabs along the top of the window.

use rune::{
    Anim, Cx, Drag, DragAutoScroll, El, Phase, ScrollPos, Spring, SpringPair, Transition, Tx, el,
    row, text,
};
use t3_core::{App, Route, Slot, ThreadRef, motion};
use t3_prefs::{keys, t};
use t3_store::Store;
use t3_ui::{Button, ButtonSize, Icon, Menu, MenuItem, Placement, font, icon};

use crate::{
    ThreadTabs, close, is_on, keep, new_tab, project_of, separate, show, split, split_with_new,
    tabs, update,
};

pub const STRIP: &str = "thread-tab-strip";
/// What the tabs and the button after them share.
const ROOM: &str = "thread-tab-room";
/// The tabs' middle is level with the window's own buttons and the one that hides the sidebar.
const TOP: f32 = 11.0;
const HEIGHT: f32 = 44.0;
const TAB: f32 = 30.0;
const GAP: f32 = 2.0;
const PLUS: f32 = 28.0;
/// Tabs share the room between these widths, and scroll when there are too many.
const NARROW: f32 = 136.0;
const WIDE: f32 = 208.0;
// The icon, chevron, status, gaps and padding around the active label.
const ACTIVE_CHROME: f32 = 14.0 + 24.0 + 16.0 + 3.0 * 7.0 + 16.0;
const ACTIONS: &str = "thread-tab-actions";
/// Shorter travel is a click with an unsteady hand.
const DRAG_START: f32 = 6.0;

#[derive(Default)]
pub struct Strip {
    /// The width tabs keep while they are closed one after another with the pointer, so the next
    /// one's button comes to lie under it.
    held: Option<Widths>,
    dragging: Option<Dragging>,
    scrolled: f32,
}

impl Strip {
    /// The half of the page a tab is held over, true for the right one.
    pub fn over(&self) -> Option<bool> {
        self.dragging.as_ref()?.over
    }
}

#[derive(Clone, Copy)]
struct Widths {
    normal: f32,
    active: f32,
}

impl Widths {
    fn fit(room: f32, count: usize, title: &str) -> Self {
        let count = count.max(1) as f32;
        let space = room - GAP * (count - 1.0);
        let words = rune::text::measure(title, &[], font::SMALL_MEDIUM, None).0;
        let wanted = (words.ceil() + ACTIVE_CHROME + 6.0).clamp(WIDE, 380.0);
        // Scroll inactive tabs before reducing the active title to just a few letters.
        let minimum = room.clamp(NARROW, WIDE);
        let active = (space - NARROW * (count - 1.0)).clamp(minimum, wanted);
        let normal = ((space - active) / (count - 1.0).max(1.0)).floor().clamp(NARROW, WIDE);
        Self { normal, active }
    }

    // A dragged tab passes a neighbour at the midpoint of that neighbour's slot.
    fn destination(self, from: usize, dx: f32, count: usize, active: Option<usize>) -> usize {
        let mut to = from;
        let mut remaining = dx.abs();
        let direction = if dx < 0.0 { -1 } else { 1 };
        while let Some(next) = to.checked_add_signed(direction).filter(|i| *i < count) {
            let step = self.of(Some(next) == active) + GAP;
            if remaining < step / 2.0 {
                break;
            }
            remaining -= step;
            to = next;
        }
        to
    }

    fn of(self, active: bool) -> f32 {
        if active { self.active } else { self.normal }
    }
}

struct Dragging {
    from: usize,
    to: usize,
    dx: f32,
    /// Where the strip was scrolled to when the drag began.
    scroll: f32,
    over: Option<bool>,
}

pub fn tab_key(thread: &ThreadRef) -> String {
    format!("thread-tab-{}-{}", thread.environment, thread.thread)
}

fn visible(app: &App) -> bool {
    is_on(app)
        && !matches!(app.route, Route::Page("welcome" | "pair"))
        && app.get::<Store>().projects().next().is_some()
}

fn bot(app: &App) -> bool {
    matches!(&app.route, Route::Thread(thread) if t3_bots::is_bot_thread(app, thread))
}

/// A bot's work bar has its own controls. All other threads use the strip as their header.
pub fn header(app: &App, cx: &mut Cx<App>) -> Option<El> {
    if visible(app) && !bot(app) { None } else { app.slot(&Slot::Header, cx) }
}

pub fn strip(app: &App, cx: &mut Cx<App>) -> Option<El> {
    if !visible(app) {
        return None;
    }
    let strip = &app.get::<ThreadTabs>().strip;
    let open = &tabs(app).open;
    let room = cx.layout_size(ROOM).map_or(f32::INFINITY, |[width, _]| width - PLUS - GAP);
    let shown = t3_composer::current(app);
    let active_index = shown.as_ref().and_then(|thread| tabs(app).index(thread));
    let widths = strip.held.unwrap_or_else(|| {
        let name = shown.as_ref().map(|thread| title(app, thread)).unwrap_or_default();
        Widths::fit(room, open.len(), &name)
    });
    let page = shown.as_ref().and_then(|_| cx.layout(split::PAGE)).filter(split::has_room);
    let all = open.iter().enumerate().map(|(index, thread)| {
        let active = shown.as_ref() == Some(thread);
        if active && let Some(field) = t3_header::tab_rename(app, thread) {
            return row().key(tab_key(thread)).size(widths.active, TAB).items_center().child(field);
        }
        let tab = tab(app, thread, active, widths);
        draggable(app, tab, thread, index, widths, active_index, page)
    });
    let follow = |app: &mut App, scroll: ScrollPos, tx: &mut Tx| {
        app.get_mut::<ThreadTabs>().strip.scrolled = scroll.offset[0];
        tx.live_only();
    };
    let release = |app: &mut App, over: bool, tx: &mut Tx| {
        if !over && app.get_mut::<ThreadTabs>().strip.held.take().is_some() {
            tx.animated();
        }
    };
    let list = row()
        .key(STRIP)
        .shrink()
        .min_w(0.0)
        .h(TAB)
        .scroll_x()
        .scroll_x_wheel(true)
        .scroll_edge_fade(20.0)
        .scroll_drag_auto_scroll(DragAutoScroll::new(48.0, 900.0).on_pointer_drag(true))
        .on_scroll_offset_state(follow)
        .on_hover_change(release)
        .role("tablist")
        .label(t(app, "Open threads", &[]))
        .child(row().gap(GAP).h_full().items_center().children(all));
    let add = Button::icon(Icon::Plus, t(app, "New tab", &[]))
        .key("thread-tab-new")
        .size(ButtonSize::Compact)
        .on_press(new_tab);
    let add = match keys::label(app, "tabs.new") {
        Some(keys) => add.shortcut(keys),
        None => add,
    };
    let room = row()
        .key(ROOM)
        .grow(1.0)
        .min_w(0.0)
        .gap(GAP)
        .items_center()
        .child(list)
        .child(add.build(app).no_window_drag().shrink_by(0.0));
    let available = cx.layout_size("thread-tab-line").map_or(cx.window_width(), |[w, _]| w);
    let tools = shown
        .as_ref()
        .filter(|_| !bot(app) && !app.is_elsewhere())
        .and_then(|thread| t3_header::tab_tools(app, cx, thread, available));
    let line =
        row().key("thread-tab-line").w_full().h(TAB).items_center().child(room).children(tools);
    let bar = row().w_full().h(HEIGHT).pt(TOP).items_start().child(line);
    Some(t3_sidebar_chrome::fit_bar(app, cx, "thread-tabs", [12.0; 2], bar))
}

pub fn title(app: &App, thread: &ThreadRef) -> String {
    let known = app.get::<Store>().thread(thread).map(|it| it.title.clone());
    let written = || t3_composer::first_line(app, thread);
    let title = known.unwrap_or_else(written);
    if !title.is_empty() {
        return title;
    }
    let is_new = t3_composer::is_unsent(app, thread);
    t(app, if is_new { "New thread" } else { "Thread" }, &[])
}

fn tab(app: &App, thread: &ThreadRef, active: bool, widths: Widths) -> El {
    let width = widths.of(active);
    let c = &app.colors;
    let preview = tabs(app).preview.as_ref() == Some(thread);
    let title = title(app, thread);
    let key = tab_key(thread);
    let store = app.get::<Store>();
    let project = project_of(app, thread).and_then(|id| store.project(&thread.environment, &id));
    let lead = match project {
        Some(project) => t3_images::project(app, &thread.environment, project, 14.0),
        None => icon(Icon::MessageSquare, 14.0).color(c.text_muted),
    };
    let on = |run: fn(&mut App, &mut Tx, &ThreadRef)| {
        let target = thread.clone();
        move |app: &mut App, tx: &mut Tx| run(app, tx, &target)
    };
    let target = thread.clone();
    let close_here = move |app: &mut App, tx: &mut Tx| {
        app.get_mut::<ThreadTabs>().strip.held = Some(widths);
        close(app, tx, std::slice::from_ref(&target));
    };
    // The sign for news gives way to the button under the pointer.
    let mark = t3_sidebar_row::mark(app, thread);
    let rest = if active && mark.is_none() { 1.0 } else { 0.0 };
    let button = row()
        .key(format!("{key}-close"))
        .absolute(-2.0, -2.0)
        .size(20.0, 20.0)
        .center()
        .radius(6.0)
        .group_opacity(rest, 1.0)
        .hover_fill(c.hover())
        .role("button")
        .label(t3_prefs::t!(app, "Close {title}", title = title.clone()))
        .child(icon(Icon::X, 12.0).color(c.text_muted))
        .on_press(close_here.clone());
    let end = el().key("end").size(16.0, 16.0).shrink_by(0.0);
    let end = end.children(mark.map(|mark| mark.group_opacity(1.0, 0.0))).child(button);
    let style = if active { font::SMALL_MEDIUM } else { font::SMALL };
    let tip = match project {
        Some(project) => format!("{title}\n{}", project.title),
        None => title.clone(),
    };
    let actions = (active && !bot(app)).then(|| {
        let label = t3_prefs::t!(app, "Thread actions for {title}", title = title.clone());
        let trigger = Button::icon(Icon::ChevronDown, label)
            .size(ButtonSize::Xs)
            .pressed(t3_ui::is_open(app, ACTIONS))
            .build(app);
        t3_ui::menu(app, ACTIONS, trigger, |menu| {
            let menu = menu.placement(Placement::BottomEnd);
            let menu = t3_header::tab_actions(app, menu, thread);
            tab_menu(app, thread, menu, true)
        })
        .on_unmount(|app: &mut App, tx: &mut Tx| {
            // A different tab can take the same trigger key while this menu is open.
            if t3_ui::is_open(app, ACTIONS) {
                t3_ui::close(app, tx, ACTIONS);
            }
        })
    });
    let words = text(title.clone())
        .key("title")
        .font(if preview { style.italic() } else { style })
        .color(if active { c.text } else { c.text_muted })
        .truncate()
        .grow(1.0)
        .w(0.0)
        .help(tip);
    let tab = row()
        .key(key.clone())
        .size(width, TAB)
        .shrink_by(0.0)
        .pl(9.0)
        .pr(7.0)
        .gap(7.0)
        .items_center()
        .radius(8.0)
        .hover_group()
        .role("tab")
        .a11y_selected(active)
        .label(title)
        .focusable(true)
        .press_on_return()
        .focus_ring(1.5, -1.5, c.focus)
        .no_window_drag()
        .click_slop(DRAG_START)
        .on_press(on(show))
        .on_double_press(on(keep))
        .on_middle_press(close_here);
    // One ground under both halves of a split view, drawn by the left one.
    let still = app.get::<ThreadTabs>().strip.dragging.is_none();
    let ground =
        tabs(app).partner(thread).filter(|(_, is_right)| still && *is_right).map(|(partner, _)| {
            let other = widths.of(t3_composer::current(app).as_ref() == Some(partner));
            let both =
                el().key("pair").absolute(0.0, 0.0).size(width + other + GAP, TAB).radius(8.0);
            both.fill(c.hover()).border(1.0, c.hairline).a11y_hidden()
        });
    let tab = tab.children(ground);
    let tab = if active {
        tab.child(t3_ui::motion::selection(app, STRIP, 8.0))
    } else {
        tab.hover_fill(c.hover())
    };
    let tab = tab
        .child(el().key("lead").shrink_by(0.0).child(lead))
        .child(words)
        .children(actions)
        .child(end);
    t3_ui::context_menu(app, &format!("{key}-menu"), tab, |menu| tab_menu(app, thread, menu, false))
}

fn tab_menu(app: &App, thread: &ThreadRef, menu: Menu, compact: bool) -> Menu {
    let closes = |label: &str, closing: Vec<ThreadRef>| {
        let item = MenuItem::new(t(app, label, &[])).disabled(closing.is_empty());
        item.on_select(move |app, tx| close(app, tx, &closing))
    };
    let close_this = closes(if compact { "Close tab" } else { "Close" }, vec![thread.clone()]);
    let close_this = match keys::label(app, "tabs.close") {
        Some(keys) if t3_composer::current(app).as_ref() == Some(thread) => {
            close_this.shortcut(keys)
        }
        _ => close_this,
    };
    let is_shown = t3_composer::current(app).as_ref() == Some(thread);
    let label = match tabs(app).partner(thread) {
        Some(_) => "Close split view",
        None if is_shown => "Split with a new tab",
        None => "Open in split view",
    };
    let target = thread.clone();
    let halves = MenuItem::new(t(app, label, &[])).on_select(move |app, tx| {
        if tabs(app).partner(&target).is_some() {
            separate(app, tx, &target);
        } else if is_shown {
            split_with_new(app, tx, &target);
        } else {
            crate::split(app, tx, &target, true);
        }
    });
    let halves = match keys::label(app, "tabs.split").filter(|_| is_shown) {
        Some(keys) => halves.shortcut(keys),
        None => halves,
    };
    if compact {
        return menu.item(halves.icon(Icon::Columns2)).item(close_this.icon(Icon::X));
    }
    let open = &tabs(app).open;
    let at = open.iter().position(|tab| tab == thread).unwrap_or_default();
    let kept = thread.clone();
    let keep_open = (tabs(app).preview.as_ref() == Some(thread)).then(|| {
        MenuItem::new(t(app, "Keep open", &[])).on_select(move |app, tx| keep(app, tx, &kept))
    });
    let others = open.iter().filter(|tab| *tab != thread).cloned().collect();
    menu.maybe(keep_open)
        .item(halves)
        .separator()
        .item(close_this)
        .item(closes("Close others", others))
        .item(closes("Close to the right", open[at + 1..].to_vec()))
}

fn draggable(
    app: &App,
    tab: El,
    thread: &ThreadRef,
    index: usize,
    widths: Widths,
    active: Option<usize>,
    page: Option<[f32; 4]>,
) -> El {
    let count = tabs(app).open.len();
    let strip = &app.get::<ThreadTabs>().strip;
    // A closed tab goes at once, or the next one would slide over its fading title.
    let tab = tab
        .frame_motion(motion::CONTROL)
        .transition(Transition::opacity().springs(SpringPair::new(motion::CONTROL, Spring::NONE)));
    let tab = match &strip.dragging {
        // Its place in the row waits while it is over the page, which shows where it would go.
        Some(held) if held.from == index && held.over.is_some() => {
            tab.opacity(0.5).offset(0.0, 0.0).offset_motion(motion::CONTROL)
        }
        Some(held) if held.from == index => {
            // Solid, as it passes over the others.
            let tab = tab.fill(app.colors.canvas).border(1.0, app.colors.hairline);
            tab.offset(held.dx, 0.0).offset_motion(Anim::INSTANT).paint_order(1)
        }
        Some(held) => {
            let shift = widths.of(Some(held.from) == active) + GAP;
            let aside = if held.from < index && index <= held.to {
                -shift
            } else if held.to <= index && index < held.from {
                shift
            } else {
                0.0
            };
            tab.offset(aside, 0.0).offset_motion(motion::CONTROL)
        }
        None => tab.offset(0.0, 0.0).offset_motion(motion::CONTROL),
    };
    let thread = thread.clone();
    tab.on_drag(move |app: &mut App, pointer: &mut Drag, tx: &mut Tx| {
        let strip = &mut app.get_mut::<ThreadTabs>().strip;
        match pointer.phase {
            Phase::Down => tx.live_only(),
            Phase::Move => {
                let travel = pointer.dx.abs().max(pointer.dy.abs());
                if strip.dragging.is_none() && travel < DRAG_START {
                    return tx.live_only();
                }
                let scroll = strip.scrolled;
                let held = strip.dragging.get_or_insert(Dragging {
                    from: index,
                    to: index,
                    dx: 0.0,
                    scroll,
                    over: None,
                });
                held.dx = pointer.dx + scroll - held.scroll;
                held.to = widths.destination(held.from, held.dx, count, active);
                held.over = page.and_then(|page| split::half_at(page, pointer.window));
                if held.over.is_some() {
                    held.to = held.from;
                }
                tx.animated();
            }
            Phase::Up => {
                let Some(held) = strip.dragging.take() else { return tx.live_only() };
                tx.animated();
                if pointer.cancelled() {
                    return;
                }
                if let Some(right) = held.over {
                    return crate::split(app, tx, &thread, right);
                }
                if held.to != held.from {
                    update(app, tx, |tabs| {
                        // Others may have come or gone under the pointer.
                        if let Some(from) = tabs.index(&thread) {
                            tabs.move_to(from, held.to);
                        }
                        tabs.keep(&thread);
                    });
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::Widths;

    #[test]
    fn reordering_crosses_each_neighbour_at_its_own_midpoint() {
        let widths = Widths { normal: 140.0, active: 300.0 };
        assert_eq!(widths.destination(0, 100.0, 3, Some(1)), 0);
        assert_eq!(widths.destination(0, 155.0, 3, Some(1)), 1);
        assert_eq!(widths.destination(2, -380.0, 3, Some(1)), 0);
        assert_eq!(widths.destination(1, -75.0, 3, Some(1)), 0);
    }
}
