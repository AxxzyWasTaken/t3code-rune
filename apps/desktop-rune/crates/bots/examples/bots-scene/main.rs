//! The bots page over a made-up server that runs inside this program:
//! `cargo run -p t3-bots --example bots-scene -- --realtime --at 1.5 --snap out.png`.
//! `SCENE` picks what is open, see [`act`]; `NO_BOTS=1` starts without any.
//! Under `scripts/test-server.sh` it shows that empty server instead.

mod chat;
mod lists;
mod server;

use rune::{Cx, El, Tx, col, el};
use serde_json::{Value, json};
use t3_core::{App, Environment, EnvironmentId, Slot, ThreadRef, intent};
use t3_store::Timestamp;

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const HOME: &str = t3_store::fixtures::ENVIRONMENT;

fn main() {
    t3_core::demo::run("Bots", (1280.0, 860.0), setup, view);
}

fn scene() -> String {
    std::env::var("SCENE").unwrap_or_default()
}

fn setup(app: &mut App) {
    t3_ui::register(app);
    t3_sidebar_chrome::register(app);
    let folder = format!("bots-scene-{}", std::process::id());
    t3_prefs::register_in(app, &std::env::temp_dir().join(folder));
    // The scene has no sidebar, so its bars make room for the button that brings one back.
    if t3_sidebar_chrome::is_open(app) {
        t3_sidebar_chrome::toggle(app, &mut Tx::default());
    }
    t3_store::register(app);
    t3_markdown::register(app);
    t3_attachments::register(app);
    t3_timeline_user::register(app);
    t3_machines::register(app);
    t3_branch::register(app);
    t3_composer_menus::register(app);
    t3_model_picker::register(app);
    t3_queue::register(app);
    t3_requests::register(app);
    t3_composer::register(app);
    t3_settings_system::register(app);
    t3_workflows::register(app);
    t3_bots::register(app);
    if std::env::var("THEME").is_ok_and(|theme| theme == "light") {
        t3_settings_appearance::register(app);
        let light = t3_settings_appearance::library::Mode::Light;
        t3_settings_appearance::library::set_mode(app, &mut Tx::default(), light);
    }
    if let (Ok(url), Ok(token)) = (std::env::var("T3_URL"), std::env::var("T3_TOKEN")) {
        let session = t3_core::session::Session::sign_in(&url, &token).expect("signs in");
        let client = session.connect(|_| {}).expect("connects");
        let access_token = session.access_token.clone();
        let live = Environment { label: "Test".into(), http_base: url, access_token, client };
        app.environments.insert(HOME.into(), live);
        return;
    }
    t3_store::fixtures::fill(app);
    let environment = Environment {
        label: "studio".into(),
        http_base: "http://127.0.0.1:4100".into(),
        access_token: String::new(),
        client: server::start(HOME),
    };
    app.environments.insert(HOME.into(), environment);
}

fn thread(id: &str) -> ThreadRef {
    ThreadRef { environment: HOME.into(), thread: id.into() }
}

fn view(app: &App, cx: &mut Cx<App>) -> El {
    let page = if scene().starts_with("list") {
        let list = t3_bots::sidebar_section(app);
        let list =
            col().w(255.0).h_full().px(8.0).pt(t3_sidebar_chrome::TOP_BAR_HEIGHT).children(list);
        rune::row().h_full().child(list)
    } else if scene() == "tags" {
        let threads = ["long", "asking"].map(thread);
        let tags = threads.iter().filter_map(|it| t3_bots::started_by_tag(app, it));
        let marks = threads.iter().filter_map(|it| t3_bots::started_by_mark(app, it));
        col().px(40.0).pt(40.0).gap(16.0).children(tags).children(marks)
    } else {
        app.slot(&Slot::Page("bots"), cx).unwrap_or_else(el)
    };
    el().w_full().h_full().on_mount(connect).child(page)
}

fn connect(app: &mut App, tx: &mut Tx) {
    let home = EnvironmentId::from(HOME);
    t3_prefs::server::set_primary_environment(app, tx, home.clone());
    app.emit(tx, intent::Connected(home));
    t3_ui::after(app, std::time::Duration::from_millis(500), act);
}

/// Opens what the scene shows, once the lists are in.
fn act(app: &mut App, tx: &mut Tx) {
    let home = EnvironmentId::from(HOME);
    match &*scene() {
        "create" => t3_bots::open_create(app, tx),
        "settings" => t3_bots::open_settings(app, tx, &home, "bolt"),
        "watch" => t3_bots::open_watch(app, tx, &thread("asking")),
        "tags" | "list" => {}
        "list-open" => t3_bots::open(app, tx, &home, "scout"),
        scene => t3_bots::open(app, tx, &home, scene.strip_prefix("bot:").unwrap_or("bolt")),
    }
}

/// What the server answers, or None for a method it does not have.
fn answer(_: &str, method: &str, payload: &Value) -> Option<Value> {
    match method {
        "subscribeServerConfig" => Some(config()),
        "orchestration.subscribeShell" => Some(chat::shell()),
        "orchestration.subscribeThread" => chat::thread(payload["threadId"].as_str()?),
        "orchestration.dispatchCommand" => Some(json!({ "sequence": 1 })),
        _ => lists::answer(method, payload),
    }
}

fn from_now(ms: i64) -> String {
    Timestamp(Timestamp::now().0 + ms).to_iso()
}

fn config() -> Value {
    let model = |slug: &str, name: &str, default: bool| {
        json!({ "slug": slug, "name": name, "isDefault": default, "isCustom": false,
            "capabilities": { "optionDescriptors": [] } })
    };
    let provider = |id: &str, name: &str, models: Value| {
        json!({ "instanceId": id, "driver": id, "displayName": name, "enabled": true,
            "installed": true, "status": "ready", "auth": { "status": "authenticated" },
            "checkedAt": from_now(0), "models": models })
    };
    json!({ "type": "snapshot", "config": {
        "environment": { "environmentId": HOME, "platform": { "machine": "laptop" },
            "capabilities": { "botCare": true, "scheduledTaskThreadModes": true } },
        "keybindings": [],
        "settings": { "botsEnabled": true },
        "providers": [
            provider("claudeAgent", "Claude", json!([
                model("claude-sonnet-4-5", "Sonnet 4.5", true),
                model("claude-haiku-4-5", "Haiku 4.5", false) ])),
            provider("codex", "Codex", json!([model("gpt-5-codex", "GPT-5 Codex", true)])),
        ],
    } })
}

#[test]
fn a_draft_stays_with_its_bot_and_a_reply_names_its_message() {
    use rune::{AppSpec, Env, Ime, Key, KeyEvent};
    use std::time::{Duration, Instant};
    use t3_store::Store;

    let size = (1280.0, 860.0);
    let app = rune::App::new(AppSpec::new("Bots", size, App::default, |app: &App, cx| {
        let page = view(app, cx);
        app.compose(page, cx)
    }));
    let handle = app.handle();
    let mut rt = app.headless_runtime(size, Env::default());
    rt.state.handle = Some(handle.clone());
    setup(&mut rt.state);
    // The page is a route of its own in the app.
    rt.state.route = t3_core::Route::Page("bots");
    let frames = |rt: &mut rune::Runtime<App>, count: usize| {
        for _ in 0..count {
            rt.frame(0.016);
        }
    };
    let until = |rt: &mut rune::Runtime<App>, ready: &dyn Fn(&App) -> bool| {
        let started = Instant::now();
        while !ready(&rt.state) {
            assert!(started.elapsed() < Duration::from_secs(20), "still waiting");
            std::thread::sleep(Duration::from_millis(4));
            rt.frame(0.016);
        }
        frames(rt, 30);
    };
    let (bolt, piper) = (thread("bolt-chat"), thread("piper-chat"));
    let shows = |of: &ThreadRef| {
        let of = of.clone();
        move |app: &App| {
            let loaded = app.get::<Store>().detail(&of).is_some_and(|it| it.is_loaded());
            loaded && t3_composer::current(app).as_ref() == Some(&of)
        }
    };
    let go = |bot: &'static str| {
        handle.update(move |app, tx| t3_bots::open(app, tx, &EnvironmentId::from(HOME), bot));
    };

    until(&mut rt, &shows(&bolt));
    rt.ime(Ime::Commit("Look at it".into()));
    frames(&mut rt, 3);
    go("piper");
    until(&mut rt, &shows(&piper));
    assert!(t3_composer::is_empty(&rt.state, &piper));
    go("bolt");
    until(&mut rt, &shows(&bolt));
    assert_eq!(t3_composer::text(&rt.state, &bolt), "Look at it");

    let press = |rt: &mut rune::Runtime<App>, key| {
        rt.key(KeyEvent { key, mods: Default::default() });
        frames(rt, 10);
    };
    let reply = |rt: &mut rune::Runtime<App>| {
        let button = rt.find_all_by_role("button", "Reply").pop().expect("a message to answer");
        rt.click(&button.path);
        frames(rt, 30);
        assert!(rt.a11y_json().contains("Replying to"));
    };
    reply(&mut rt);
    press(&mut rt, Key::Enter);
    let sent = rt.state.get::<Store>().sending(&bolt).next().expect("a message on its way");
    assert!(sent.text.starts_with('[') && sent.text.ends_with(") Look at it"), "{}", sent.text);
    let record = &sent.context.as_ref().expect("what it answers")["records"][0];
    assert_eq!(record["kind"], "response");
    assert!(sent.text.contains(record["contextId"].as_str().expect("an id")));
    assert!(t3_composer::is_empty(&rt.state, &bolt));
    assert!(!rt.a11y_json().contains("Replying to"));
    // Escape in an empty box calls a reply off.
    reply(&mut rt);
    press(&mut rt, Key::Escape);
    frames(&mut rt, 30);
    assert!(!rt.a11y_json().contains("Replying to"));
}
