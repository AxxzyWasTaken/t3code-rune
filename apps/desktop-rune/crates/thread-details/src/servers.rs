//! Dev servers the thread's terminals and agents left running.

use rune::{El, Tx, col, row, text};
use serde_json::json;
use t3_core::{App, ThreadRef, intent};
use t3_port_forward as ports;
use t3_prefs::{server, t, t_in};
use t3_ui::{ButtonKind, Icon, Toast, font, motion, toast};

use crate::feed::LocalServer;
use crate::row::{self as rows, action, lines, more, pressable, section};
use crate::state::{begin, finish, fold, is_busy, set_shown, shown, state};

const PAGE: usize = 4;

fn is_of(server: &LocalServer, thread: &ThreadRef) -> bool {
    let owners = [&server.terminal, &server.agent];
    owners.into_iter().flatten().any(|owner| *owner.thread_id == *thread.thread)
}

pub(crate) fn section_of(app: &App, thread: &ThreadRef) -> Option<El> {
    let servers: Vec<_> = state(app).live.servers.iter().filter(|it| is_of(it, thread)).collect();
    if servers.is_empty() {
        return None;
    }
    let list = fold(thread, "servers");
    let count = shown(app, &list, PAGE);
    let hidden = servers.len().saturating_sub(count);
    let mut body: Vec<El> = Vec::new();
    for (index, server) in servers.iter().enumerate() {
        let row = line(app, thread, server);
        body.push(motion::expand(
            format!("server-{}-{}", server.host, server.port),
            index < count,
            row,
        ));
    }
    if servers.len() > PAGE {
        let next = if hidden > 0 { count + PAGE } else { PAGE };
        body.push(more(
            app,
            "servers",
            hidden == 0,
            hidden.min(PAGE),
            move |app: &mut App, tx: &mut Tx| {
                set_shown(app, tx, &list, next);
            },
        ));
    }
    let title = t_in(app, "thread details section: running dev servers", "Servers", &[]);
    Some(section(app, &title, Vec::new(), body))
}

fn line(app: &App, thread: &ThreadRef, server: &LocalServer) -> El {
    let c = &app.colors;
    let port = i64::from(server.port);
    let name = format!("localhost:{}", server.port);
    let started_by = if server.terminal.is_some() { "Terminal" } else { "Agent" };
    let started_by = t_in(app, "who started a dev server", started_by, &[]);
    let forward = ports::find(app, &thread.environment, server.port);
    // First, so a narrow card cuts off the less useful parts.
    let forwarded = forward.map(|forward| {
        let port = forward.local.to_string();
        let context = "a remote dev server reachable on this machine's port";
        t_in(app, context, "Forwarded to :{port}", &[("port", port.into())])
    });
    let detail = [forwarded, Some(started_by), server.process_name.clone()];
    let detail = detail.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let click = if cfg!(target_os = "macos") { "⌘-click" } else { "Ctrl-click" };
    let tip =
        t3_prefs::t!(app, "Open in the browser panel. {click} for your browser.", click = click);

    let words = col()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
        .gap(2.0)
        .child(text(name.clone()).font(font::ROW_MEDIUM).color(c.text_prose).truncate())
        .child(text(detail.clone()).font(font::TINY).color(c.text_muted).truncate());
    let (reference, url) = (thread.clone(), server.url.clone());
    let can_stop = server::capability(app, &thread.environment, "localServerStop");
    let stop = server.pid.filter(|_| can_stop).map(|pid| {
        let what = format!("server-{}-{}", server.host, server.port);
        let environment = thread.environment.clone();
        let payload = json!({ "pid": pid, "port": server.port });
        let key = format!("{what}-stop");
        let button = action(
            key.clone(),
            Icon::Square,
            t3_prefs::t!(app, "Stop localhost:{port}", port = port),
        )
        .kind(ButtonKind::GhostDanger)
        .tooltip(t(app, "Stop server", &[]))
        .tooltip_side(rune::Side::Left)
        .busy(is_busy(app, &what))
        .on_press(move |app, tx| {
            if !begin(app, tx, &what) {
                return;
            }
            let what = what.clone();
            app.call(
                &environment,
                "preview.stopLocalServer",
                payload.clone(),
                move |app, tx, done| {
                    finish(app, tx, &what);
                    if let Err(error) = done {
                        let title = t(app, "Could not stop server", &[]);
                        toast(app, tx, Toast::error(title).description(error.to_string()));
                    }
                },
            );
        })
        .build(app);
        motion::reveal_on_hover(button, key)
    });
    let cable = (forward.is_some() || ports::can_forward(app, &thread.environment))
        .then(|| cable(app, thread, server.port, forward));
    let body = row()
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .hover_group()
        .help(lines([Some(tip)]))
        .help_side(rune::Side::Left)
        .child(rows::mark(app, Icon::Globe))
        .child(words)
        .child(row().gap(2.0).children(cable).children(stop));
    pressable(app, body, format!("{name}, {detail}"), move |app: &mut App, tx: &mut Tx| {
        if tx.mods().cmd || tx.mods().ctrl {
            ports::open_link(app, tx, &reference.environment, &url);
            return;
        }
        let panel = intent::Panel::Browser { url: Some(url.clone()) };
        app.emit(tx, intent::OpenPanel { thread: reference.clone(), panel });
    })
}

/// Forwards the server's port to this computer, or stops that.
fn cable(app: &App, thread: &ThreadRef, port: u16, forward: Option<&ports::Forward>) -> El {
    let environment = thread.environment.clone();
    let (label, tip) = match forward {
        Some(forward) => (
            t3_prefs::t!(app, "Stop forwarding localhost:{port}", port = port.to_string()),
            t3_prefs::t!(
                app,
                "Forwarded to localhost:{port} on this machine. Click to stop.",
                port = forward.local.to_string()
            ),
        ),
        None => (
            t3_prefs::t!(app, "Forward localhost:{port} to this machine", port = port.to_string()),
            t(app, "Forward to this machine, for any app here", &[]),
        ),
    };
    let on = forward.is_some();
    let what = format!("forward-{environment}-{port}");
    let key = format!("server-{port}-forward");
    let button = action(key.clone(), Icon::Cable, label)
        .pressed(on)
        .tooltip(tip)
        .tooltip_side(rune::Side::Left)
        .busy(is_busy(app, &what))
        .on_press(move |app, tx| {
            if on {
                return ports::stop(app, tx, &environment, port);
            }
            if !begin(app, tx, &what) {
                return;
            }
            let what = what.clone();
            ports::start(app, tx, &environment, port, move |app, tx, done| {
                finish(app, tx, &what);
                if let Err(failure) = done {
                    let title =
                        t3_prefs::t!(app, "Could not forward port {port}", port = port.to_string());
                    toast(app, tx, Toast::error(title).description(failure.message(app)));
                }
            });
        })
        .build(app);
    // A forward stays in sight: it holds a port on this computer.
    if on { button } else { motion::reveal_on_hover(button, key) }
}
