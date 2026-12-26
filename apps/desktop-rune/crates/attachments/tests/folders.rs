//! What becomes of a dropped folder. A test of its own, as it sets the server for the process.

use std::path::Path;
use std::time::{Duration, Instant};

use rune::{AppSpec, El, Env, Tx, el};
use t3_attachments::FolderAdded;
use t3_core::{App, ThreadRef};

#[derive(Default)]
struct Named(Vec<String>);

#[test]
fn folders_are_named_and_files_attached_beside_them() {
    // Any address will do: nothing is sent.
    unsafe {
        std::env::set_var("T3_URL", "http://127.0.0.1:9");
        std::env::set_var("T3_TOKEN", "none");
        std::env::set_var("T3CODE_RUNE_HOME", temp("home"));
    }
    let view = |app: &App, cx: &mut rune::Cx<App>| -> El { app.compose(el(), cx) };
    let app = rune::App::new(AppSpec::new("Folders", (200.0, 200.0), App::default, view));
    let handle = app.handle();
    let mut rt = app.headless_runtime((200.0, 200.0), Env::default());
    rt.state.handle = Some(handle);
    t3_store::register(&mut rt.state);
    t3_prefs::register_in(&mut rt.state, &temp("prefs"));
    t3_ui::register(&mut rt.state);
    t3_backend::register(&mut rt.state);
    t3_attachments::register(&mut rt.state);
    rt.state.insert(Named::default());
    rt.state.on::<FolderAdded>(|app, _, it| app.get_mut::<Named>().0.push(it.link.clone()));

    let folder = temp("my notes");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.txt"), "words").unwrap();
    let here = ThreadRef { environment: t3_backend::LOCAL.into(), thread: "t".into() };
    let elsewhere = ThreadRef { environment: "box".into(), ..here.clone() };
    for thread in [&here, &elsewhere] {
        let (thread, paths) = (thread.clone(), vec![folder.clone(), folder.join("a.txt")]);
        rt.update(move |app: &mut App, tx: &mut Tx| {
            t3_attachments::attach_files(app, tx, &thread, paths);
        });
    }
    let started = Instant::now();
    let refused = "Folders can only be referenced on a server running on this computer";
    while started.elapsed() < Duration::from_secs(10)
        && (rt.state.get::<Named>().0.is_empty() || !rt.a11y_json().contains(refused))
    {
        std::thread::sleep(Duration::from_millis(5));
        rt.frame(1.0 / 60.0);
    }
    let link = t3_composer_menus::file_link(&folder.to_string_lossy());
    assert_eq!(rt.state.get::<Named>().0, [link]);
    assert!(rt.a11y_json().contains(refused));
    let _ = std::fs::remove_dir_all(temp(""));
}

fn temp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("attachments-folders-{}", std::process::id()))
        .join(Path::new(name))
}
