//! Times streaming text updates or whole frames without a window.

use std::time::{Duration, Instant};

use rune::{AppSpec, Cx, El, Env, Runtime};
use t3_core::App;

const FRAMES: usize = 400;

pub fn run(size: (f32, f32), setup: fn(&mut App), view: fn(&App, &mut Cx<App>) -> El) {
    let app = rune::App::new(AppSpec::new("Timeline", size, App::default, view));
    let handle = app.handle();
    let app = app.init(move || {
        let mut app = App::default();
        app.handle = Some(handle);
        setup(&mut app);
        app
    });
    let mut runtime = app.headless_runtime(size, Env::new(true, 1.0));
    if std::env::var("MEASURE").as_deref() == Ok("append") {
        return measure_appends(&mut runtime);
    }
    // The thread arrives over a socket, then has to settle.
    for _ in 0..120 {
        runtime.frame(1.0 / 60.0);
        std::thread::sleep(Duration::from_millis(16));
    }
    println!("{} nodes on screen", runtime.stats.layout_nodes);
    measure("streaming", &mut runtime, |_, _| {});
    let middle = (size.0 / 2.0, size.1 / 2.0);
    measure("scrolling", &mut runtime, |runtime, at| {
        let up = at % 200 < 140;
        runtime.wheel(middle.0, middle.1, if up { 90.0 } else { -90.0 });
    });
}

fn measure(
    what: &str,
    runtime: &mut Runtime<App>,
    mut before: impl FnMut(&mut Runtime<App>, usize),
) {
    let mut times = Vec::with_capacity(FRAMES);
    for at in 0..FRAMES {
        let start = Instant::now();
        before(runtime, at);
        runtime.frame(1.0 / 60.0);
        let took = start.elapsed();
        times.push(took.as_secs_f64() * 1000.0);
        std::thread::sleep(Duration::from_millis(16).saturating_sub(took));
    }
    times.sort_unstable_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    println!("{what}: p50 {:.2} ms, p95 {:.2} ms, worst {:.2} ms", at(0.5), at(0.95), at(1.0));
}

fn measure_appends(runtime: &mut Runtime<App>) {
    use crate::server::ITEMS;
    use t3_core::Route;
    use t3_store::{Store, fixtures};

    const WARMUP: usize = 20;
    const SAMPLES: usize = 500;
    const CHUNK: &str = " x";

    assert!(std::env::var("SHOW").as_deref() == Ok("bulk"), "use SHOW=bulk with MEASURE=append");
    let start = Instant::now();
    let thread = loop {
        assert!(start.elapsed() < Duration::from_secs(30), "timed out loading the bulk thread");
        runtime.frame(1.0 / 60.0);
        if let Route::Thread(thread) = &runtime.state.route
            && let Some(detail) = runtime.state.get::<Store>().detail(thread)
            && detail.rows().len() == ITEMS
        {
            break thread.clone();
        }
        std::thread::sleep(Duration::from_millis(16));
    };
    let mut times = Vec::with_capacity(SAMPLES);
    for index in 0..WARMUP + SAMPLES {
        let mut tx = rune::Tx::default();
        let start = Instant::now();
        fixtures::stream_text(&mut runtime.state, &mut tx, &thread, CHUNK);
        if index >= WARMUP {
            times.push(start.elapsed());
        }
    }
    let detail = runtime.state.get::<Store>().detail(&thread).unwrap();
    let reply = detail.item("writing").unwrap().text().unwrap();
    assert_eq!(reply.len(), (WARMUP + SAMPLES) * CHUNK.len());
    times.sort_unstable();
    println!(
        "{ITEMS} items, {SAMPLES} appends ({WARMUP} warm-ups): median {:?}, p95 {:?}",
        times[SAMPLES / 2],
        times[SAMPLES * 95 / 100]
    );
}
