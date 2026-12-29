//! Only a local menu action starts capture. A watch saved by a different desktop never does.
//! All async work carries the original pet and session through capture, upload and delivery.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use rune::{
    Tx,
    privacy::{self, Permission},
};
use serde_json::{Value, json};
use t3_core::{App, ThreadRef};
use t3_prefs::{server, t, ui_state};
use t3_store::{Attachment, Id, NewMessage, send_message};

use crate::{
    bots::{self, Entry},
    publisher,
    snapshot::Place,
    talk,
};

pub const SUPPORTED: bool = cfg!(any(target_os = "macos", windows));

pub fn allowed() -> bool {
    cfg!(windows)
        || (cfg!(target_os = "macos") && privacy::status(Permission::ScreenRecording).is_granted())
}

#[derive(Default)]
pub struct Screen {
    target: Option<Target>,
    recording: u64,
    voice: Option<Value>,
    watch: Option<Watch>,
    last_look: Option<Instant>,
}

#[derive(Clone)]
struct Target {
    key: String,
    bot: Id,
    thread: ThreadRef,
    connection: u64,
    cancelled: Arc<AtomicBool>,
}

impl Target {
    fn matches(&self, app: &App, entry: &Entry) -> bool {
        self.key == entry.key()
            && self.thread == entry.thread()
            && server::connection(app, &entry.environment) == Some(self.connection)
    }

    fn active(&self, app: &mut App, tx: &mut Tx) -> bool {
        if self.cancelled.load(Ordering::Acquire) {
            return false;
        }
        if !self.current(app) {
            stop(app);
            publisher::refresh(app, tx);
            return false;
        }
        true
    }

    fn current(&self, app: &App) -> bool {
        !self.cancelled.load(Ordering::Acquire)
            && allowed()
            && publisher::can_watch(app)
            && (!watching(app) || publisher::shows_watch(app, &self.key))
            && bots::entries(app).iter().any(|entry| self.matches(app, entry))
    }
}

pub fn watching(app: &App) -> bool {
    app.try_get::<Screen>().is_some_and(|screen| screen.watch.is_some())
}

pub fn sync(app: &mut App, master: Option<&Entry>) {
    let Some(target) = app.try_get::<Screen>().and_then(|screen| screen.target.as_ref()) else {
        return;
    };
    if let Some(entry) = master.filter(|entry| target.matches(app, entry))
        && allowed()
        && publisher::can_watch(app)
    {
        if let Some(watch) = &mut app.get_mut::<Screen>().watch {
            if entry.bot.screen_watch.is_some() {
                watch.confirmed = true;
            } else if watch.confirmed {
                clear(app);
            }
        }
        return;
    }
    stop(app);
}

fn clear(app: &mut App) {
    let screen = app.get_mut::<Screen>();
    if let Some(target) = screen.target.take() {
        target.cancelled.store(true, Ordering::Release);
    }
    screen.voice = None;
    screen.watch = None;
    screen.last_look = None;
}

pub fn stop(app: &mut App) {
    let screen = app.get::<Screen>();
    if let Some(target) = &screen.target
        && screen.watch.is_some()
        && t3_settings_connections::bots::enabled(app, &target.thread.environment)
        && server::connection(app, &target.thread.environment) == Some(target.connection)
    {
        let payload = json!({"botId": target.bot, "on": false});
        app.call(&target.thread.environment, "bots.setScreenWatch", payload, |_, _, _| {});
    }
    clear(app);
}

fn begin(app: &mut App, key: &str) -> Option<Target> {
    let entry = publisher::master(app, &bots::entries(app))?;
    if entry.key() != key || !allowed() || !publisher::can_watch(app) {
        return None;
    }
    let connection = server::connection(app, &entry.environment)?;
    if let Some(target) = &app.get::<Screen>().target {
        return target.matches(app, &entry).then(|| target.clone());
    }
    let screen = app.get_mut::<Screen>();
    let target = Target {
        key: entry.key(),
        thread: entry.thread(),
        bot: entry.bot.id,
        connection,
        cancelled: Arc::default(),
    };
    screen.target = Some(target.clone());
    Some(target)
}

pub fn start(app: &mut App, key: &str) {
    if watching(app) {
        return;
    }
    let Some(target) = begin(app, key) else { return };
    app.get_mut::<Screen>().watch = Some(Watch::default());
    let payload = json!({"botId": target.bot, "on": true});
    app.call(
        &target.thread.environment.clone(),
        "bots.setScreenWatch",
        payload,
        move |app, tx, result| {
            if !target.active(app, tx) || !watching(app) {
                return;
            }
            if !result.is_ok_and(|bot| bot.get("screenWatch").is_some_and(|watch| !watch.is_null()))
            {
                clear(app);
                failed(app, tx);
            } else {
                poll(app, target);
            }
        },
    );
}

fn poll(app: &App, target: Target) {
    t3_ui::after(app, Duration::from_secs(3), move |app, tx| {
        tx.live_only();
        if target.cancelled.load(Ordering::Acquire) || !watching(app) {
            return;
        }
        if !target.current(app)
            || !app.get::<Screen>().watch.as_ref().is_some_and(|watch| watch.confirmed)
        {
            stop(app);
            publisher::refresh(app, tx);
        } else if rune::system_idle_time().is_some_and(|idle| idle >= Duration::from_secs(120)) {
            poll(app, target);
        } else {
            capture(app, target, Trigger::Change);
        }
    });
}

pub fn look(app: &mut App, key: &str) {
    if let Some(target) = begin(app, key) {
        capture(app, target, Trigger::Click);
    }
}

/// Hold one picture in memory for this recording. An earlier recording must never supply it.
pub fn listen(app: &mut App, key: &str) {
    let screen = app.get::<Screen>();
    let Some(target) = screen.target.clone() else { return };
    if !screen.watch.as_ref().is_some_and(|watch| watch.confirmed)
        || target.key != key
        || !target.current(app)
        || screen.last_look.is_some_and(|when| when.elapsed() < Duration::from_secs(10))
    {
        return;
    }
    let Some(handle) = app.handle.clone() else { return };
    let Some(display) = display(app) else { return };
    let recording = screen.recording;
    std::thread::spawn(move || {
        let image = grab(Some(display), &target.cancelled).and_then(|frame| frame.image());
        handle.update(move |app: &mut App, _| {
            if target.current(app) && app.get::<Screen>().recording == recording {
                app.get_mut::<Screen>().voice = image;
            }
        });
    });
}

pub fn cancel_voice(app: &mut App) {
    let screen = app.get_mut::<Screen>();
    screen.recording += 1;
    screen.voice = None;
}

pub fn send(
    app: &mut App,
    tx: &mut Tx,
    entry: &Entry,
    mut message: NewMessage,
    done: impl t3_store::Done + Send,
) {
    let thread = entry.thread();
    let screen = app.get_mut::<Screen>();
    let voice = screen.voice.take().zip(screen.target.clone());
    cancel_voice(app);
    let Some((image, target)) =
        voice.filter(|(_, target)| target.matches(app, entry) && target.current(app))
    else {
        send_message(app, tx, &thread, message, done);
        return;
    };
    upload(app, target.clone(), image, move |app, tx, file| {
        if !bots::entries(app).iter().any(|it| target.matches(app, it)) {
            return done(app, tx, Err(t3_core::RpcError::Interrupted));
        }
        // A failed upload or a stopped watch must not lose the person's words.
        if let Some((id, file)) = file.filter(|_| target.current(app)) {
            message.id = Some(id);
            message.attachments.push(file);
        }
        send_message(app, tx, &thread, message, done);
    });
}

enum Trigger {
    Click,
    Change,
}

fn display(app: &App) -> Option<[i32; 4]> {
    let saved = ui_state::get::<Place>(app, talk::PLACE).and_then(|place| place.display);
    let displays = rune::displays();
    let display = displays
        .iter()
        .find(|it| it.name == saved && saved.is_some())
        .or_else(|| displays.iter().find(|it| it.primary))?;
    Some(display.native_bounds().map(|v| v.round() as i32))
}

fn capture(app: &App, target: Target, trigger: Trigger) {
    let Some(handle) = app.handle.clone() else { return };
    let change = matches!(trigger, Trigger::Change);
    let display = if change { None } else { display(app) };
    std::thread::spawn(move || {
        let frame = if change {
            grab(None, &target.cancelled)
        } else {
            display.and_then(|bounds| grab(Some(bounds), &target.cancelled))
        };
        handle.update(move |app: &mut App, tx| {
            if !target.active(app, tx) {
                return;
            }
            if change {
                if !watching(app) {
                    return;
                }
                poll(app, target.clone());
            }
            let Some(frame) = frame else {
                return fallback(app, tx, trigger);
            };
            if let Some(window) = &frame.window {
                let Some(watch) = &mut app.get_mut::<Screen>().watch else { return };
                let (moved, send) =
                    watch.observe(window.key.clone(), frame.signature(), Instant::now());
                if moved {
                    publisher::follow_window(app, window.center, window.right);
                }
                if !send {
                    return;
                }
            }
            persist(app, target, trigger, frame);
        });
    });
}

#[cfg(target_os = "macos")]
use macos::capture as grab;
#[cfg(windows)]
use windows::capture as grab;
#[cfg(not(any(target_os = "macos", windows)))]
fn grab(_: Option<[i32; 4]>, _: &AtomicBool) -> Option<Frame> {
    None
}

fn failed(app: &mut App, tx: &mut Tx) {
    talk::fail(app, t(app, "I couldn't take a picture of your screen.", &[]));
    publisher::refresh(app, tx);
}

fn fallback(app: &mut App, tx: &mut Tx, trigger: Trigger) {
    if matches!(trigger, Trigger::Click) {
        failed(app, tx);
    }
}

fn upload(
    app: &App,
    target: Target,
    image: Value,
    done: impl FnOnce(&mut App, &mut Tx, Option<(Id, Attachment)>) + Send + 'static,
) {
    let id = t3_store::new_id();
    let payload = json!({"threadId": target.thread.thread, "messageId": id, "attachments":[image]});
    app.call(
        &target.thread.environment,
        "assets.persistChatAttachments",
        payload,
        move |app, tx, reply| {
            let file = reply
                .ok()
                .and_then(|mut result| {
                    let first = result.get_mut("attachments")?.get_mut(0)?.take();
                    serde_json::from_value::<Attachment>(first).ok()
                })
                .filter(|file| file.kind.as_ref() == "image" && !file.id.is_empty());
            done(app, tx, file.map(|file| (id, file)));
        },
    );
}

fn persist(app: &App, target: Target, trigger: Trigger, frame: Frame) {
    let Some(handle) = app.handle.clone() else { return };
    std::thread::spawn(move || {
        let image = frame.image();
        let window = frame.window;
        #[cfg(target_os = "macos")]
        let window = window.map(|window| macos::with_labels(window, &target.cancelled));
        handle.update(move |app: &mut App, tx| {
            if !target.active(app, tx) {
                return;
            }
            let Some(image) = image else { return fallback(app, tx, trigger) };
            upload(app, target.clone(), image, move |app, tx, file| {
                if !target.active(app, tx) {
                    return;
                }
                let Some((id, file)) = file else { return fallback(app, tx, trigger) };
                match trigger {
                    Trigger::Change => {
                        let Some(window) = window.filter(|_| watching(app)) else { return };
                        let mut payload =
                            json!({"botId":target.bot,"trigger":"change","attachments":[file]});
                        if !window.title.trim().is_empty() {
                            payload["windowTitle"] = json!(window.title.trim());
                        }
                        if let Some(text) = window.text {
                            payload["windowText"] = json!(text);
                        }
                        app.call(
                            &target.thread.environment,
                            "bots.screenGlance",
                            payload,
                            |_, _, _| {},
                        );
                    }
                    Trigger::Click => {
                        app.get_mut::<Screen>().last_look = Some(Instant::now());
                        let text =
                            t(app, "Look at my screen. What do you see, and can you help?", &[]);
                        let message = NewMessage {
                            id: Some(id),
                            attachments: vec![file],
                            context: Some(json!({"version":1,"records":[],"source":"desktop-pet"})),
                            ..NewMessage::text(text)
                        };
                        send_message(
                            app,
                            tx,
                            &target.thread.clone(),
                            message,
                            move |app, tx, result| {
                                if result.is_err() && target.current(app) {
                                    failed(app, tx);
                                }
                            },
                        );
                    }
                }
            });
        });
    });
}

struct Window {
    key: String,
    title: String,
    text: Option<String>,
    right: i32,
    center: [i32; 2],
}

struct Frame {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    window: Option<Window>,
}

impl Frame {
    #[cfg(any(target_os = "macos", windows, test))]
    fn new(width: u32, height: u32, rgba: Vec<u8>, window: Option<Window>) -> Option<Self> {
        let (w, h) = if window.is_some() { (1440., 1000.) } else { (1920., 1200.) };
        let scale = (w / width as f32).min(h / height as f32).min(1.);
        if scale >= 1. {
            return Some(Self { width, height, rgba, window });
        }
        let (x, y) =
            ((width as f32 * scale).round() as u32, (height as f32 * scale).round() as u32);
        let rgba = rune::downsample_rgba(width, height, &rgba, x, y).ok()?;
        Some(Self { width: x, height: y, rgba, window })
    }

    fn signature(&self) -> Vec<u8> {
        let mut signature = Vec::with_capacity(640);
        for y in 0..20 {
            for x in 0..32 {
                let p = ((self.height * y / 20) * self.width + self.width * x / 32) as usize * 4;
                let [r, g, b, _] = self.rgba[p..p + 4] else { unreachable!() };
                signature.push(
                    ((u16::from(r) * 30 + u16::from(g) * 59 + u16::from(b) * 11) / 100) as u8,
                );
            }
        }
        signature
    }

    fn image(&self) -> Option<Value> {
        let (pixels, _) = self.rgba.as_chunks::<4>();
        let rgb: Vec<u8> = pixels.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
        let bytes = rune::encode_jpeg_rgb8(self.width, self.height, &rgb, 72).ok()?;
        let data = BASE64_STANDARD.encode(&bytes);
        Some(json!({
            "type": "image",
            "name": "screen.jpg",
            "mimeType": "image/jpeg",
            "sizeBytes": bytes.len(),
            "dataUrl": format!("data:image/jpeg;base64,{data}"),
        }))
    }
}

#[derive(Default)]
struct Watch {
    confirmed: bool,
    previous: Option<(String, Vec<u8>)>,
    dirty: bool,
    last: Option<Instant>,
}

impl Watch {
    /// The first frame is a baseline. Send a changed window after it holds still for one check.
    fn observe(&mut self, key: String, pixels: Vec<u8>, now: Instant) -> (bool, bool) {
        let Some((before, old)) = self.previous.as_ref() else {
            self.previous = Some((key, pixels));
            return (false, false);
        };
        let moved = *before != key;
        let difference: usize =
            pixels.iter().zip(old).map(|(a, b)| usize::from(a.abs_diff(*b))).sum();
        let changed = difference > pixels.len() * 9;
        self.previous = Some((key, pixels));
        if moved || changed {
            self.dirty = true;
            return (moved, false);
        }
        if !self.dirty
            || self.last.is_some_and(|at| now.duration_since(at) < Duration::from_secs(45))
        {
            return (false, false);
        }
        self.last = Some(now);
        self.dirty = false;
        (false, true)
    }
}

#[cfg(test)]
mod tests;
