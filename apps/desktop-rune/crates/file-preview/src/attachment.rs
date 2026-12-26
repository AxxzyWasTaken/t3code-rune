//! Files attached to messages. They open in the viewers project files do, but only to read.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rune::{El, Tx, row, text};
use t3_core::intent::{AttachFiles, AttachedFile};
use t3_core::{App, RpcError, ThreadRef};
use t3_prefs::{t, tr};
use t3_ui::{Icon, Toast, font, icon, toast};

use crate::actions::reason;
use crate::asset::{self, Purpose};
use crate::header::tool;
use crate::kind;
use crate::state::{FileKey, Files, OpenFile};

/// How long a file added to another message stays here. Uploading reads it later.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

impl FileKey {
    pub fn attachment(thread: &ThreadRef, file: AttachedFile) -> Self {
        Self {
            environment: thread.environment.clone(),
            cwd: "".into(),
            path: typed_name(&file.name, &file.mime_type).into(),
            attachment: Some(Arc::new(file)),
        }
    }
}

/// The name with the ending its type has, for a file without one. Viewers go by the ending.
fn typed_name(name: &str, mime: &str) -> String {
    let name = kind::file_name(name);
    let ending = match mime.split(';').next().unwrap_or_default().trim() {
        _ if name.contains('.') => return name.to_owned(),
        "application/gzip" => "gz",
        "application/json" => "json",
        "application/pdf" => "pdf",
        "application/vnd.sqlite3" => "sqlite",
        "application/zip" => "zip",
        "image/gif" => "gif",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/svg+xml" => "svg",
        "image/webp" => "webp",
        "text/csv" => "csv",
        "text/html" => "html",
        "text/markdown" => "md",
        "text/tab-separated-values" => "tsv",
        _ => return name.to_owned(),
    };
    format!("{name}.{ending}")
}

/// What the header says instead of a path.
pub fn title(app: &App, file: &AttachedFile) -> El {
    let c = &app.colors;
    let quiet = |line: String| text(line).font(font::SMALL).color(c.text_muted);
    let size = (file.size > 0).then(|| quiet(tr(app).bytes(file.size)));
    let name = text(file.name.clone()).font(font::SMALL_MEDIUM).color(c.text).truncate().shrink();
    row()
        .grow(1.0)
        .min_w(0.0)
        .px(4.0)
        .gap(4.0)
        .items_center()
        .child(quiet(t(app, "Attachment", &[])))
        .child(icon(Icon::ChevronRight, 14.0).color(c.text_faint))
        .child(name.help_when_truncated(file.name.clone()))
        .children(size)
}

pub fn add_button(app: &App, thread: &ThreadRef, key: &FileKey, file: &OpenFile) -> El {
    // Several chats can show the same cached attachment. Use the chat showing this button.
    let (of, thread) = (key.clone(), thread.clone());
    let add = tool("add-to-chat", Icon::MessageSquarePlus, t(app, "Add to chat", &[]));
    add.busy(file.adding).on_press(move |app, _| add_to_chat(app, &of, thread.clone())).build(app)
}

/// Attaches the file to the next message as well.
fn add_to_chat(app: &mut App, key: &FileKey, thread: ThreadRef) {
    let Some(file) = app.get_mut::<Files>().file_mut(key) else { return };
    file.adding = true;
    let of = key.clone();
    asset::create(app, &thread.clone(), key, Purpose::Attachment, move |app, tx, asset| {
        let url = match asset {
            Ok(asset) => asset.url,
            Err(error) => return added(app, tx, &of, thread, Err(error)),
        };
        let folder = t3_prefs::state_dir().join("attached-files");
        let dir = folder.join(&*t3_store::new_id());
        let made = dir.join(of.name());
        let work = move || {
            remove_old(&folder);
            std::fs::create_dir_all(dir)
        };
        asset::run(app, work, move |app, tx, ready| {
            if let Err(error) = ready {
                let error = RpcError::Defect(error.to_string().into());
                return added(app, tx, &of, thread, Err(error));
            }
            asset::save(app, url, made.clone(), move |app, tx, saved| {
                let saved = saved.map(|()| made);
                let saved = saved.map_err(|error| RpcError::Defect(error.into()));
                added(app, tx, &of, thread, saved);
            });
        });
    });
}

fn added(
    app: &mut App,
    tx: &mut Tx,
    key: &FileKey,
    thread: ThreadRef,
    saved: Result<PathBuf, RpcError>,
) {
    if let Some(file) = app.get_mut::<Files>().file_mut(key) {
        file.adding = false;
    }
    match saved {
        Ok(path) => app.emit(tx, AttachFiles { thread, paths: vec![path] }),
        Err(error) => {
            let title = t(app, "Unable to add to chat", &[]);
            let description = reason(app, &error);
            toast(app, tx, Toast::error(title).description(description));
        }
    }
}

fn remove_old(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let made = entry.metadata().and_then(|it| it.modified()).ok();
        if made.and_then(|made| made.elapsed().ok()).is_some_and(|age| age > KEPT) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_attachment_id_on_two_machines_has_two_views_and_a_safe_download_name() {
        let key = |environment: &str, name: &str| {
            let thread = ThreadRef { environment: environment.into(), thread: "chat".into() };
            let file = AttachedFile {
                id: "abc".into(),
                name: name.into(),
                mime_type: "text/plain".into(),
                size: 20,
            };
            FileKey::attachment(&thread, file)
        };
        let local = key("local", "../notes.txt");
        let remote = key("remote", "../notes.txt");
        assert_ne!(local, remote);
        assert_ne!(local.id(), remote.id());
        assert_eq!(remote.name(), "notes.txt");
        assert_eq!(key("remote", "..").name(), "file");
        assert_eq!(key("remote", "C:notes.txt").name(), "file");
    }

    #[test]
    fn a_name_without_an_ending_gets_its_types() {
        assert_eq!(typed_name("report", "application/pdf"), "report.pdf");
        assert_eq!(typed_name("page", "text/html; charset=utf-8"), "page.html");
        assert_eq!(typed_name("video.ts", "video/mp2t"), "video.ts");
        assert_eq!(typed_name("Makefile", "text/plain"), "Makefile");
        assert_eq!(typed_name("../notes.md", "text/markdown"), "notes.md");
    }
}
