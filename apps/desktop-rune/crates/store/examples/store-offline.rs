//! Reads a thread after its server is gone, without a window. Fill a folder from a throwaway
//! server first, which stops at the end, then start again without one:
//!
//! ```sh
//! scripts/test-server.sh cargo run -p t3-store --example store-offline -- /tmp/kept
//! cargo run -p t3-store --example store-offline -- /tmp/kept
//! ```
//!
//! A number after the folder measures the start with that many threads in the list instead.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use rune::{AppSpec, Env, Runtime, el};
use serde_json::{Value, json};
use t3_core::{App, Environment, EnvironmentId, ThreadRef, intent, session::Session};
use t3_store::*;

type Error = Box<dyn std::error::Error + Send + Sync>;

const TITLE: &str = "Read me offline";
const MESSAGE: &str = "Is this still here without the server?";

/// Runs the app until `ready` says so. Tells the longest frame too.
fn wait(rt: &mut Runtime<App>, what: &str, ready: impl Fn(&Store) -> bool) -> Result<(), Error> {
    let started = Instant::now();
    let mut longest = Duration::ZERO;
    while !ready(rt.state.get::<Store>()) {
        if started.elapsed() > Duration::from_secs(30) {
            return Err(format!("still waiting: {what}").into());
        }
        std::thread::sleep(Duration::from_millis(1));
        let frame = Instant::now();
        rt.frame(0.004);
        longest = longest.max(frame.elapsed());
    }
    let (total, longest) = (started.elapsed().as_millis(), longest.as_secs_f32() * 1000.0);
    println!("{total:>5} ms  {what} (longest frame {longest:.1} ms)");
    Ok(())
}

fn start(folder: PathBuf) -> Runtime<App> {
    let app = rune::App::new(AppSpec::new("offline", (320.0, 240.0), App::default, |_, _| el()));
    let handle = app.handle();
    let mut rt = app.headless_runtime((320.0, 240.0), Env::default());
    rt.state.handle = Some(handle);
    register(&mut rt.state);
    let started = Instant::now();
    keep_on_disk(&mut rt.state, folder);
    println!("{:>5.2} ms  on the UI thread at start", started.elapsed().as_secs_f32() * 1000.0);
    rt
}

fn fill(folder: PathBuf) -> Result<(), Error> {
    let (url, token) = (std::env::var("T3_URL")?, std::env::var("T3_TOKEN")?);
    let work = std::env::temp_dir().join(format!("store-offline-{}", std::process::id()));
    let mut rt = start(folder);
    let handle = rt.state.handle.clone().ok_or("no handle")?;
    let session = Session::sign_in(&url, &token)?;
    let environment = Environment {
        label: "Laptop".into(),
        http_base: url,
        access_token: session.access_token.clone(),
        client: session.connect(|_| {})?,
    };
    let home = EnvironmentId::from("laptop");
    rt.state.environments.insert(home.clone(), environment);
    let id = home.clone();
    handle.update(move |app: &mut App, tx| app.emit(tx, intent::Connected(id)));
    wait(&mut rt, "the server answers", |store| {
        store.shell("laptop").is_some_and(|shell| shell.is_loaded() && !shell.is_stale())
    })?;

    let (id, root) = (home.clone(), work.display().to_string());
    handle.update(move |app: &mut App, tx| {
        let new = NewProject {
            title: "Demo".into(),
            workspace_root: root,
            create_folder: true,
            ..NewProject::default()
        };
        create_project(app, tx, &id, new, |_, _, result| assert!(result.is_ok()));
    });
    wait(&mut rt, "the project arrives", |store| store.projects().count() == 1)?;
    let project = rt.state.get::<Store>().projects().next().map(|(_, it)| it.id.clone());
    let project = project.ok_or("no project")?;
    let thread = ThreadRef { environment: home, thread: new_id() };
    let target = thread.clone();
    handle.update(move |app: &mut App, tx| {
        let new = NewThread {
            project,
            title: TITLE.into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5".into(),
                ..ModelSelection::default()
            },
            id: Some(target.thread.clone()),
            ..NewThread::default()
        };
        create_thread(app, tx, &target.environment, new, quiet);
        open_thread(app, &target);
        send_message(app, tx, &target, NewMessage::text(MESSAGE), |_, _, sent| {
            println!("          sent: {}", sent.is_ok());
        });
    });
    // No agent is signed in there, so the run fails, and its error is part of the thread.
    wait(&mut rt, "the message is in the thread and its run is over", |store| {
        let detail = store.detail(&thread).filter(|it| it.state == DetailState::Live);
        detail.is_some_and(|it| {
            it.items().any(|item| item.text() == Some(MESSAGE))
                && it.runs.first().is_some_and(|run| run.status.is_terminal())
        })
    })?;
    flush(&mut rt.state);
    std::fs::remove_dir_all(work)?;
    Ok(())
}

fn read(folder: PathBuf) -> Result<(), Error> {
    let mut rt = start(folder);
    wait(&mut rt, "the list is there", |store| store.shells().next().is_some())?;
    let store = rt.state.get::<Store>();
    let (environment, thread) =
        store.threads().find(|(_, thread)| thread.title == TITLE).ok_or("no thread")?;
    let thread = ThreadRef { environment: environment.clone(), thread: thread.id.clone() };
    let label = machine_label(&rt.state, &thread.environment);
    let stale = store.shell(&thread.environment).is_some_and(|shell| shell.is_stale());
    println!("          {label:?} is stale: {stale}");
    open_thread(&mut rt.state, &thread);
    wait(&mut rt, "the thread is there", |store| store.is_in_memory(&thread))?;
    let detail = rt.state.get::<Store>().detail(&thread).ok_or("no detail")?;
    println!("          {:?}, {} rows:", detail.state, detail.rows().len());
    for item in detail.items() {
        println!("          {:?}: {:?}", item.status, item.body);
    }
    let handle = rt.state.handle.clone().ok_or("no handle")?;
    handle.update(move |app: &mut App, tx| {
        send_message(app, tx, &thread, NewMessage::text("Hello"), |_, _, sent| {
            println!("          sending: {:?}", sent.map(drop));
        });
    });
    rt.frame(0.004);
    Ok(())
}

/// Made-up threads, with every field the store writes for a real one.
fn measure(folder: PathBuf, count: usize) -> Result<(), Error> {
    let _ = std::fs::remove_dir_all(&folder);
    let at = Timestamp::now();
    let thread = |index: usize| Thread {
        id: new_id(),
        project_id: format!("project-{}", index % 40).into(),
        title: format!("Thread {index} with a title about as long as they are"),
        provider_instance_id: "codex".into(),
        branch: Some(format!("t3code/branch-{index}")),
        worktree_path: Some(format!("/home/dev/.t3/worktrees/project/branch-{index}")),
        created_at: at,
        updated_at: at,
        status: Status::Completed,
        ..Thread::default()
    };
    let project = |index: usize| Project {
        id: format!("project-{index}").into(),
        title: "Project".into(),
        ..Project::default()
    };
    let mut threads = json!((0..count).map(thread).collect::<Vec<_>>());
    for row in threads.as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
        row.retain(|_, value| !value.is_null());
    }
    let projects: Vec<Project> = (0..40).map(project).collect();
    let machine = folder.join("laptop");
    std::fs::create_dir_all(&machine)?;
    let file = json!({ "version": 1, "environment": "laptop", "name": "Laptop", "event": {
        "kind": "snapshot",
        "snapshot": { "snapshotSequence": 1, "projects": projects, "threads": threads } } });
    let file = file.to_string();
    std::fs::write(machine.join("list.json"), &file)?;
    println!("{count} threads, {} KB", file.len() / 1024);
    let mut rt = start(folder);
    wait(&mut rt, "the list is there", |store| store.threads().count() == count)
}

fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().ok_or("name a folder")?);
    match args.next() {
        Some(count) => measure(folder, count.parse()?),
        None if std::env::var_os("T3_URL").is_some() => fill(folder),
        None => read(folder),
    }
}
