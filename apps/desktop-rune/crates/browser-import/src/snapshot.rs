//! Copy a cookie database before reading it. The source browser may hold a live WAL, and we never
//! open its file for writing, so `VACUUM INTO` a throwaway copy and read that.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, OpenFlags};

use crate::ImportError;

/// A snapshot file that deletes itself when dropped.
pub(crate) struct Snapshot {
    path: PathBuf,
}

impl Snapshot {
    /// Opens the snapshot read-only.
    pub(crate) fn open(&self) -> Result<Connection, ImportError> {
        Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| ImportError::ReadFailed)
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        // The -wal and -shm files VACUUM INTO never creates are removed for good measure.
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = self.path.clone().into_os_string();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }
    }
}

pub(crate) fn snapshot(source: &Path) -> Result<Snapshot, ImportError> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let unique = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = format!("t3code-cookie-import-{}-{unique}.sqlite", std::process::id());
    let target = std::env::temp_dir().join(name);
    let _ = std::fs::remove_file(&target);

    let source_db = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(read_failed)?;
    // VACUUM INTO reads the source and writes a consistent copy, even over a live WAL.
    source_db
        .execute("VACUUM INTO ?1", [target.to_string_lossy().as_ref()])
        .map_err(read_failed)?;
    Ok(Snapshot { path: target })
}

fn read_failed(_: rusqlite::Error) -> ImportError {
    ImportError::ReadFailed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_copies_a_live_database_and_cleans_up() {
        let source = std::env::temp_dir().join(format!("t3code-src-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&source);
        let db = Connection::open(&source).unwrap();
        db.execute_batch(
            "create table t (a); insert into t values (1), (2); pragma journal_mode=wal;",
        )
        .unwrap();

        let snap = snapshot(&source).unwrap();
        let path = snap.path.clone();
        let copy = snap.open().unwrap();
        let count: i64 = copy.query_row("select count(*) from t", [], |row| row.get(0)).unwrap();
        assert_eq!(count, 2);
        drop(copy);
        drop(snap);
        assert!(!path.exists());

        drop(db);
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(source.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(source.with_extension("sqlite-shm"));
    }
}
