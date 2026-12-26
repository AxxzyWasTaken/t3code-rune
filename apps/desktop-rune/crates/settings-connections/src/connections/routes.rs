//! The ways to reach one machine, in the order they are tried.

use std::sync::Arc;

use rune::{Anim, Cursor, Drag, El, Key, KeyEvent, Phase as DragPhase, Tx, col, el, row, text};
use t3_backend::{ConnectionInfo, Phase, RouteInfo, RouteKind};
use t3_core::{App, motion};
use t3_prefs::t;
use t3_ui::{Button, ButtonKind, ButtonSize, Confirm, Icon, Tone, badge, font, icon};

use super::{Connections, add, state};

const ROW: f32 = 48.0;

/// A route being dragged to another place.
pub struct Held {
    route: Arc<str>,
    from: usize,
    dy: f32,
}

impl Held {
    fn to(&self, count: usize) -> usize {
        let to = self.from as f32 + (self.dy / ROW).round();
        to.clamp(0.0, count.saturating_sub(1) as f32) as usize
    }
}

/// What a route is called. A public one goes by its host.
pub fn label(app: &App, route: &RouteInfo) -> String {
    match route.kind {
        RouteKind::ThisDevice => t(app, "This device", &[]),
        RouteKind::Lan => "LAN".to_owned(),
        // Tailscale can also serve the machine over HTTPS, which is another route.
        RouteKind::Tailscale if route.address.starts_with("https:") => {
            t(app, "Tailscale HTTPS", &[])
        }
        RouteKind::Tailscale => "Tailscale".to_owned(),
        RouteKind::Vpn => "VPN".to_owned(),
        RouteKind::Public => route.host.clone(),
        RouteKind::Ssh => format!("SSH {}", route.host),
    }
}

/// The route an open connection goes over.
pub fn active(info: &ConnectionInfo) -> Option<&RouteInfo> {
    let is_open = info.status.phase == Phase::Connected;
    info.routes.iter().find(|route| is_open && route.in_use)
}

pub fn count(app: &App, info: &ConnectionInfo) -> String {
    match info.routes.len() {
        1 => t(app, "Routes", &[]),
        count => {
            let words = "{count, plural, one {{count} route} other {{count} routes}}";
            t(app, words, &[("count", (count as i64).into())])
        }
    }
}

pub fn view(app: &App, info: &ConnectionInfo, machine: &str) -> El {
    let rows = info.routes.iter().enumerate().map(|(at, route)| line(app, info, route, at));
    let named = [("environment", machine.into())];
    let list = col()
        .w_full()
        .role("list")
        .label(t(app, "Routes to {environment}, preferred first", &named))
        .children(rows);
    let (id, machine) = (info.id.to_string(), machine.to_owned());
    let add = Button::new(t(app, "Add route", &[]))
        .key(format!("add-route-{id}"))
        .kind(ButtonKind::GhostMuted)
        .size(ButtonSize::Xs)
        .lead(Icon::Plus)
        .on_press(move |app, tx| add::open_route(app, tx, &id, &machine))
        .build(app);
    col().w_full().pl(28.0).pt(8.0).gap(2.0).child(list).child(row().ml(-8.0).child(add))
}

fn line(app: &App, info: &ConnectionInfo, route: &RouteInfo, at: usize) -> El {
    let c = &app.colors;
    let name = label(app, route);
    let in_use = active(info).is_some_and(|active| active.id == route.id);
    let small = |words: String| text(words).font(font::SMALL).color(c.text_muted);
    let title = row()
        .gap(6.0)
        .items_center()
        .child(text(name.clone()).font(font::SMALL_MEDIUM).color(c.text).truncate().shrink())
        .children(in_use.then(|| badge(app, t(app, "In use", &[]), Tone::Success)))
        .children(route.refused.then(|| badge(app, t(app, "Sign-in refused", &[]), Tone::Error)));
    let hint = "The host refused this device's sign-in. Pair this address again with Add route.";
    let words = col()
        .grow(1.0)
        .w(0.0)
        .gap(1.0)
        .child(title)
        .child(small(route.address.clone()).truncate())
        .children(route.refused.then(|| small(t(app, hint, &[])).wrap()));
    let count = info.routes.len();
    let removable = count > 1;
    let line = row()
        .key(format!("route-{}-{}", info.id, route.id))
        .role("listitem")
        .w_full()
        .min_h(ROW)
        .py(6.0)
        .gap(8.0)
        .items_center()
        .child(words)
        .children(removable.then(|| grip(app, info, route, &name, at)))
        .children(removable.then(|| remove(app, info, route, &name)));
    match &app.get::<Connections>().dragging {
        Some(held) if held.route == route.id => {
            line.fill(c.surface).offset(0.0, held.dy).offset_motion(Anim::INSTANT).paint_order(1)
        }
        Some(held) if info.routes.iter().any(|other| other.id == held.route) => {
            let (from, to) = (held.from, held.to(count));
            let shift = if (from + 1..=to).contains(&at) {
                -ROW
            } else if (to..from).contains(&at) {
                ROW
            } else {
                0.0
            };
            line.offset(0.0, shift).offset_motion(motion::CONTROL)
        }
        _ => line.offset(0.0, 0.0).offset_motion(Anim::INSTANT),
    }
}

fn grip(app: &App, info: &ConnectionInfo, route: &RouteInfo, name: &str, at: usize) -> El {
    let c = &app.colors;
    let words = "Reorder {route}, position {position}";
    let label = t(app, words, &[("route", name.into()), ("position", (at as i64 + 1).into())]);
    let (id, key) = (Arc::clone(&info.id), Arc::clone(&route.id));
    let (moved, pressed) = (Arc::clone(&info.id), Arc::clone(&route.id));
    let is_held = app.get::<Connections>().dragging.as_ref().is_some_and(|it| it.route == route.id);
    el().key(format!("route-grip-{}-{}", info.id, route.id))
        .size(24.0, 24.0)
        .center()
        .radius(4.0)
        .role("button")
        .label(label)
        .focusable(true)
        .focus_ring(1.5, 0.0, c.focus)
        .cursor(if is_held { Cursor::Grabbing } else { Cursor::Grab })
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            on_drag(app, tx, (&id, &key), at, drag);
        })
        .on_key(move |app: &mut App, key: &KeyEvent, tx: &mut Tx| {
            let to = match key.key {
                Key::Up => at.checked_sub(1),
                Key::Down => Some(at + 1),
                _ => return false,
            };
            if let Some(to) = to {
                place(app, tx, &moved, &pressed, to);
            }
            true
        })
        .child(icon(Icon::GripVertical, 14.0).color(c.text_faint))
}

fn on_drag(
    app: &mut App,
    tx: &mut Tx,
    (id, route): (&Arc<str>, &Arc<str>),
    from: usize,
    drag: &Drag,
) {
    match drag.phase {
        DragPhase::Down => tx.live_only(),
        DragPhase::Move => {
            state(app).dragging = Some(Held { route: Arc::clone(route), from, dy: drag.dy });
            tx.animated();
        }
        DragPhase::Up => {
            tx.animated();
            let held = state(app).dragging.take().filter(|_| !drag.cancelled());
            let count = t3_backend::connection(app, id).map(|info| info.routes.len());
            if let Some((held, count)) = held.zip(count) {
                place(app, tx, id, route, held.to(count));
            }
        }
    }
}

/// Moves a route to another place in the order.
fn place(app: &mut App, tx: &mut Tx, id: &str, route: &str, to: usize) {
    let Some(info) = t3_backend::connection(app, id) else { return };
    let mut order: Vec<_> = info.routes.iter().map(|route| Arc::clone(&route.id)).collect();
    let Some(from) = order.iter().position(|known| **known == *route) else { return };
    if to == from || to >= order.len() {
        return;
    }
    let moved = order.remove(from);
    order.insert(to, moved);
    t3_backend::reorder_routes(app, tx, id, &order);
    tx.animated();
}

fn remove(app: &App, info: &ConnectionInfo, route: &RouteInfo, name: &str) -> El {
    let label = t(app, "Remove {route} route", &[("route", name.into())]);
    let (id, name) = (Arc::clone(&info.id), name.to_owned());
    let (route, address) = (Arc::clone(&route.id), route.address.clone());
    Button::icon(Icon::X, label)
        .key(format!("route-remove-{id}-{route}"))
        .kind(ButtonKind::GhostMuted)
        .size(ButtonSize::Xs)
        .tooltip(t(app, "Remove route", &[]))
        .on_press(move |app, tx| {
            let title = t(app, "Remove {route} route?", &[("route", name.as_str().into())]);
            let (id, route) = (Arc::clone(&id), Arc::clone(&route));
            let question = Confirm::new(title)
                .body(address.clone())
                .action(t(app, "Remove", &[]))
                .cancel_label(t(app, "Cancel", &[]))
                .danger()
                .on_confirm(move |app, tx| {
                    t3_backend::remove_route(app, tx, &id, &route);
                    tx.animated();
                });
            t3_ui::confirm(app, tx, question);
        })
        .build(app)
}
