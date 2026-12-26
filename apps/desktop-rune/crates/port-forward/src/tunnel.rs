//! The way to another machine's localhost: one WebSocket per connection to its server's
//! `/api/preview/tunnel`, opened with a ticket. Everything here blocks.

use std::io::Read;
use std::net::{Ipv4Addr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use t3_cloud::Signer;
use t3_store::Timestamp;
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::HandshakeError;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

pub type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Also how long a new connection waits for a machine that is being connected again.
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
const ARRIVAL_LIMIT: Duration = Duration::from_secs(3);
/// The server's word that it was reached and could not connect to the port itself.
const PORT_REFUSED: &str = "x-t3-tunnel-port-refused";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The machine was reached, and nothing listens on the port.
    Port,
    /// The machine does not let this app use its tunnel.
    Denied,
    Unreachable,
}

pub struct Route {
    /// Without a slash at the end.
    http_base: String,
    signer: Signer,
    /// Held while asking for one, so a page's many connections ask once.
    ticket: Mutex<Option<Ticket>>,
}

struct Ticket {
    ticket: String,
    expires: Timestamp,
}

/// How to reach one machine now. It outlives the machine's connections, and with it the forwards.
#[derive(Default)]
pub struct Access {
    current: Mutex<Option<Arc<Route>>>,
    changed: Condvar,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Access {
    /// Does not block for longer than another thread takes to copy the route.
    pub fn set(&self, route: Option<Arc<Route>>) {
        let mut current = lock(&self.current);
        *current = route;
        self.changed.notify_all();
    }

    pub fn stop(&self, stopped: &AtomicBool) {
        let _current = lock(&self.current);
        stopped.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }

    pub fn dial(&self, port: u16, stopped: &AtomicBool) -> Result<Socket, Refusal> {
        let current = lock(&self.current);
        let (current, _) = self
            .changed
            .wait_timeout_while(current, CONNECT_LIMIT, |route| {
                route.is_none() && !stopped.load(Ordering::SeqCst)
            })
            .unwrap_or_else(PoisonError::into_inner);
        let route = current.clone().ok_or(Refusal::Unreachable)?;
        drop(current);
        route.dial(port, stopped)
    }
}

impl Route {
    pub fn new(http_base: String, signer: Signer) -> Arc<Self> {
        Arc::new(Self { http_base, signer, ticket: Mutex::default() })
    }

    /// Connects to a port of the machine's localhost.
    fn dial(&self, port: u16, stopped: &AtomicBool) -> Result<Socket, Refusal> {
        let until = Instant::now() + CONNECT_LIMIT;
        let ticket = {
            let mut held = lock(&self.ticket);
            if stopped.load(Ordering::SeqCst) || Instant::now() >= until {
                return Err(Refusal::Unreachable);
            }
            match held.as_ref().filter(|it| it.expires > Timestamp::now().plus(30_000)) {
                Some(it) => it.ticket.clone(),
                None => {
                    let ticket = new_ticket(self)?;
                    held.insert(ticket).ticket.clone()
                }
            }
        };
        if stopped.load(Ordering::SeqCst) {
            return Err(Refusal::Unreachable);
        }
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("wsTicket", &ticket)
            .append_pair("port", &port.to_string())
            .finish();
        // `http` becomes `ws` and `https` becomes `wss`.
        let base = self.http_base.replacen("http", "ws", 1);
        open(&format!("{base}/api/preview/tunnel?{query}"))
    }

    /// Whether the machine's localhost is this computer's own, where a forward would only loop: a
    /// saved address can lead back here. Tells by sending a secret to a port here through it.
    pub fn leads_here(&self) -> Result<bool, Refusal> {
        let probe =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| Refusal::Unreachable)?;
        let port = probe.local_addr().map_err(|_| Refusal::Unreachable)?.port();
        let mut socket = match self.dial(port, &AtomicBool::new(false)) {
            Err(Refusal::Port) => return Ok(false),
            answer => answer?,
        };
        let secret = t3_store::new_id();
        let sent = socket.send(Message::binary(secret.as_bytes().to_vec()));
        sent.map_err(|_| Refusal::Unreachable)?;
        let until = Instant::now() + ARRIVAL_LIMIT;
        probe.set_nonblocking(true).map_err(|_| Refusal::Unreachable)?;
        while Instant::now() < until {
            let Ok((mut caller, _)) = probe.accept() else {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            };
            let mut heard = vec![0; secret.len()];
            let ready = caller.set_nonblocking(false).is_ok()
                && caller.set_read_timeout(Some(ARRIVAL_LIMIT)).is_ok();
            if ready && caller.read_exact(&mut heard).is_ok() && heard == secret.as_bytes() {
                return Ok(true);
            }
        }
        // Something took the connection, and not here. Another try asks for another port.
        Err(Refusal::Unreachable)
    }
}

fn new_ticket(route: &Route) -> Result<Ticket, Refusal> {
    let ask = |path: &str| -> Result<Value, ureq::Error> {
        let url = format!("{}/api/auth/websocket-ticket{path}", route.http_base);
        let ask = route.signer.sign(ureq::post(url)).config();
        let ask = ask.timeout_global(Some(CONNECT_LIMIT)).build();
        ask.send_empty()?.body_mut().with_config().limit(64 * 1024).read_json()
    };
    let reply = match ask("/media") {
        // Servers before this route give the same ticket under the older one.
        Err(ureq::Error::StatusCode(404 | 405)) => ask(""),
        reply => reply,
    };
    match reply {
        Ok(reply) => {
            let ticket = reply["ticket"].as_str().ok_or(Refusal::Unreachable)?.to_owned();
            let expires =
                reply["expiresAt"].as_str().and_then(Timestamp::parse).unwrap_or_default();
            Ok(Ticket { ticket, expires })
        }
        Err(ureq::Error::StatusCode(401 | 403)) => Err(Refusal::Denied),
        Err(_) => Err(Refusal::Unreachable),
    }
}

fn open(url: &str) -> Result<Socket, Refusal> {
    let unreachable = |_| Refusal::Unreachable;
    let request = url.into_client_request().map_err(|_| Refusal::Unreachable)?;
    let uri = request.uri();
    let host = uri.host().ok_or(Refusal::Unreachable)?.trim_matches(['[', ']']);
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    let stream = (host, port)
        .to_socket_addrs()
        .map_err(unreachable)?
        .find_map(|address| TcpStream::connect_timeout(&address, CONNECT_LIMIT).ok())
        .ok_or(Refusal::Unreachable)?;
    stream.set_read_timeout(Some(CONNECT_LIMIT)).map_err(unreachable)?;
    stream.set_write_timeout(Some(CONNECT_LIMIT)).map_err(unreachable)?;
    stream.set_nodelay(true).map_err(unreachable)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(1024 * 1024))
        .max_frame_size(Some(1024 * 1024))
        .max_write_buffer_size(256 * 1024);
    match tungstenite::client_tls_with_config(request, stream, Some(config), None) {
        Ok((socket, _)) => Ok(socket),
        Err(HandshakeError::Failure(tungstenite::Error::Http(reply))) => {
            Err(if reply.headers().contains_key(PORT_REFUSED) {
                Refusal::Port
            } else if matches!(reply.status().as_u16(), 401 | 403) {
                Refusal::Denied
            } else {
                Refusal::Unreachable
            })
        }
        Err(_) => Err(Refusal::Unreachable),
    }
}

pub fn tcp(socket: &Socket) -> std::io::Result<&TcpStream> {
    match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => Ok(stream),
        MaybeTlsStream::Rustls(stream) => Ok(&stream.sock),
        _ => Err(std::io::Error::other("unsupported TLS stream")),
    }
}
