//! A stand-in server whose only agent has a problem, one for each value of `SHOW`.

use std::net::TcpListener;

use serde_json::{Value, json};
use tungstenite::Message;

/// What the server says about the agent, or none for a `show` without a problem.
pub fn problem(show: &str) -> Option<Value> {
    let signed_out = json!({ "status": "unauthenticated" });
    let setup = json!({ "canInstall": true, "canAuthenticate": true });
    let advice = |status: &str, message: &str| json!({ "status": status, "message": message });
    Some(match show {
        "missing" => json!({ "installed": false, "status": "error", "setup": setup }),
        "signed-out" => json!({ "status": "error", "auth": signed_out, "setup": setup }),
        "signed-out-cli" => json!({ "status": "error", "auth": signed_out }),
        "failed" => json!({
            "status": "error", "setup": setup,
            "message": "The Claude CLI stopped while it was asked for its version. Its output was: `error while loading shared libraries: libssl.so.3: cannot open shared object file: No such file or directory`. Install the library or reinstall the CLI, then refresh.",
        }),
        "unsupported" => json!({ "compatibilityAdvisory": advice(
            "unsupported", "T3 Code needs Claude 2.0 or newer. Update it to keep all features.") }),
        "broken" => json!({ "status": "warning", "compatibilityAdvisory": advice(
            "broken", "This version loses replies. Update Claude to 1.9.3.") }),
        _ => return None,
    })
}

/// Lists the agent with `problem`, and never answers a refresh.
pub fn start(problem: Value) -> String {
    let mut agent = json!({
        "instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true, "installed": true,
        "status": "ready", "auth": { "status": "authenticated" }, "version": "1.9.2",
        "models": [{ "slug": "claude-sonnet-4-5", "name": "Claude Sonnet 4.5" }],
    });
    for (key, value) in problem.as_object().expect("an object") {
        agent[key] = value.clone();
    }
    let config = json!({
        "environment": { "capabilities": {} }, "providers": [agent],
        "settings": { "providerInstances": { "claudeAgent": { "driver": "claudeAgent", "enabled": true } } },
    });
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let url = format!("ws://{}/ws", listener.local_addr().expect("an address"));
    std::thread::spawn(move || {
        let stream = listener.accept().expect("the app connects").0;
        let mut socket = tungstenite::accept(stream).expect("a WebSocket");
        while let Ok(message) = socket.read() {
            let Message::Text(frame) = message else { continue };
            let request: Value = serde_json::from_str(&frame).expect("JSON");
            if request["tag"] == "subscribeServerConfig" {
                let chunk = json!({ "_tag": "Chunk", "requestId": request["id"],
                    "values": [{ "version": 1, "type": "snapshot", "config": config }] });
                let _ = socket.send(Message::text(chunk.to_string()));
            }
        }
    });
    url
}
