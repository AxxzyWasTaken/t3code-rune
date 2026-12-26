//! Ports of other machines that are forwarded here, as
//! `apps/web/src/components/CommandPalettePortForwardItems.tsx`.

use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};
use t3_core::{App, EnvironmentId, StreamEvent, Subscription};
use t3_port_forward::{self as ports, Forward};
use t3_prefs::t;
use t3_ui::{Icon, Toast, copy, toast};

use crate::item::{Group, Item, Lead, Row, Under, rows as grouped};
use crate::rank::Query;
use crate::search;
use crate::state::{Page, palette_mut, push, refresh};

/// The open thread's dev servers, followed while [`Page::Ports`] is open.
#[derive(Default)]
pub struct Servers {
    _stream: Option<Subscription>,
    list: Vec<Server>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Server {
    port: u16,
    process_name: Option<String>,
    terminal: Option<Owner>,
    agent: Option<Owner>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Owner {
    thread_id: String,
}

/// Whether the palette has anything to offer here.
pub fn is_offered(app: &App) -> bool {
    ports::forwards(app).next().is_some() || !ports::sources(app).is_empty()
}

pub fn follow(app: &mut App) {
    let Some(thread) = t3_composer::current(app) else { return };
    if !ports::can_forward(app, &thread.environment) {
        return;
    }
    let mine = thread.thread.clone();
    let heard = move |app: &mut App, _: &mut Tx, event| {
        let StreamEvent::Values(mut values) = event else { return };
        let Some(Value::Array(servers)) = values.pop().map(|mut last| last["servers"].take())
        else {
            return;
        };
        let servers = servers.into_iter().filter_map(|it| serde_json::from_value(it).ok());
        let is_mine = |server: &Server| {
            let owners = [&server.terminal, &server.agent];
            owners.into_iter().flatten().any(|owner| *owner.thread_id == *mine)
        };
        palette_mut(app).servers.list = servers.filter(is_mine).collect();
        refresh(app, false);
    };
    let method = "subscribeDiscoveredLocalServers";
    let stream = app.subscribe(&thread.environment, method, json!({}), heard);
    palette_mut(app).servers = Servers { _stream: stream, list: Vec::new() };
}

fn item(key: String, title: String, run: impl Fn(&mut App, &mut Tx) + 'static) -> Item {
    Item::new(key, title, Lead::Icon(Icon::Cable), run)
}

pub fn rows(app: &App, servers: &Servers, typed: &str) -> Vec<Row> {
    let query = Query::new(typed);
    let found = |items| {
        search::filter(&query, items, true).into_iter().map(|(_, item)| item).collect::<Vec<_>>()
    };
    let (forwarded, startable) = (
        found(ports::forwards(app).map(|it| forwarded(app, it)).collect()),
        found(startable(app, servers, typed)),
    );
    if forwarded.is_empty() && startable.is_empty() && !query.is_empty() {
        return search::page(app, typed);
    }
    grouped(vec![
        Group::new("forwarded", t!(app, "Forwarded"), forwarded),
        Group::new("forward", t!(app, "Forward a port"), startable),
    ])
}

fn forwarded(app: &App, forward: &Forward) -> Item {
    let address = format!("localhost:{}", forward.local);
    let environment = ports::label(app, &forward.environment);
    let (port, page) = (forward.remote.to_string(), Page::Port(forward.clone()));
    let mut item = item(
        format!("port-forward:{}:{port}", forward.environment),
        address.clone(),
        move |app, tx| push(app, tx, page.clone(), ""),
    )
    .terms(&[&address, &port, &environment, "forwarded port"])
    .more();
    let note = t!(app, "Port {port} on {environment}", port = port, environment = environment);
    item.under = Under::Note(note);
    item
}

fn startable(app: &App, servers: &Servers, typed: &str) -> Vec<Item> {
    let sources = ports::sources(app);
    let here = t3_composer::current(app).map(|thread| thread.environment);
    let here = sources.iter().find(|(id, _)| Some(id) == here.as_ref());
    let mut items = Vec::new();
    for server in &servers.list {
        let Some((id, label)) = here else { break };
        if ports::find(app, id, server.port).is_some() {
            continue;
        }
        let port = server.port.to_string();
        let process = server.process_name.as_deref().unwrap_or_default();
        let title = t!(app, "Forward localhost:{port}", port = port.clone());
        let mut item = start(id, server.port, title).terms(&[&port, process, "forward"]);
        let note = [label.as_str(), process].into_iter().filter(|it| !it.is_empty());
        item.under = Under::Note(note.collect::<Vec<_>>().join(" · "));
        items.push(item);
    }
    if let Some(port) = typed_port(typed) {
        for (id, label) in &sources {
            let is_listed = Some(id) == here.map(|(id, _)| id)
                && servers.list.iter().any(|server| server.port == port);
            if is_listed || ports::find(app, id, port).is_some() {
                continue;
            }
            let written = port.to_string();
            let title = t!(
                app,
                "Forward port {port} from {environment}",
                port = written.clone(),
                environment = label
            );
            items.push(start(id, port, title).terms(&[&written, "forward"]));
        }
    }
    if items.is_empty() && !sources.is_empty() {
        let title = t!(app, "Type a port number to forward it");
        let mut hint = item("port-forward:hint".into(), title, |_, _| {});
        hint.disabled = true;
        items.push(hint);
    }
    items
}

fn typed_port(typed: &str) -> Option<u16> {
    let typed = typed.trim();
    if typed.len() > 5 || !typed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    typed.parse().ok().filter(|port| *port > 0)
}

#[test]
fn only_one_to_five_digits_in_the_tcp_port_range_are_offered() {
    assert_eq!(typed_port(" 65535 "), Some(65535));
    assert_eq!(typed_port("00001"), Some(1));
    for invalid in ["0", "65536", "+80", "000080", "80/tcp", ""] {
        assert_eq!(typed_port(invalid), None);
    }
}

fn start(environment: &EnvironmentId, port: u16, title: String) -> Item {
    let environment = environment.clone();
    item(format!("port-forward:start:{environment}:{port}"), title, move |app, tx| {
        ports::start(app, tx, &environment, port, move |app, tx, done| {
            let told = match done {
                Ok(forward) => {
                    let title = t!(app, "Forwarded port {port}", port = port.to_string());
                    Toast::success(title).description(t!(
                        app,
                        "Apps on this machine reach it at localhost:{port}.",
                        port = forward.local.to_string()
                    ))
                }
                Err(failure) => {
                    Toast::error(t!(app, "Unable to run command")).description(failure.message(app))
                }
            };
            toast(app, tx, told);
        });
    })
}

/// What can be done with one forward.
pub fn actions(app: &App, forward: &Forward) -> Group {
    let title = format!("localhost:{}", forward.local);
    if !ports::forwards(app).any(|it| it == forward) {
        return Group::new("port-forward", title, Vec::new());
    }
    let (open, address, stopped) = (forward.url(), forward.url(), forward.clone());
    let items = vec![
        Item::new(
            "port-forward:open",
            t!(app, "Open in browser"),
            Lead::Icon(Icon::ExternalLink),
            move |app, tx| t3_ui::open_link(app, tx, &open),
        )
        .terms(&["open", "browser"]),
        Item::new(
            "port-forward:copy",
            t!(app, "Copy address"),
            Lead::Icon(Icon::ClipboardCopy),
            move |_, tx| copy(tx, address.clone()),
        )
        .terms(&["copy", "address", "url"]),
        Item::new(
            "port-forward:stop",
            t!(app, "Stop forwarding"),
            Lead::Icon(Icon::Square),
            move |app, tx| ports::stop(app, tx, &stopped.environment, stopped.remote),
        )
        .terms(&["stop", "remove", "close"]),
    ];
    Group::new("port-forward", title, items)
}
