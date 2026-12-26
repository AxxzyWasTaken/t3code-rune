//! The ways to reach one machine. They are tried in the saved order. Each try first asks every
//! address, without a token, whether the right machine is there, so an address the computer has
//! moved away from costs a moment instead of a whole connection attempt.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use url::{Host, Url};

use crate::catalog::{Address, Route};
use crate::connection::{
    Blocked, ConnectionEvents, Connector, Failure, FailureKind, Link, OnClose,
};
use crate::http::Descriptor;
use crate::ssh::SshTarget;

/// How long an address may take to say who is there.
const CHECK_LIMIT: Duration = Duration::from_millis(2500);
/// Once a later address has answered, an earlier one that is still silent gets only this long.
const HEAD_START: Duration = Duration::from_secs(1);

/// What kind of address a route has. The order is the one new routes are put in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RouteKind {
    ThisDevice,
    Lan,
    Tailscale,
    Vpn,
    Public,
    Ssh,
}

/// One saved way to reach a machine.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteInfo {
    pub id: Arc<str>,
    pub kind: RouteKind,
    /// The host's name or number, with the user in front for SSH.
    pub host: String,
    /// A URL, or what the user would type after `ssh`.
    pub address: String,
    /// The last connection went over it.
    pub in_use: bool,
    /// The machine turned down this route's token.
    pub refused: bool,
}

impl Address {
    /// Two routes to the same address are one route.
    pub fn id(&self) -> String {
        match self {
            Self::Bearer { http_base } => http_base.trim_end_matches('/').to_owned(),
            Self::Ssh { target } => format!("ssh:{}", target.state_key()),
        }
    }

    pub fn shown(&self) -> String {
        match self {
            Self::Bearer { http_base } => http_base.clone(),
            Self::Ssh { target } => target.host_spec(),
        }
    }

    fn host(&self) -> String {
        match self {
            Self::Bearer { http_base } => {
                let url = Url::parse(http_base).ok();
                url.as_ref().and_then(Url::host_str).unwrap_or(http_base).to_owned()
            }
            Self::Ssh { target } => match &target.username {
                Some(user) => format!("{user}@{}", target.hostname),
                None => target.hostname.clone(),
            },
        }
    }

    pub fn ssh(&self) -> Option<&SshTarget> {
        match self {
            Self::Bearer { .. } => None,
            Self::Ssh { target } => Some(target),
        }
    }

    pub fn kind(&self) -> RouteKind {
        let Self::Bearer { http_base } = self else { return RouteKind::Ssh };
        let url = Url::parse(http_base).ok();
        match url.as_ref().and_then(Url::host) {
            Some(Host::Domain(name)) => name_kind(name.trim_end_matches('.')),
            Some(Host::Ipv4(ip)) => ip_kind(ip.into()),
            Some(Host::Ipv6(ip)) => ip_kind(ip.to_canonical()),
            None => RouteKind::Public,
        }
    }
}

/// Same rules as `directAddressKind` in `packages/client-runtime/src/connection/routes.ts`.
fn name_kind(name: &str) -> RouteKind {
    let ends = |endings: &[&str]| endings.iter().any(|ending| name.ends_with(ending));
    match name {
        "localhost" => RouteKind::ThisDevice,
        _ if ends(&[".ts.net"]) => RouteKind::Tailscale,
        _ if !name.contains('.') || name == "home.arpa" => RouteKind::Lan,
        _ if ends(&[".localhost", ".local", ".home.arpa", ".lan"]) => RouteKind::Lan,
        _ => RouteKind::Public,
    }
}

fn ip_kind(ip: IpAddr) -> RouteKind {
    match ip {
        ip if ip.is_loopback() => RouteKind::ThisDevice,
        IpAddr::V4(ip) => match ip.octets() {
            [100, 64..=127, ..] => RouteKind::Vpn,
            [0, ..] | [198, 18..=19, ..] => RouteKind::Lan,
            _ if ip.is_private() || ip.is_link_local() => RouteKind::Lan,
            _ => RouteKind::Public,
        },
        IpAddr::V6(ip) => match ip.segments() {
            [0xfd7a, 0x115c, 0xa1e0, ..] => RouteKind::Tailscale,
            _ if ip.is_unique_local() || ip.is_unicast_link_local() => RouteKind::Lan,
            _ if ip.to_ipv4() == Some(Ipv4Addr::UNSPECIFIED) => RouteKind::Lan,
            _ => RouteKind::Public,
        },
    }
}

/// Puts a route that was just paired in the list: in its own place when the address is known, and
/// else first among its kind.
pub fn insert(routes: &mut Vec<Route>, route: Route) {
    if let Some(known) = routes.iter_mut().find(|known| known.address.id() == route.address.id()) {
        *known = route;
        return;
    }
    let kind = route.address.kind();
    let at = routes.iter().position(|known| known.address.kind() >= kind);
    routes.insert(at.unwrap_or(routes.len()), route);
}

/// The routes of one machine, which the app changes while the connection's thread uses them.
#[derive(Clone, Default)]
pub struct Shared(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    routes: Vec<Route>,
    in_use: Option<String>,
    refused: Vec<String>,
}

impl Shared {
    pub fn new(routes: Vec<Route>) -> Self {
        Self(Arc::new(Mutex::new(State { routes, ..State::default() })))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The new list counts from the next try on. An open connection stays.
    pub fn set(&self, routes: Vec<Route>) {
        self.lock().routes = routes;
    }

    /// This route was just paired, so an earlier refusal says nothing about it any more.
    pub fn trust(&self, id: &str) {
        self.lock().refused.retain(|refused| refused != id);
    }

    pub fn infos(&self) -> Vec<RouteInfo> {
        let state = self.lock();
        let info = |route: &Route| {
            let id = route.address.id();
            RouteInfo {
                kind: route.address.kind(),
                host: route.address.host(),
                address: route
                    .address
                    .ssh()
                    .map_or_else(|| route.address.shown(), |target| target.alias.clone()),
                in_use: state.in_use.as_ref() == Some(&id),
                refused: state.refused.contains(&id),
                id: id.into(),
            }
        };
        state.routes.iter().map(info).collect()
    }

    /// The route in use, or the first one when none is.
    pub fn main(&self) -> Option<Address> {
        let state = self.lock();
        let used = |route: &&Route| Some(route.address.id()) == state.in_use;
        let route = state.routes.iter().find(used).or(state.routes.first());
        route.map(|route| route.address.clone())
    }

    fn tried(&self, address: &Address, result: &Result<Link, Failure>) {
        let id = address.id();
        let mut state = self.lock();
        match result {
            Ok(_) => {
                state.refused.retain(|refused| *refused != id);
                state.in_use = Some(id);
            }
            // SSH signs in anew by itself, so there it is the login that failed.
            Err(failure) if failure.is_sign_in() && address.ssh().is_none() => {
                if !state.refused.contains(&id) {
                    state.refused.push(id);
                }
            }
            Err(_) => {}
        }
    }
}

type Make = Box<dyn Fn(&Route) -> Box<dyn Connector> + Send>;

/// Reaches a machine over whichever of its routes works.
pub struct Routes {
    environment: String,
    shared: Shared,
    make: Make,
    /// Kept from one try to the next, because an SSH route holds its tunnel.
    ways: Vec<(Route, Box<dyn Connector>)>,
    /// Counts the tries that came down to an address that did not answer.
    turn: usize,
}

impl Routes {
    pub fn new(environment: String, shared: Shared, make: Make) -> Self {
        Self { environment, shared, make, ways: Vec::new(), turn: 0 }
    }

    /// Takes over changes to the list. A route that is gone is dropped rather than closed: closing
    /// would stop the server that the other routes still lead to.
    fn update(&mut self) {
        let routes = self.shared.lock().routes.clone();
        let mut old = std::mem::take(&mut self.ways);
        for route in routes {
            let known = old.iter().position(|(known, _)| *known == route);
            let way = match known {
                Some(at) => old.swap_remove(at),
                None => {
                    let connector = (self.make)(&route);
                    (route, connector)
                }
            };
            self.ways.push(way);
        }
    }

    fn attempt(
        &mut self,
        at: usize,
        on_close: &mut Option<OnClose>,
        events: &mut ConnectionEvents,
    ) -> Result<Link, Failure> {
        let (route, connector) = &mut self.ways[at];
        let ending = Arc::new(Mutex::new(Ending::default()));
        let heard = Arc::clone(&ending);
        let hear = Box::new(move |why| {
            let mut ending = heard.lock().unwrap_or_else(PoisonError::into_inner);
            ending.closed = Some(why);
            ending.tell();
        });
        let result = connector.open(hear, events);
        if result.is_ok() {
            let mut ending = ending.lock().unwrap_or_else(PoisonError::into_inner);
            ending.on_close = on_close.take();
            ending.tell();
        }
        self.shared.tried(&route.address, &result);
        result
    }
}

/// A socket can end while its route is still being opened. That must not look like the end of the
/// next route's socket, so the worker hears of it only for the route that connected.
#[derive(Default)]
struct Ending {
    closed: Option<String>,
    on_close: Option<OnClose>,
}

impl Ending {
    fn tell(&mut self) {
        if let Some(why) = self.closed.take_if(|_| self.on_close.is_some())
            && let Some(on_close) = self.on_close.take()
        {
            on_close(why);
        }
    }
}

impl Connector for Routes {
    fn open(&mut self, on_close: OnClose, events: &mut ConnectionEvents) -> Result<Link, Failure> {
        self.update();
        // With one route there is nothing to choose, so its connector does all of it.
        if let [(route, connector)] = &mut *self.ways {
            let result = connector.open(on_close, events);
            self.shared.tried(&route.address, &result);
            return result;
        }
        let mut on_close = Some(on_close);
        let addresses: Vec<_> = self.ways.iter().map(|(route, _)| route.address.clone()).collect();
        let mut checks = Checks::start(&self.environment, &addresses);
        let mut failures = Vec::new();
        loop {
            let next = events.within(2 * CHECK_LIMIT, move || Ok((checks.next(), checks)));
            let (next, back) = next?;
            checks = back;
            let Some(at) = next else { break };
            match self.attempt(at, &mut on_close, events) {
                Ok(link) => return Ok(link),
                Err(failure) if is_final(&failure) || events.is_interrupted() => {
                    return Err(failure);
                }
                Err(failure) => failures.push((at, failure)),
            }
        }
        let silent = checks.silent();
        failures.extend(checks.wrong());
        // It may only be slow. Trying each of them to the end would hold up the next try, so they
        // take turns.
        if !silent.is_empty() {
            let at = silent[self.turn % silent.len()];
            self.turn += 1;
            match self.attempt(at, &mut on_close, events) {
                Err(failure) if !is_final(&failure) && !events.is_interrupted() => {
                    failures.push((at, failure));
                }
                result => return result,
            }
        }
        Err(verdict(failures, |at| addresses[at].ssh().is_some()))
    }

    fn close(&mut self) {
        for (_, connector) in &mut self.ways {
            connector.close();
        }
    }
}

/// A server this app cannot talk to is the same server on every route.
fn is_final(failure: &Failure) -> bool {
    failure.kind == FailureKind::Blocked(Blocked::Unsupported)
}

/// What to say, and whether to go on trying, after every route failed. As long as one route may
/// come back by itself it goes on. The exception is SSH, which would ask for the password again.
fn verdict(mut failures: Vec<(usize, Failure)>, is_ssh: impl Fn(usize) -> bool) -> Failure {
    failures.sort_by_key(|(at, _)| *at);
    let is_blocked = |failure: &Failure| matches!(failure.kind, FailureKind::Blocked(_));
    let asks = failures.iter().position(|(at, failure)| is_ssh(*at) && is_blocked(failure));
    let passing = || failures.iter().position(|(_, failure)| !is_blocked(failure));
    let at = asks.or_else(passing).unwrap_or_default();
    failures.swap_remove(at).1
}

enum Check {
    Waiting,
    /// The right machine is there.
    Answered,
    /// SSH has no address to ask. It counts as there, but it is slow to start and may ask for a
    /// password, so it waits for the routes before it.
    Unasked,
    Silent,
    /// Something else is at this address.
    Wrong(Failure),
    Tried,
}

/// Asks all addresses at once who is there. The answer is public, so no token is sent for it.
struct Checks {
    started: Instant,
    found: Vec<Check>,
    answers: Receiver<(usize, Check)>,
}

impl Checks {
    fn start(environment: &str, addresses: &[Address]) -> Self {
        let (found_out, answers) = channel();
        let mut found = Vec::new();
        for (at, address) in addresses.iter().enumerate() {
            let Address::Bearer { http_base } = address else {
                found.push(Check::Unasked);
                continue;
            };
            found.push(Check::Waiting);
            let (http_base, environment) = (http_base.clone(), environment.to_owned());
            let found_out = found_out.clone();
            std::thread::spawn(move || {
                let there = Descriptor::fetch_within(&http_base, CHECK_LIMIT)
                    .and_then(|descriptor| descriptor.check(Some(&environment)));
                let check = match there {
                    Err(failure) if is_final(&failure) => Check::Answered,
                    Err(Failure { kind: FailureKind::Transient, .. }) => Check::Silent,
                    Err(failure) => Check::Wrong(failure),
                    Ok(()) => Check::Answered,
                };
                let _ = found_out.send((at, check));
            });
        }
        Self { started: Instant::now(), found, answers }
    }

    /// The next route to connect over: the first where the machine is, unless a better one may
    /// still answer. Blocks for that long.
    fn next(&mut self) -> Option<usize> {
        loop {
            while let Ok((at, check)) = self.answers.try_recv() {
                self.found[at] = check;
            }
            let mut found = self.found.iter();
            let waiting = found.clone().position(|check| matches!(check, Check::Waiting));
            let ready = found.position(|check| matches!(check, Check::Answered | Check::Unasked));
            let limit = match (ready, waiting) {
                (None, None) => return None,
                (Some(at), Some(first)) if first < at => match self.found[at] {
                    Check::Unasked => CHECK_LIMIT,
                    _ => HEAD_START,
                },
                (Some(at), _) => {
                    self.found[at] = Check::Tried;
                    return Some(at);
                }
                (None, Some(_)) => CHECK_LIMIT,
            };
            match self.answers.recv_timeout(limit.saturating_sub(self.started.elapsed())) {
                Ok((at, check)) => self.found[at] = check,
                Err(_) => self.give_up(ready),
            }
        }
    }

    /// Stops waiting for the routes before `before`, or for all of them.
    fn give_up(&mut self, before: Option<usize>) {
        let count = before.unwrap_or(self.found.len());
        for check in &mut self.found[..count] {
            if matches!(check, Check::Waiting) {
                *check = Check::Silent;
            }
        }
    }

    fn silent(&self) -> Vec<usize> {
        let silent = |at: &usize| matches!(self.found[*at], Check::Silent);
        (0..self.found.len()).filter(silent).collect()
    }

    fn wrong(self) -> impl Iterator<Item = (usize, Failure)> {
        self.found.into_iter().enumerate().filter_map(|(at, check)| match check {
            Check::Wrong(failure) => Some((at, failure)),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;
    use crate::connection::{Connection, ConnectionStatus, Phase, Update};

    const TEN_SECONDS: Duration = Duration::from_secs(10);

    fn bearer(http_base: &str) -> Route {
        Route { address: Address::Bearer { http_base: http_base.into() }, credential: None }
    }

    /// Answers every request as the machine `id`, after `delay`, and keeps what it was sent.
    fn host(id: &'static str, delay: Duration) -> (Route, Arc<Mutex<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let route = bearer(&format!("http://{}/", listener.local_addr().unwrap()));
        let requests = Arc::new(Mutex::new(String::new()));
        let kept = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                for line in lines.map_while(Result::ok).take_while(|line| !line.is_empty()) {
                    *kept.lock().unwrap() += &format!("{line}\n");
                }
                std::thread::sleep(delay);
                let body = format!(
                    r#"{{"environmentId":"{id}","label":"{id}","orchestrationProtocolVersion":2}}"#
                );
                let size = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {size}\r\nconnection: close\r\n\r\n{body}"
                );
            }
        });
        (route, requests)
    }

    /// Nothing listens here.
    fn nobody() -> Route {
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        bearer(&format!("http://{free}/"))
    }

    /// Runs one try over real connections and gives how it ended.
    fn one_try(routes: Vec<Route>, make: Make) -> ConnectionStatus {
        let connector = Routes::new("mine".into(), Shared::new(routes), make);
        let (report, reports) = channel();
        let connection = Connection::start(Box::new(connector), true, move |update| {
            if let Update::Status(status) = update {
                let _ = report.send(status);
            }
        });
        let mut reports = std::iter::from_fn(|| reports.recv_timeout(TEN_SECONDS).ok());
        let status = reports.find(|status| status.failure.is_some()).expect("the try ends");
        drop(connection);
        status
    }

    struct Fails(String, Failure, std::sync::mpsc::Sender<String>);

    impl Connector for Fails {
        fn open(&mut self, on_close: OnClose, _: &mut ConnectionEvents) -> Result<Link, Failure> {
            on_close("a socket that never got anywhere".into());
            let _ = self.2.send(self.0.clone());
            Err(self.1.clone())
        }
    }

    /// The routes that one try opens, in order, when none of them works.
    fn opened(routes: &[&Route], failure: &Failure) -> (Vec<String>, ConnectionStatus) {
        let (tried, log) = channel();
        let failure = failure.clone();
        let make = move |route: &Route| -> Box<dyn Connector> {
            Box::new(Fails(route.address.id(), failure.clone(), tried.clone()))
        };
        let routes = routes.iter().map(|route| (*route).clone()).collect();
        let status = one_try(routes, Box::new(make));
        (log.try_iter().collect(), status)
    }

    fn ids(routes: &[&Route]) -> Vec<String> {
        routes.iter().map(|route| route.address.id()).collect()
    }

    #[test]
    fn routes_are_tried_in_order_and_silent_ones_last() {
        let (slow, _) = host("mine", Duration::from_millis(300));
        let (fast, _) = host("mine", Duration::ZERO);
        let gone = nobody();
        let failure = Failure::transient("no");
        let (tried, status) = opened(&[&gone, &slow, &fast], &failure);
        assert_eq!(tried, ids(&[&slow, &fast, &gone]));
        assert_eq!(status.phase, Phase::Reconnecting);
    }

    #[test]
    fn an_address_that_never_answers_holds_up_the_next_only_for_a_moment() {
        let (stuck, _) = host("mine", TEN_SECONDS);
        let (far, _) = host("mine", Duration::ZERO);
        let start = Instant::now();
        let unsupported = Failure::blocked(Blocked::Unsupported, "too old");
        let (tried, status) = opened(&[&stuck, &far], &unsupported);
        // The same server on every route, so one answer is enough.
        assert_eq!(tried, ids(&[&far]));
        assert_eq!(status.phase, Phase::Blocked);
        assert!(start.elapsed() < CHECK_LIMIT, "{:?}", start.elapsed());
    }

    #[test]
    fn a_token_never_goes_to_another_machine() {
        let dir = std::env::temp_dir().join(format!("t3-routes-{}", crate::random::hex::<8>()));
        let secrets = crate::catalog::Secrets::new(&crate::paths::Home::at(&dir));
        secrets.write("mine", "the-token").unwrap();
        let paired = |routes: &[&Route]| {
            let secrets = secrets.clone();
            let make = move |route: &Route| -> Box<dyn Connector> {
                Box::new(crate::connectors::Paired {
                    http_base: route.address.shown(),
                    environment: "mine".into(),
                    token: "mine".into(),
                    secrets: secrets.clone(),
                })
            };
            one_try(routes.iter().map(|route| (*route).clone()).collect(), Box::new(make))
        };
        let (first, one) = host("other", Duration::ZERO);
        let (second, two) = host("another", Duration::ZERO);
        let gone = nobody();
        // Alone, and when every address is somebody else's, only the person can fix it.
        for routes in [vec![&first], vec![&first, &second]] {
            let status = paired(&routes);
            assert_eq!(status.phase, Phase::Blocked);
            let why = status.failure.unwrap().message.to_string();
            assert!(why.contains("different T3 Code install (other, not mine)"), "{why}");
        }
        // The machine may come back at the address that is silent now.
        assert_eq!(paired(&[&first, &gone]).phase, Phase::Reconnecting);
        let (right, asked) = host("mine", Duration::ZERO);
        paired(&[&first, &right]);
        assert!(asked.lock().unwrap().contains("Bearer the-token"));
        std::fs::remove_dir_all(dir).unwrap();
        for sent in [one, two] {
            let sent = sent.lock().unwrap();
            assert!(sent.starts_with("GET /.well-known/t3/environment"), "{sent}");
            assert!(!sent.contains("POST") && !sent.contains("the-token"), "{sent}");
        }
    }

    #[test]
    fn it_goes_on_while_a_route_may_come_back_unless_ssh_would_ask_again() {
        let blocked = || Failure::blocked(Blocked::Authentication, "no");
        let gone = || Failure::transient("gone");
        let kind = |failures, ssh: usize| verdict(failures, |at| at == ssh).kind;
        let no = FailureKind::Blocked(Blocked::Authentication);
        assert_eq!(kind(vec![(1, gone()), (0, blocked())], 9), FailureKind::Transient);
        assert_eq!(kind(vec![(0, blocked()), (1, blocked())], 9), no);
        assert_eq!(kind(vec![(1, blocked()), (0, gone())], 1), no);
    }

    #[test]
    fn a_new_route_goes_first_among_its_kind() {
        let ssh = Address::Ssh { target: SshTarget::new("box") };
        let mut routes = vec![Route { address: ssh, credential: None }];
        for base in [
            "https://t3.example/",
            "http://box.tail1.ts.net:3773/",
            "http://192.168.1.4:3773/",
            "http://box.local:3773/",
            "http://127.0.0.1:3773/",
            "http://100.101.1.2:3773/",
        ] {
            insert(&mut routes, bearer(base));
        }
        let kinds: Vec<_> = routes.iter().map(|route| route.address.kind()).collect();
        let expected = [
            RouteKind::ThisDevice,
            RouteKind::Lan,
            RouteKind::Lan,
            RouteKind::Tailscale,
            RouteKind::Vpn,
            RouteKind::Public,
            RouteKind::Ssh,
        ];
        assert_eq!(kinds, expected);
        assert_eq!(routes[1], bearer("http://box.local:3773/"));
    }

    #[test]
    fn an_address_says_what_network_it_is_on() {
        for (base, kind) in [
            ("http://localhost:1/", RouteKind::ThisDevice),
            ("http://[::1]:1/", RouteKind::ThisDevice),
            ("http://box/", RouteKind::Lan),
            ("http://172.31.11.134/", RouteKind::Lan),
            ("http://172.32.0.1/", RouteKind::Public),
            ("http://[fd12::1]/", RouteKind::Lan),
            ("http://[fd7a:115c:a1e0::1]/", RouteKind::Tailscale),
            ("https://a.b/", RouteKind::Public),
        ] {
            assert_eq!(bearer(base).address.kind(), kind, "{base}");
        }
    }
}
