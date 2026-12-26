//! The thread's machine out of reach, one way for each value of `AWAY`.

use rune::Tx;
use rune::credentials::Credentials;
use t3_backend::{
    Blocked, ConnectionEvents, Connector, Failure, FailureKind, Link, Message, OnClose,
};
use t3_core::App;
use t3_store::fixtures::ENVIRONMENT;

/// Where nothing answers.
const NOWHERE: &str = "http://127.0.0.1:9";

fn away() -> Option<String> {
    std::env::var("AWAY").ok()
}

/// Keeps the backend from starting a real server.
pub fn prepare() {
    // SAFETY: no other thread runs yet.
    unsafe {
        std::env::set_var("T3_URL", NOWHERE);
        std::env::set_var("T3_TOKEN", "none");
    }
}

/// Whether the machine is away.
pub fn register(app: &mut App) -> bool {
    let Some(away) = away() else { return false };
    t3_backend::register(app);
    if away == "signed-out" {
        let config = t3_cloud::Config {
            clerk: NOWHERE.into(),
            relay: NOWHERE.into(),
            hosted_app: NOWHERE.into(),
            template: String::new(),
            redirect: String::new(),
        };
        let store = Credentials::memory();
        let service = format!("codes.t3.connect/{}", NOWHERE.trim_start_matches("http://"));
        store.write_account(&service, "clerk-client", b"saved").expect("memory takes it");
        t3_cloud::register_with(app, Some(config), store);
        return true;
    }
    let handle = app.handle.clone().expect("the demo gives the app a handle");
    handle.update(move |app: &mut App, tx: &mut Tx| {
        t3_backend::add_connector(app, tx, ENVIRONMENT, "Studio", Box::new(Stub(away.clone())));
        if away == "off" {
            t3_backend::set_enabled(app, tx, ENVIRONMENT, false);
        }
    });
    true
}

struct Stub(String);

impl Connector for Stub {
    fn open(&mut self, _: OnClose, _: &mut ConnectionEvents) -> Result<Link, Failure> {
        let words = |words: &'static str| Message::new(words).with("host", "studio");
        Err(match self.0.as_str() {
            "refused" => {
                Failure::blocked(Blocked::Authentication, "The environment credential is invalid.")
            }
            "approval" => Failure {
                kind: FailureKind::ApprovalPending,
                ..Failure::transient("This device is waiting for approval on the host.")
            },
            _ => Failure::transient(words(
                "T3 Code on {host} did not answer\nMake sure T3 Code is running on {host}.",
            )),
        })
    }
}
