use macctl_core::{ApiError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
pub(crate) fn db_error(e: rusqlite::Error) -> ApiError {
    ApiError::new("AUTOMATION_STORE", e.to_string(), 8)
}
pub(crate) fn private_dir(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } => {
            return Err(ApiError::invalid(
                "Automation directory must be owned by current user and not a symlink",
            ));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(path).map_err(ApiError::io)?
        }
        Err(e) => return Err(ApiError::io(e)),
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(ApiError::io)
}
pub(crate) fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(ApiError::io)?;
    f.write_all(bytes).map_err(ApiError::io)?;
    f.sync_all().map_err(ApiError::io)
}
pub(crate) struct Store {
    pub db: Connection,
    pub root: PathBuf,
}
impl Store {
    pub fn open(state: &Path) -> Result<Self> {
        if !state.exists() {
            fs::create_dir_all(state).map_err(ApiError::io)?;
        }
        let root = state.join("automation");
        private_dir(&root)?;
        private_dir(&root.join("cancel"))?;
        private_dir(&root.join("requests"))?;
        private_dir(&root.join("workers"))?;
        let file = root.join("state.sqlite3");
        if !file.exists() {
            match private_write(&file, b"") {
                Ok(()) => {}
                Err(e) if file.exists() => {
                    let _ = e;
                }
                Err(e) => return Err(e),
            }
        }
        let m = fs::symlink_metadata(&file).map_err(ApiError::io)?;
        if !m.is_file() || m.uid() != unsafe { libc::geteuid() } {
            return Err(ApiError::invalid(
                "Automation database must be a regular owned file",
            ));
        }
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).map_err(ApiError::io)?;
        let db = Connection::open(file).map_err(db_error)?;
        db.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(db_error)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(db_error)?;
        if ![0, 1].contains(&version) {
            return Err(ApiError::new(
                "UNSUPPORTED_STORE_VERSION",
                format!("Unsupported automation database schema {version}"),
                7,
            ));
        }
        db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS records(kind TEXT NOT NULL,id TEXT PRIMARY KEY,version INTEGER NOT NULL,body TEXT NOT NULL); CREATE TABLE IF NOT EXISTS events(job_id TEXT NOT NULL,seq INTEGER NOT NULL,body TEXT NOT NULL,PRIMARY KEY(job_id,seq)); PRAGMA user_version=1;").map_err(db_error)?;
        Ok(Self { db, root })
    }
    pub fn get(&self, kind: &str, id: &str) -> Result<Value> {
        get(&self.db, kind, id)
    }
    pub fn list(&self, kind: &str) -> Result<Vec<Value>> {
        let mut stmt = self
            .db
            .prepare("SELECT body FROM records WHERE kind=? ORDER BY id")
            .map_err(db_error)?;
        stmt.query_map([kind], |r| r.get::<_, String>(0))
            .map_err(db_error)?
            .map(|r| {
                serde_json::from_str(&r.map_err(db_error)?)
                    .map_err(|e| ApiError::invalid(e.to_string()))
            })
            .collect()
    }
    pub fn insert(&self, kind: &str, value: &Value) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO records(kind,id,version,body) VALUES(?,?,?,?)",
                params![
                    kind,
                    value["id"].as_str(),
                    value["version"].as_i64(),
                    value.to_string()
                ],
            )
            .map_err(db_error)?;
        Ok(())
    }
    pub fn replace(&self, kind: &str, id: &str, version: u64, mut value: Value) -> Result<Value> {
        if version >= i64::MAX as u64 {
            return Err(ApiError::invalid("Version is out of range"));
        }
        value["version"] = json!(version + 1);
        value["updated_at"] = json!(macctl_core::now());
        if self
            .db
            .execute(
                "UPDATE records SET body=?,version=? WHERE kind=? AND id=? AND version=?",
                params![
                    value.to_string(),
                    (version + 1) as i64,
                    kind,
                    id,
                    version as i64
                ],
            )
            .map_err(db_error)?
            != 1
        {
            return Err(conflict());
        }
        Ok(value)
    }
    pub fn delete(&self, kind: &str, id: &str, version: u64) -> Result<Value> {
        if self
            .db
            .execute(
                "DELETE FROM records WHERE kind=? AND id=? AND version=?",
                params![kind, id, version as i64],
            )
            .map_err(db_error)?
            != 1
        {
            return Err(conflict());
        }
        Ok(json!({"id":id,"deleted":true}))
    }
    pub fn cancel_path(&self, id: &str) -> Result<PathBuf> {
        if !id.starts_with("j_") || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(ApiError::invalid("Invalid job ID"));
        }
        Ok(self.root.join("cancel").join(id))
    }
}
pub(crate) fn get(db: &Connection, kind: &str, id: &str) -> Result<Value> {
    let raw: Option<String> = db
        .query_row(
            "SELECT body FROM records WHERE kind=? AND id=?",
            params![kind, id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_error)?;
    serde_json::from_str(
        &raw.ok_or_else(|| ApiError::new("NOT_FOUND", format!("{kind} {id} not found"), 2))?,
    )
    .map_err(|e| ApiError::invalid(e.to_string()))
}
pub(crate) fn put(db: &Connection, value: &Value) -> Result<()> {
    db.execute(
        "UPDATE records SET body=? WHERE id=?",
        params![value.to_string(), value["id"].as_str()],
    )
    .map_err(db_error)?;
    Ok(())
}
pub(crate) fn event(db: &Connection, id: &str, kind: &str, data: Value) -> Result<()> {
    let seq: i64 = db
        .query_row(
            "SELECT COALESCE(MAX(seq),0)+1 FROM events WHERE job_id=?",
            [id],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    let value = json!({"seq":seq,"job_id":id,"type":kind,"at":macctl_core::now(),"data":data});
    db.execute(
        "INSERT INTO events VALUES(?,?,?)",
        params![id, seq, value.to_string()],
    )
    .map_err(db_error)?;
    Ok(())
}
pub(crate) fn conflict() -> ApiError {
    ApiError::new(
        "VERSION_CONFLICT",
        "Record changed; inspect its current version before editing",
        5,
    )
}

/// Kernel-released worker ownership survives neither process death nor PID reuse.
pub(crate) fn worker_lock(root: &Path, id: &str) -> Result<Option<fs::File>> {
    use std::os::fd::AsRawFd;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(ApiError::invalid("Invalid worker ID"));
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root.join("workers").join(id))
        .map_err(ApiError::io)?;
    let metadata = file.metadata().map_err(ApiError::io)?;
    if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(ApiError::invalid(
            "Worker lock must be an owned regular file",
        ));
    }
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(None)
    } else {
        Err(ApiError::io(error))
    }
}
