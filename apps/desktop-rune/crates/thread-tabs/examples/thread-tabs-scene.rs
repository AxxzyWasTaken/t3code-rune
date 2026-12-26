//! The tabs in a whole window, over the store's fixtures and a stand-in server:
//! `SCENE=many cargo run -p t3-thread-tabs --example thread-tabs-scene -- --settle --snap out.png`.
//! `SCENE` takes any of `many`, `light`, `closed` (the sidebar) and `off`.

use rune::{Cx, El, Tx, col, el, row};
use t3_core::{App, Environment, Route, Slot, ThreadRef, intent};
use t3_settings_appearance::library;
use t3_store::{Store, fixtures};

#[path = "../../model-picker/examples/standin/mod.rs"]
mod standin;

fn main() {
    t3_core::demo::run("Thread tabs", (1280.0, 780.0), setup, view);
}

fn scene(word: &str) -> bool {
    std::env::var("SCENE").is_ok_and(|scene| scene.split(',').any(|it| it == word))
}

fn setup(app: &mut App) {
    let folder = std::env::temp_dir().join(format!("thread-tabs-scene-{}", t3_store::new_id()));
    t3_store::register(app);
    t3_prefs::register_in(app, &folder);
    t3_ui::register(app);
    t3_markdown::register(app);
    t3_sidebar_row::register(app);
    t3_sidebar_chrome::register(app);
    t3_thread_tabs::register(app);
    t3_sidebar::register(app);
    t3_bots::register(app);
    t3_machines::register(app);
    t3_git_actions::register(app);
    t3_branch::register(app);
    t3_header::register(app);
    t3_timeline_work::register(app);
    t3_timeline_user::register(app);
    t3_chat_pages::register(app);
    t3_timeline_cards::register(app);
    t3_timeline::register(app);
    t3_thread_find::register(app);
    t3_composer_menus::register(app);
    t3_model_picker::register(app);
    t3_attachments::register(app);
    t3_queue::register(app);
    t3_requests::register(app);
    t3_composer::register(app);
    t3_thread_details::register(app);
    t3_diff::register(app);
    t3_files::register(app);
    t3_documents::register(app);
    t3_file_preview::register(app);
    t3_preview::register(app);
    t3_device::register(app);
    t3_terminal::register(app);
    t3_right_panel::register(app);
    t3_palette::register(app);
    t3_pr_code::register(app);
    t3_pr_detail::register(app);
    t3_issues::register(app);
    t3_settings_appearance::register(app);
    if scene("light") {
        library::set_mode(app, &mut Tx::default(), library::Mode::Light);
    }
    let fixtures = fixtures::fill(app);
    let environment = fixtures.long.environment.clone();
    let client = t3_rpc::Client::connect(&standin::serve(), |_| {}).expect("the server is up");
    let connected = Environment {
        label: "This computer".into(),
        http_base: String::new(),
        access_token: String::new(),
        client,
    };
    app.environments.insert(environment.clone(), connected);
    let handle = app.handle.clone().expect("the demo gives the app a handle");
    handle.update(move |app: &mut App, tx: &mut Tx| {
        t3_prefs::client::update(app, tx, |it| it.thread_tabs_enabled = !scene("off"));
        app.emit(tx, intent::Connected(environment));
        app.emit(tx, intent::Navigate(Route::Thread(fixtures.long)));
        if scene("closed") {
            t3_sidebar_chrome::toggle(app, tx);
        }
        if scene("many") {
            let threads = app.get::<Store>().threads();
            let threads: Vec<_> = threads
                .map(|(environment, it)| ThreadRef {
                    environment: environment.clone(),
                    thread: it.id.clone(),
                })
                .collect();
            for thread in threads {
                app.emit(tx, t3_sidebar_row::OpenBehind(thread));
            }
        }
    });
}

fn view(app: &App, cx: &mut Cx<App>) -> El {
    library::themed(app, cx, |cx| {
        let slot = |slot: Slot, cx: &mut Cx<App>| app.slot(&slot, cx).unwrap_or_else(el);
        let sidebar = slot(Slot::Sidebar, cx);
        let thread = col()
            .key("thread")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .children(t3_thread_tabs::header(app, cx))
            .child(col().w_full().grow(1.0).min_h(0.0).child(slot(Slot::Timeline, cx)))
            .child(slot(Slot::Composer, cx));
        let thread = row().w_full().h_full().child(thread).child(slot(Slot::RightPanel, cx));
        let page = t3_thread_tabs::page(app, cx, thread);
        let main = col().key("main").grow(1.0).min_w(0.0).h_full();
        let main = main.children(t3_thread_tabs::strip(app, cx)).child(page);
        row().w_full().h_full().fill(app.colors.canvas).child(sidebar).child(main)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{AppSpec, Env, Key, KeyEvent, Mods, Runtime};
    use t3_core::{ChatPane, Split};

    /// The scene once the stand-in, which answers on a socket of its own, has listed providers.
    fn start() -> Runtime<App> {
        let size = (1440.0, 860.0);
        let window = |app: &App, cx: &mut Cx<App>| {
            let page = view(app, cx);
            app.compose(page, cx)
        };
        let scene = rune::App::new(AppSpec::new("Tabs", size, App::default, window));
        let handle = scene.handle();
        let mut rt = scene.headless_runtime(size, Env::default());
        rt.state.handle = Some(handle);
        setup(&mut rt.state);
        let started = std::time::Instant::now();
        while rt.state.route == Route::Home
            || t3_model_picker::choice(&rt.state, &open(&rt)).blocked.is_some()
        {
            assert!(started.elapsed().as_secs() < 20, "the stand-in lists its providers");
            std::thread::sleep(std::time::Duration::from_millis(5));
            rt.frame(0.016);
        }
        rt
    }

    fn open(rt: &Runtime<App>) -> ThreadRef {
        t3_composer::current(&rt.state).expect("a thread is on screen")
    }

    fn command(rt: &mut Runtime<App>, id: &'static str) {
        rt.update(|app, tx| assert!(app.run_command(id, tx)));
        // The other half takes its place once it is on screen.
        (0..10).for_each(|_| _ = rt.frame(0.016));
        rt.settle_all();
    }

    #[test]
    fn the_active_tab_owns_rename_until_tabs_are_turned_off() {
        let mut rt = start();
        rt.settle_all();
        let thread = open(&rt);
        assert!(rt.find("thread-header").is_none());
        rt.click("thread-tab-actions-trigger");
        rt.settle_all();
        rt.click_by_role("menuitem", "Rename thread");
        rt.settle_all();
        assert!(rt.find("thread-title-field").is_some());
        rt.update(|_, tx| assert!(tx.text_focused()));
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
        rt.frame(0.016);
        rt.settle_all();
        assert!(rt.find("thread-title-field").is_none());
        assert_eq!(open(&rt), thread);
        rt.click("thread-tab-actions-trigger");
        rt.settle_all();
        rt.update(|app, tx| t3_prefs::client::update(app, tx, |it| it.thread_tabs_enabled = false));
        rt.frame(0.016);
        rt.settle_all();
        assert!(rt.find("thread-tab-actions-trigger").is_none());
        assert!(rt.find("thread-title").is_some());
        assert!(!t3_ui::is_open(&rt.state, "thread-tab-actions"));
    }

    #[test]
    fn a_new_tab_takes_the_model_effort_and_permissions_of_the_open_thread() {
        let mut rt = start();
        let runs_on = |rt: &Runtime<App>, thread: &ThreadRef| {
            let choice = t3_model_picker::choice(&rt.state, thread);
            (choice.model, choice.runtime_mode)
        };
        let thread = open(&rt);
        rt.click("thread-tab-new");
        rt.settle_all();
        let first = open(&rt);
        assert!(first != thread && t3_composer::is_unsent(&rt.state, &first));
        assert_eq!(runs_on(&rt, &first), runs_on(&rt, &thread));

        // Neither what the thread had nor a default.
        rt.update(|app, tx| {
            t3_model_picker::pick_model(app, tx, &first, "claudeAgent", "claude-opus-4-8", false);
        });
        rt.settle_all();
        rt.click(&format!("model-picker:{}:{}-trigger", first.environment, first.thread));
        rt.settle_all();
        rt.click("model-level:effort:low");
        rt.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
        rt.settle_all();
        let wanted = runs_on(&rt, &first);
        assert_eq!(&*wanted.0.model, "claude-opus-4-8");
        assert!(wanted.0.options.to_string().contains(r#""low""#));
        rt.click("thread-tab-new");
        rt.settle_all();
        let second = open(&rt);
        assert!(second != first && t3_composer::is_unsent(&rt.state, &second));
        assert_eq!(runs_on(&rt, &second), wanted);

        // Going round by the thread, which runs on something else, changes nothing about it.
        for _ in 0..3 {
            command(&mut rt, "tabs.next");
        }
        assert_eq!(open(&rt), second);
        assert_eq!(runs_on(&rt, &second), wanted);
    }

    #[test]
    fn a_first_message_in_one_half_leaves_the_other_as_it_was() {
        let mut rt = start();
        let thread = open(&rt);
        rt.click("thread-tab-actions-trigger");
        rt.settle_all();
        rt.click_by_role("menuitem", "Split with a new tab");
        (0..10).for_each(|_| _ = rt.frame(0.016));
        rt.settle_all();
        assert!(rt.find("split-title").is_none());
        let new = open(&rt);
        assert_eq!(Split::thread(&rt.state), Some(&thread));
        assert_eq!(ChatPane::Side.thread(&rt.state), Some(&thread));

        rt.update(|app, tx| t3_composer::set_text(app, tx, &new, "Go"));
        rt.settle_all();
        command(&mut rt, "composer.sendAlternate");
        assert_eq!(rt.state.route, Route::Thread(new.clone()));
        assert_eq!(ChatPane::Side.thread(&rt.state), Some(&thread));
        assert!(rt.find(&t3_timeline::viewport_key(&thread)).is_some());

        // They trade the page, and both stay on screen.
        rt.click("thread-tab-actions-trigger");
        rt.settle_all();
        assert!(t3_ui::is_open(&rt.state, "thread-tab-actions"));
        command(&mut rt, "tabs.previous");
        assert!(!t3_ui::is_open(&rt.state, "thread-tab-actions"));
        assert_eq!(open(&rt), thread);
        assert_eq!(ChatPane::Side.thread(&rt.state), Some(&new));
        command(&mut rt, "tabs.split");
        assert_eq!(open(&rt), thread);
        assert_eq!(ChatPane::Side.thread(&rt.state), None);
    }
    #[test]
    fn the_jump_goes_round_the_agents_that_wait_and_leaves_the_message_box() {
        let mut rt = start();
        let busy = open(&rt);
        rt.update(|app, tx| t3_composer::focus(app, tx, &busy));
        rt.settle_all();
        rt.update(|_, tx| assert!(tx.text_focused()));
        // The longest wait first. Failed, finished and working ones need no answer.
        for id in ["asking", "question", "asking"] {
            command(&mut rt, "thread.nextWaiting");
            assert_eq!(&*open(&rt).thread, id);
            // A digit has to pick an answer, even while the conversation still loads.
            rt.update(|_, tx| assert!(!tx.text_focused(), "{id}"));
        }
        // From the half the keyboard is in, not the page's own.
        let asking = open(&rt);
        command(&mut rt, "tabs.split");
        assert_eq!(Split::thread(&rt.state), Some(&asking));
        rt.update(|_, tx| tx.focus_when_shown(ChatPane::SIDE_KEY, false));
        (0..10).for_each(|_| _ = rt.frame(0.016));
        rt.update(|_, tx| assert!(ChatPane::focused(tx) == ChatPane::Side));
        command(&mut rt, "thread.nextWaiting");
        assert_eq!(&*open(&rt).thread, "question");
    }
}
