//! File references for other applications. A paste can happen well after the copy.
use std::path::PathBuf;
use std::time::Duration;

use rune::{ClipboardContent, Tx};
use t3_core::App;
use t3_prefs::t;
use t3_ui::{Toast, toast};

const KEY: &str = "copy-file";
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// Reserve a private directory, never accepting path components from a remote file name.
pub fn staging_path(name: &str) -> std::io::Result<PathBuf> {
    let folder = t3_prefs::state_dir().join("file-copies");
    std::fs::create_dir_all(&folder)?;
    for entry in std::fs::read_dir(&folder)?.flatten() {
        let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|age| age > KEPT) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let dir = folder.join(&*t3_store::new_id());
    std::fs::create_dir(&dir)?;
    Ok(dir.join(filename(name)))
}

pub(crate) fn filename(name: &str) -> &str {
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    if name.contains(':') || crate::disk::name_problem(name, false).is_some() {
        "file"
    } else {
        name
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct FileCopy(u64);

impl FileCopy {
    pub fn begin(app: &mut App, tx: &mut Tx) -> Self {
        let copy = Self(app.try_get::<Self>().map_or(1, |old| old.0 + 1));
        app.insert(copy);
        toast(app, tx, Toast::loading(t!(app, "Copying file…")).key(KEY));
        copy
    }

    pub fn finish(self, app: &mut App, tx: &mut Tx, result: Result<PathBuf, String>) {
        // A slow download must not replace a file copied more recently.
        if app.try_get::<Self>() != Some(&self) {
            return;
        }
        let path = match result {
            Ok(path) => path,
            Err(reason) => return failed(app, tx, reason),
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let content = ClipboardContent::default().with_files([path]);
        tx.copy_rich_then(content, move |app: &mut App, result, tx: &mut Tx| {
            if app.try_get::<Self>() != Some(&self) {
                return;
            }
            match result {
                Ok(()) => toast(
                    app,
                    tx,
                    Toast::success(t!(app, "File copied")).key(KEY).description(name),
                ),
                Err(error) => failed(app, tx, error.to_string()),
            }
        });
    }
}

fn failed(app: &mut App, tx: &mut Tx, reason: String) {
    toast(app, tx, Toast::error(t!(app, "Could not copy file")).key(KEY).description(reason));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_earlier_download_cannot_overwrite_the_later_copy() {
        let mut app = App::default();
        let mut tx = Tx::default();
        app.insert(FileCopy(2));
        FileCopy(1).finish(&mut app, &mut tx, Ok("old.txt".into()));
        assert!(!tx.has_pending_copy());
        FileCopy(2).finish(&mut app, &mut tx, Ok("new.txt".into()));
        assert!(tx.has_pending_copy());
    }

    #[test]
    fn downloaded_names_stay_in_their_own_directory() {
        for (name, expected) in [
            ("../report.pdf", "report.pdf"),
            (r"C:\notes.txt", "notes.txt"),
            ("image.png", "image.png"),
            ("..", "file"),
            ("C:secret", "file"),
            ("", "file"),
        ] {
            assert_eq!(filename(name), expected);
        }
    }
}
