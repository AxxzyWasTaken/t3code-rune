//! A stand-in server: it signs anybody in, updates its providers and itself when asked, and is away
//! for a moment before it comes back as the new version.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

const AT: &str = "2026-01-01T09:00:00.000Z";

pub struct Machine {
    pub id: &'static str,
    pub label: &'static str,
    pub version: &'static str,
    /// `serverSelfUpdate`, or none for a server that cannot.
    pub method: Option<&'static str>,
    pub running: usize,
    /// Drivers that are behind.
    pub providers: &'static [&'static str],
    /// The first update of its server fails.
    pub fails: bool,
    pub continues: bool,
}

struct State {
    machine: Machine,
    version: String,
    outdated: Vec<&'static str>,
    away_until: Instant,
    starts: usize,
    fails: bool,
    /// The update its last start came from.
    outcome: Value,
}

type Shared = Arc<Mutex<State>>;

/// Gives the address it listens on.
pub fn start(machine: Machine) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    let state = Arc::new(Mutex::new(State {
        version: machine.version.to_owned(),
        outdated: machine.providers.to_vec(),
        away_until: Instant::now(),
        starts: 0,
        fails: machine.fails,
        outcome: Value::Null,
        machine,
    }));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let state = Arc::clone(&state);
            std::thread::spawn(move || answer(stream, &state));
        }
    });
    url
}

fn answer(mut stream: TcpStream, state: &Shared) {
    if state.lock().unwrap().away_until > Instant::now() {
        return;
    }
    let mut head = [0; 4096];
    let count = stream.peek(&mut head).unwrap_or_default();
    let path = String::from_utf8_lossy(&head[..count]);
    let path = path.split(' ').nth(1).unwrap_or_default().to_owned();
    if path.starts_with("/ws") {
        let socket = tungstenite::accept(stream).expect("a WebSocket");
        return Socket { socket, state: Arc::clone(state), config: Value::Null }.serve();
    }
    let _ = stream.read(&mut head);
    let known = state.lock().unwrap();
    let reply = match path.as_str() {
        "/.well-known/t3/environment" => json!({ "environmentId": known.machine.id,
            "label": known.machine.label, "orchestrationProtocolVersion": 2 }),
        "/oauth/token" => json!({ "access_token": "token" }),
        "/api/auth/websocket-ticket" => json!({ "ticket": "ticket" }),
        "/api/auth/session" => json!({ "authenticated": true,
            "permissions": ["environment:maintain", "providers:manage"] }),
        _ => json!({}),
    }
    .to_string();
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
        reply.len()
    );
    let _ = stream.write_all(format!("{head}{reply}").as_bytes());
}

struct Socket {
    socket: WebSocket<TcpStream>,
    state: Shared,
    config: Value,
}

impl Socket {
    fn serve(mut self) {
        while let Ok(message) = self.socket.read() {
            let Message::Text(frame) = message else { continue };
            let request: Value = serde_json::from_str(&frame).expect("JSON");
            if request["_tag"] == "Request" && !self.reply(&request) {
                return;
            }
        }
    }

    fn send(&mut self, message: Value) {
        let _ = self.socket.send(Message::text(message.to_string()));
    }

    fn chunk(&mut self, id: &Value, value: Value) {
        self.send(json!({ "_tag": "Chunk", "requestId": id, "values": [value] }));
    }

    fn ok(&mut self, id: &Value, value: Value) {
        let exit = json!({ "_tag": "Success", "value": value });
        self.send(json!({ "_tag": "Exit", "requestId": id, "exit": exit }));
    }

    /// False when the server goes away.
    fn reply(&mut self, request: &Value) -> bool {
        let (id, input) = (&request["id"], &request["payload"]);
        let tag = request["tag"].as_str().unwrap_or_default();
        match tag {
            "subscribeServerConfig" => {
                self.config = id.clone();
                let config = self.config();
                self.chunk(id, json!({ "version": 1, "type": "snapshot", "config": config }));
            }
            "subscribeServerLifecycle" => {
                let known = self.state.lock().unwrap();
                let ready = json!({ "at": known.starts.to_string(), "updateOutcome": known.outcome,
                    "environment": { "serverVersion": known.version } });
                drop(known);
                self.chunk(id, json!({ "type": "ready", "payload": ready }));
            }
            "orchestration.subscribeShell" => {
                let count = self.state.lock().unwrap().machine.running;
                let threads: Vec<Value> = (0..count).map(thread).collect();
                let snapshot = json!({ "snapshotSequence": 1, "projects": [], "threads": threads });
                self.chunk(id, json!({ "kind": "snapshot", "snapshot": snapshot }));
            }
            "server.updateProvider" => {
                eprintln!("{} {tag} {input}", self.state.lock().unwrap().machine.label);
                std::thread::sleep(Duration::from_millis(1500));
                let driver = input["provider"].as_str().unwrap_or_default();
                self.state.lock().unwrap().outdated.retain(|known| *known != driver);
                let providers = self.providers();
                let payload = json!({ "providers": providers });
                let config = self.config.clone();
                let news = json!({ "version": 1, "type": "providerStatuses", "payload": payload });
                self.chunk(&config, news);
                self.ok(id, payload);
            }
            "server.updateServerWithProgress" => return self.update(id, input),
            "server.refreshProviders" => {
                std::thread::sleep(Duration::from_millis(800));
                self.ok(id, json!({}));
            }
            tag if tag.starts_with("subscribe") || tag.contains(".subscribe") => {}
            _ => self.ok(id, json!({})),
        }
        true
    }

    fn update(&mut self, id: &Value, input: &Value) -> bool {
        let label = self.state.lock().unwrap().machine.label;
        eprintln!("{label} server.updateServerWithProgress {input}");
        self.chunk(id, json!({ "type": "progress", "stage": "downloading" }));
        std::thread::sleep(Duration::from_millis(1500));
        if std::mem::take(&mut self.state.lock().unwrap().fails) {
            let error =
                json!({ "_tag": "ServerSelfUpdateError", "reason": "No space left on device." });
            let cause = json!([{ "_tag": "Fail", "error": error }]);
            let exit = json!({ "_tag": "Failure", "cause": cause });
            self.send(json!({ "_tag": "Exit", "requestId": id, "exit": exit }));
            return true;
        }
        let target = input["targetVersion"].clone();
        let result =
            json!({ "targetVersion": target, "method": "boot-service", "updateId": "one" });
        self.chunk(id, json!({ "type": "complete", "result": result }));
        self.ok(id, Value::Null);
        std::thread::sleep(Duration::from_millis(300));
        let mut known = self.state.lock().unwrap();
        known.version = target.as_str().unwrap_or_default().to_owned();
        known.outcome = json!({ "id": "one", "status": "committed", "targetVersion": target });
        known.starts += 1;
        let away = std::env::var("AWAY").ok().and_then(|seconds| seconds.parse().ok());
        known.away_until = Instant::now() + Duration::from_secs_f32(away.unwrap_or(2.0));
        false
    }

    fn providers(&self) -> Vec<Value> {
        let known = self.state.lock().unwrap();
        let provider = |driver: &&str| {
            let is_behind = known.outdated.contains(driver);
            json!({ "instanceId": driver, "driver": driver, "enabled": true, "installed": true,
                "status": "ready", "checkedAt": AT, "auth": { "status": "authenticated" },
                "updateState": { "status": if is_behind { "idle" } else { "succeeded" } },
                "versionAdvisory": { "latestVersion": "2.0.0", "canUpdate": true,
                    "updateCommand": "npm install",
                    "status": if is_behind { "behind_latest" } else { "current" } } })
        };
        known.machine.providers.iter().map(provider).collect()
    }

    fn config(&self) -> Value {
        let providers = self.providers();
        let known = self.state.lock().unwrap();
        json!({
            "environment": { "serverVersion": known.version, "capabilities": {
                "serverSelfUpdate": known.machine.method, "serverSelfUpdateProgress": true,
            } },
            "providers": providers,
            "settings": { "continueThreadsAfterServerUpdate": known.machine.continues },
            "keybindings": [],
        })
    }
}

fn thread(at: usize) -> Value {
    json!({
        "id": format!("thread-{at}"), "projectId": "p", "createdAt": AT, "updatedAt": AT,
        "status": "running", "title": "Fix the billing export", "latestRunId": "now",
        "modelSelection": { "instanceId": "codex", "model": "gpt" },
        "lineage": { "rootThreadId": format!("thread-{at}") },
    })
}
