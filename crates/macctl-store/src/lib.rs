//! Private, immutable SQLite records for scans and preview plans.
mod history;
use macctl_core::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::Duration,
};
pub struct Store {
    conn: Connection,
    history_identity: String,
}
fn db_error(e: rusqlite::Error) -> ApiError {
    ApiError::new("STORE_ERROR", e.to_string(), 8)
}
fn corrupt(e: serde_json::Error) -> ApiError {
    ApiError::new("STORE_CORRUPT", e.to_string(), 8)
}
fn unsafe_state(message: &str) -> ApiError {
    ApiError::new("UNSAFE_STATE_DIRECTORY", message, 4)
}
impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        if dir
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(unsafe_state(
                "State directory must not contain parent traversal",
            ));
        }
        // lstat on link/ or link/. otherwise follows the directory symlink.
        let normalized: std::path::PathBuf = dir.components().collect();
        let dir = normalized.as_path();
        // SAFETY: geteuid has no preconditions and does not modify process state.
        let uid = unsafe { libc::geteuid() };
        if !dir.exists() && !dir.is_symlink() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(ApiError::io)?;
        }
        let meta = fs::symlink_metadata(dir).map_err(ApiError::io)?;
        if !meta.is_dir()
            || meta.file_type().is_symlink()
            || meta.uid() != uid
            || meta.mode() & 0o077 != 0
        {
            return Err(unsafe_state(
                "State directory must be an owned, private directory, not a symlink",
            ));
        }
        let db = dir.join("index.sqlite3");
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&db)
        {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(ApiError::io(e)),
        }
        for name in ["index.sqlite3", "index.sqlite3-wal", "index.sqlite3-shm"] {
            match fs::symlink_metadata(dir.join(name)) {
                Ok(m)
                    if !m.is_file()
                        || m.file_type().is_symlink()
                        || m.uid() != uid
                        || m.mode() & 0o077 != 0
                        || m.nlink() != 1 =>
                {
                    return Err(unsafe_state(
                        "State files must be private owned regular files with one link",
                    ));
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(ApiError::io(e)),
            }
        }
        let mut conn = Connection::open(&db).map_err(db_error)?;
        conn.busy_timeout(Duration::from_secs(2))
            .map_err(db_error)?;
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?;
        if version != 0 && version != 1 && version != 2 {
            return Err(ApiError::new(
                "STORE_VERSION_UNSUPPORTED",
                format!("Store schema version {version} is not supported"),
                7,
            ));
        }
        if version == 0 {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_error)?;
            let locked_version: i64 = tx
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(db_error)?;
            if locked_version == 0 {
                tx.execute_batch("CREATE TABLE scans (seq INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE, data TEXT NOT NULL, summary TEXT NOT NULL);
                    CREATE TABLE candidates (id TEXT PRIMARY KEY, scan_id TEXT NOT NULL REFERENCES scans(id));
                    CREATE TABLE plans (id TEXT PRIMARY KEY, data TEXT NOT NULL);
                    PRAGMA user_version=1;").map_err(db_error)?;
            } else if locked_version != 1 && locked_version != 2 {
                return Err(ApiError::new(
                    "STORE_VERSION_UNSUPPORTED",
                    "Store schema changed during initialization",
                    7,
                ));
            }
            tx.commit().map_err(db_error)?;
        }
        conn.execute_batch("BEGIN IMMEDIATE; CREATE TABLE IF NOT EXISTS resources(kind TEXT NOT NULL,id TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,PRIMARY KEY(kind,id)); PRAGMA user_version=2; COMMIT;").map_err(db_error)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")
            .map_err(db_error)?;
        conn.execute("INSERT OR IGNORE INTO resources(kind,id,data,created_at) VALUES('_store','history_identity',?1,?2)",params![serde_json::to_string(&macctl_core::new_id("store")).map_err(corrupt)?,macctl_core::now()]).map_err(db_error)?;
        let identity: String = conn
            .query_row(
                "SELECT data FROM resources WHERE kind='_store' AND id='history_identity'",
                [],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        let history_identity: String = serde_json::from_str(&identity).map_err(corrupt)?;
        if history_identity.is_empty() {
            return Err(ApiError::new(
                "STORE_CORRUPT",
                "Missing history cursor identity",
                8,
            ));
        }
        Ok(Self {
            conn,
            history_identity,
        })
    }
    pub fn save_scan(&mut self, scan: &Scan) -> Result<()> {
        let data = serde_json::to_string(scan).map_err(corrupt)?;
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute(
            "INSERT INTO scans(id,data,summary) VALUES(?1,?2,?3)",
            params![
                scan.summary.id,
                data,
                serde_json::to_string(&scan.summary).map_err(corrupt)?
            ],
        )
        .map_err(db_error)?;
        {
            let mut stmt = tx
                .prepare("INSERT INTO candidates(id,scan_id) VALUES(?1,?2)")
                .map_err(db_error)?;
            for c in &scan.candidates {
                stmt.execute(params![c.id, scan.summary.id])
                    .map_err(db_error)?;
            }
        }
        tx.commit().map_err(db_error)
    }
    pub fn load_scan(&self, id: &str) -> Result<Scan> {
        let data: Option<String> = self
            .conn
            .query_row("SELECT data FROM scans WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        serde_json::from_str(&data.ok_or_else(|| ApiError::new("NOT_FOUND", "Scan not found", 2))?)
            .map_err(corrupt)
    }
    pub fn latest_summary(&self) -> Result<Option<ScanSummary>> {
        let data: Option<String> = self
            .conn
            .query_row(
                "SELECT summary FROM scans ORDER BY seq DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        data.map(|s| serde_json::from_str(&s).map_err(corrupt))
            .transpose()
    }
    pub fn candidate(&self, id: &str) -> Result<Candidate> {
        let scan_id: Option<String> = self
            .conn
            .query_row("SELECT scan_id FROM candidates WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_error)?;
        let scan = self.load_scan(
            &scan_id.ok_or_else(|| ApiError::new("NOT_FOUND", "Candidate not found", 2))?,
        )?;
        scan.candidates
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| {
                ApiError::new("STORE_CORRUPT", "Candidate index points to absent item", 8)
            })
    }
    pub fn save_plan(&self, plan: &Plan) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO plans(id,data) VALUES(?1,?2)",
                params![plan.id, serde_json::to_string(plan).map_err(corrupt)?],
            )
            .map_err(db_error)?;
        Ok(())
    }
    pub fn load_plan(&self, id: &str) -> Result<Plan> {
        let data: Option<String> = self
            .conn
            .query_row("SELECT data FROM plans WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        serde_json::from_str(&data.ok_or_else(|| ApiError::new("NOT_FOUND", "Plan not found", 2))?)
            .map_err(corrupt)
    }
}

impl Store {
    pub fn save_resource(&self, kind: &str, id: &str, value: &serde_json::Value) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO resources(kind,id,data,created_at) VALUES(?1,?2,?3,?4)",
                params![
                    kind,
                    id,
                    serde_json::to_string(value).map_err(corrupt)?,
                    macctl_core::now()
                ],
            )
            .map_err(db_error)?;
        Ok(())
    }
    pub fn resource(&self, kind: &str, id: &str) -> Result<Option<serde_json::Value>> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM resources WHERE kind=?1 AND id=?2",
                params![kind, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        value
            .map(|v| serde_json::from_str(&v).map_err(corrupt))
            .transpose()
    }
}

impl Store {
    /// Mutable non-authority application preferences, separate from immutable execution records.
    pub fn save_setting(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        self.conn.execute("INSERT INTO resources(kind,id,data,created_at) VALUES('settings',?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data,created_at=excluded.created_at",params![key,serde_json::to_string(value).map_err(corrupt)?,macctl_core::now()]).map_err(db_error)?;
        Ok(())
    }
    pub fn setting(&self, key: &str) -> Result<Option<serde_json::Value>> {
        self.resource("settings", key)
    }
}
