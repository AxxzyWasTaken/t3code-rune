//! Pictures and site icons, fetched and decoded away from the window.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use rune::image::Image;
use rune::{AppHandle, ImageCache, Tx};
use serde_json::{Value, json};
use t3_core::intent::PictureSource;
use t3_core::{App, EnvironmentId, ThreadRef};

use crate::attached;
use crate::links;
use crate::page::Page;
use crate::paths;
use crate::state::State;

const PICTURE_LIMIT: u64 = 32 * 1024 * 1024;
const ICON_LIMIT: u64 = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Entries kept before the finished ones are forgotten and asked for again.
const KEPT: usize = 200;

enum File {
    Picture(Vec<u8>),
    Video,
}

/// A signed upload keeps its resource when enlarged so the viewer can save it and never
/// caches its pixels under a public URL.
pub struct OpenUpload {
    pub picture: t3_core::intent::OpenPicture,
    pub environment: EnvironmentId,
    pub resource: Value,
}

type Upload = (EnvironmentId, Value);

enum Picture {
    Loading,
    Ready(Image, Option<Upload>),
    /// It turned out to be a video, which is played rather than decoded here.
    Video,
    Failed,
}

pub struct Media {
    handle: Option<AppHandle<App>>,
    cache: ImageCache,
    pictures: RefCell<HashMap<String, Picture>>,
    /// Counts what arrived, for the caches of rows that show it.
    pub arrived: Cell<u64>,
}

impl Media {
    pub fn new(app: &App) -> Self {
        let handle = app.handle.clone();
        let waker = handle.clone();
        let cache = ImageCache::new(Arc::new(move || {
            if let Some(handle) = &waker {
                handle.update(|app: &mut App, _: &mut Tx| arrived(app));
            }
        }));
        Self { handle, cache, pictures: RefCell::default(), arrived: Cell::new(0) }
    }

    pub fn get(&self, key: &str) -> Option<Image> {
        match self.pictures.borrow().get(key) {
            Some(Picture::Ready(image, _)) => {
                (image.is_ready() && image.error().is_none()).then(|| image.clone())
            }
            _ => None,
        }
    }

    pub fn upload(&self, key: &str) -> Option<Upload> {
        match self.pictures.borrow().get(key) {
            Some(Picture::Ready(_, upload)) => upload.clone(),
            _ => None,
        }
    }

    pub fn is_video(&self, key: &str) -> bool {
        matches!(self.pictures.borrow().get(key), Some(Picture::Video))
    }

    /// False when it is already here, on its way or known to be missing.
    fn begin(&self, key: &str) -> bool {
        let mut pictures = self.pictures.borrow_mut();
        if pictures.contains_key(key) {
            return false;
        }
        if pictures.len() >= KEPT {
            pictures.retain(|_, picture| matches!(picture, Picture::Loading));
        }
        pictures.insert(key.to_owned(), Picture::Loading);
        true
    }

    fn finish(&self, key: String, file: Option<File>, upload: Option<Upload>) {
        let picture = match file {
            Some(File::Picture(bytes)) => Picture::Ready(self.cache.load(bytes), upload),
            Some(File::Video) => Picture::Video,
            None => Picture::Failed,
        };
        self.pictures.borrow_mut().insert(key, picture);
        self.arrived.set(self.arrived.get() + 1);
    }

    fn fetch(&self, key: String, url: String, limit: u64, upload: Option<Upload>) {
        let Some(handle) = self.handle.clone() else { return };
        std::thread::spawn(move || {
            let file = download(&url, limit);
            handle.update(move |app: &mut App, _: &mut Tx| {
                app.get::<State>().media.finish(key, file, upload);
            });
        });
    }

    pub fn want_icon(&self, host: &str) {
        let key = icon_key(host);
        if self.begin(&key) {
            self.fetch(key, format!("https://{host}/favicon.ico"), ICON_LIMIT, None);
        }
    }
}

/// Forgets what did not load, so it is asked for again.
pub fn reconnected(app: &mut App) {
    let media = &app.get::<State>().media;
    media.pictures.borrow_mut().retain(|_, picture| !matches!(picture, Picture::Failed));
    arrived(app);
}

fn arrived(app: &mut App) {
    let media = &app.get::<State>().media;
    media.arrived.set(media.arrived.get() + 1);
}

pub fn icon_key(host: &str) -> String {
    format!("icon {host}")
}

pub fn want(
    app: &App,
    key: String,
    source: &str,
    root: Option<&str>,
    thread: Option<&ThreadRef>,
    page: Option<&Page<'_>>,
) {
    let media = &app.get::<State>().media;
    if !media.begin(&key) {
        return;
    }
    match links::image_source(source, root) {
        Some(PictureSource::Direct(url))
            if url.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:")) =>
        {
            media.finish(key, written_out(&url).map(File::Picture), None);
        }
        Some(PictureSource::Direct(url)) => {
            match page.and_then(|page| Some((page, attached::asked(page, &url)?))) {
                Some((page, (resource, address))) => {
                    sign(app, &page.environment.into(), key, resource, Some(address));
                }
                None => media.fetch(key, url, PICTURE_LIMIT, None),
            }
        }
        Some(PictureSource::Host { path, relative }) => match thread {
            Some(thread) => {
                let mut resource =
                    json!({ "_tag": "media-file", "threadId": &*thread.thread, "path": path });
                if relative {
                    resource["hostOnly"] = true.into();
                }
                sign(app, &thread.environment, key, resource, None);
            }
            None => media.finish(key, None, None),
        },
        None => media.finish(key, None, None),
    }
}

/// Asks a server for an address a file can be read from. `otherwise` is where to look without one.
fn sign(
    app: &App,
    environment: &EnvironmentId,
    key: String,
    resource: Value,
    otherwise: Option<String>,
) {
    let payload = json!({ "resource": resource });
    let server = environment.clone();
    app.call(environment, "assets.createUrl", payload, move |app, _, reply| {
        let base = app.environments.get(&server).map(|e| e.http_base.clone());
        let url = reply.ok().as_ref().and_then(|reply| {
            Some(format!("{}{}", base?.trim_end_matches('/'), reply.get("relativeUrl")?.as_str()?))
        });
        let media = &app.get::<State>().media;
        match (url, otherwise) {
            (Some(url), fallback) => {
                media.fetch(key, url, PICTURE_LIMIT, fallback.map(|_| (server, resource)))
            }
            (None, Some(url)) => media.fetch(key, url, PICTURE_LIMIT, None),
            (None, None) => media.finish(key, None, None),
        }
    });
}

fn download(url: &str, limit: u64) -> Option<File> {
    let request = ureq::get(url).config().timeout_global(Some(TIMEOUT)).build();
    let body = request.call().ok()?.into_body();
    if body.mime_type().is_some_and(|kind| kind.starts_with("video/")) {
        return Some(File::Video);
    }
    body.into_with_config().limit(limit).read_to_vec().ok().map(File::Picture)
}

/// The bytes a `data:` address spells out.
pub fn written_out(url: &str) -> Option<Vec<u8>> {
    let (kind, data) = url.get(5..)?.split_once(',')?;
    if kind.to_ascii_lowercase().ends_with(";base64") {
        let engine = base64::engine::general_purpose::STANDARD;
        let data: String = data.chars().filter(|c| !c.is_whitespace()).collect();
        return engine.decode(paths::percent_decode(&data)).ok();
    }
    Some(paths::percent_decode(data).into_bytes())
}
