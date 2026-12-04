//! Durable, plan-bound execution shared by command-line and application clients.
mod files;
pub use files::{open_cleanup_paths, prepare_file};
use macctl_core::{
    ActionBackend, ActionSpec, ApiError, Intent, PathValue, Result, decode, new_id, now, to_value,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Plan {
    id: String,
    schema_version: u32,
    created_at: String,
    expires_at: String,
    host: String,
    user: u32,
    digest: String,
    actions: Vec<ActionSpec>,
    prerequisites: Vec<Prerequisite>,
}
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
struct Prerequisite {
    action: ActionSpec,
    receipt: Value,
}
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
struct Item {
    action: ActionSpec,
    state: String,
    receipt: Option<Value>,
    error: Option<ApiError>,
}
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
struct Operation {
    id: String,
    plan_id: String,
    digest: String,
    idempotency_key: String,
    state: String,
    created_at: String,
    updated_at: String,
    actions: Vec<Item>,
    bytes_moved_to_trash: u64,
    bytes_deleted_logical: u64,
    bytes_quarantined: u64,
    bytes_restored: u64,
    estimated_reclaimable_bytes: Option<u64>,
    observed_free_space_delta: Option<i64>,
    accounting_complete: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Apply {
    plan_id: String,
    accept_digest: String,
    idempotency_key: String,
    #[serde(default)]
    allow_irreversible: bool,
    #[serde(default)]
    skip_unavailable_cleanup: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(default)]
    compact: bool,
    #[serde(default = "default_limit")]
    limit: usize,
    #[serde(default)]
    cursor: Option<String>,
}
pub fn cleanup_item_unavailable(error: &ApiError) -> bool {
    matches!(
        error.code.as_str(),
        "PLAN_STALE"
            | "IN_USE"
            | "RESOURCE_BUSY"
            | "ACCESS_DENIED"
            | "OWNERSHIP_UNVERIFIED"
            | "DESTINATION_CONFLICT"
            | "TRASH_UNAVAILABLE"
    )
}

fn operation_result(mut op: Operation, compact: bool) -> Result<Value> {
    // Full manifests and recovery receipts remain in the operation store.
    if compact {
        for item in &mut op.actions {
            item.action.expected = Value::Null;
            if let Some(fields) = item.receipt.as_mut().and_then(Value::as_object_mut) {
                fields.remove("destination_manifest");
                fields.remove("original_permissions");
            }
        }
    }
    to_value(op)
}

fn default_limit() -> usize {
    100
}
fn state_error(message: impl Into<String>) -> ApiError {
    ApiError::new("STATE_ERROR", message, 1)
}
fn db_error(e: rusqlite::Error) -> ApiError {
    state_error(e.to_string())
}
fn conflict(message: &str) -> ApiError {
    ApiError::new("CONFLICT", message, 6)
}
fn host() -> Result<String> {
    let mut buf = [0u8; 256];
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return Err(ApiError::io(std::io::Error::last_os_error()));
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
}
fn digest(plan: &Plan) -> Result<String> {
    let mut value = to_value(plan)?;
    value.as_object_mut().unwrap().remove("digest");
    Ok(format!(
        "sha256:{}",
        Sha256::digest(serde_json::to_vec(&value).map_err(|e| state_error(e.to_string()))?)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ))
}
fn valid_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 200
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ApiError::invalid("Invalid resource ID"));
    }
    Ok(())
}
struct UserLock(File);
impl UserLock {
    fn acquire() -> Result<Self> {
        let uid = unsafe { libc::geteuid() };
        let path = PathBuf::from(format!("/private/tmp/macctl-executor-{uid}.lock"));
        #[cfg(not(target_os = "macos"))]
        let path = PathBuf::from(format!("/tmp/macctl-executor-{uid}.lock"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(ApiError::io)?;
        let m = file.metadata().map_err(ApiError::io)?;
        if m.uid() != uid || !m.is_file() || m.nlink() != 1 || m.mode() & 0o077 != 0 {
            return Err(conflict("Unsafe shared executor lock"));
        }
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(ApiError::new(
                "EXECUTOR_BUSY",
                "Another executor is mutating resources",
                6,
            ));
        }
        Ok(Self(file))
    }
}
impl Drop for UserLock {
    fn drop(&mut self) {
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

pub struct Executor {
    db: Connection,
    state: PathBuf,
    #[cfg(test)]
    fixture_trash: Option<PathBuf>,
}
impl Executor {
    pub fn open(state: &Path) -> Result<Self> {
        if !state.is_absolute() {
            return Err(ApiError::invalid("State path must be absolute"));
        }
        fs::create_dir_all(state).map_err(ApiError::io)?;
        // Check ancestors before opening sqlite and all state children.
        let dir = files::open_target(state)?;
        let meta = dir.metadata().map_err(ApiError::io)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
            return Err(ApiError::new(
                "ACCESS_DENIED",
                "State must be a user-owned directory",
                4,
            ));
        }
        fs::set_permissions(state, fs::Permissions::from_mode(0o700)).map_err(ApiError::io)?;
        let path = state.join("executor.sqlite");
        for suffix in [
            "executor.sqlite",
            "executor.sqlite-wal",
            "executor.sqlite-shm",
            "executor.sqlite-journal",
        ] {
            let path = state.join(suffix);
            if let Ok(m) = fs::symlink_metadata(&path)
                && (!m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1)
            {
                return Err(conflict("Unsafe executor state entry"));
            }
        }
        let db = Connection::open(path).map_err(db_error)?;
        db.busy_timeout(std::time::Duration::from_secs(2))
            .map_err(db_error)?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; CREATE TABLE IF NOT EXISTS plans(id TEXT PRIMARY KEY,json TEXT NOT NULL); CREATE TABLE IF NOT EXISTS operations(id TEXT PRIMARY KEY,plan_id TEXT NOT NULL UNIQUE,key TEXT NOT NULL UNIQUE,json TEXT NOT NULL); CREATE TABLE IF NOT EXISTS entries(id TEXT PRIMARY KEY,json TEXT NOT NULL);").map_err(db_error)?;
        fs::set_permissions(
            state.join("executor.sqlite"),
            fs::Permissions::from_mode(0o600),
        )
        .map_err(ApiError::io)?;
        Ok(Self {
            db,
            state: state.to_owned(),
            #[cfg(test)]
            fixture_trash: None,
        })
    }
    pub fn quarantine_destination(&self) -> Result<PathBuf> {
        use std::os::unix::fs::DirBuilderExt;
        let root = self.state.join("quarantine");
        match fs::DirBuilder::new().mode(0o700).create(&root) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(ApiError::io(e)),
        }
        let meta = files::open_target(&root)?
            .metadata()
            .map_err(ApiError::io)?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(ApiError::new(
                "ACCESS_DENIED",
                "Quarantine store must be private and user-owned",
                4,
            ));
        }
        Ok(root.join(new_id("q")))
    }
    /// Choose a reversible destination before showing the user a frozen cleanup review.
    pub fn prepare_cleanup_destination(&self, action: &mut ActionSpec) -> Result<()> {
        if action.kind != "files.trash" {
            return Ok(());
        }
        let source = files::params(action)?.path.to_path()?;
        if let Err(error) = files::native_trash_preflight(&source) {
            if !matches!(error.code.as_str(), "ACCESS_DENIED" | "TRASH_UNAVAILABLE") {
                return Err(error);
            }
            let destination = self.quarantine_destination()?;
            files::destination_available(&source, &destination)?;
            action.kind = "files.quarantine".into();
            action.params["destination"] = to_value(PathValue::from_path(&destination))?;
            // The parent directory is private. Preserve modes on the entire tree.
            action.expected["cleanup_recovery"] = json!(true);
        }
        Ok(())
    }
    pub fn create_plan(&self, actions: Vec<ActionSpec>) -> Result<Value> {
        self.create_with_prerequisites(actions, vec![])
    }
    fn create_with_prerequisites(
        &self,
        actions: Vec<ActionSpec>,
        prerequisites: Vec<Prerequisite>,
    ) -> Result<Value> {
        if actions.is_empty() || actions.len() > 10_000 {
            return Err(ApiError::invalid("Plans require 1..=10000 actions"));
        }
        let mut ids = std::collections::HashSet::new();
        let mut paths: Vec<PathBuf> = vec![];
        for a in &actions {
            valid_id(&a.id)?;
            if !ids.insert(a.id.clone()) {
                return Err(ApiError::invalid("Duplicate action ID"));
            }
            if files::is_file(&a.kind) {
                let p = files::params(a)?.path.to_path()?;
                let managed_recovery = matches!(a.kind.as_str(), "files.restore" | "trash.purge")
                    && p.parent() == Some(self.state.join("quarantine").as_path());
                if !managed_recovery && (p.starts_with(&self.state) || self.state.starts_with(&p)) {
                    return Err(ApiError::invalid(
                        "Executor state cannot be a mutation target",
                    ));
                }
                if paths
                    .iter()
                    .any(|prev| p.starts_with(prev) || prev.starts_with(&p))
                {
                    return Err(ApiError::invalid("Overlapping file targets in one plan"));
                }
                paths.push(p);
                if matches!(a.kind.as_str(), "files.delete" | "trash.purge") && !a.irreversible {
                    return Err(ApiError::invalid("Deletion must declare irreversible"));
                }
                files::manifest(a)?;
            }
        }
        let mut destinations = std::collections::HashSet::new();
        for action in &actions {
            if !files::is_file(&action.kind) {
                continue;
            }
            let params = files::params(action)?;
            if let Some(destination) = params.destination {
                let destination = destination.to_path()?;
                let controlled_quarantine = action.kind == "files.quarantine"
                    && destination.parent() == Some(self.state.join("quarantine").as_path());
                if action.kind == "files.quarantine" && !controlled_quarantine {
                    return Err(ApiError::invalid(
                        "Quarantine destination must be allocated inside the private executor quarantine store",
                    ));
                }
                if (!controlled_quarantine && destination.starts_with(&self.state))
                    || self.state.starts_with(&destination)
                    || paths
                        .iter()
                        .any(|p| destination.starts_with(p) || p.starts_with(&destination))
                    || !destinations.insert(destination)
                {
                    return Err(ApiError::invalid(
                        "Overlapping or state-directory destination",
                    ));
                }
            }
            if let Some(keeper) = params.provider_guard.as_ref().and_then(|g| g.get("keeper")) {
                let keeper: PathValue = decode(keeper.clone())?;
                let keeper = keeper.to_path()?;
                if paths.iter().any(|p| keeper.starts_with(p)) {
                    return Err(ApiError::invalid(
                        "Duplicate keeper must remain outside the entire mutation selection",
                    ));
                }
            }
        }
        let created = chrono::Utc::now();
        let mut plan = Plan {
            id: new_id("p"),
            schema_version: 1,
            created_at: created.to_rfc3339(),
            expires_at: (created + chrono::Duration::minutes(30)).to_rfc3339(),
            host: host()?,
            user: unsafe { libc::geteuid() },
            digest: String::new(),
            actions,
            prerequisites,
        };
        plan.digest = digest(&plan)?;
        self.db
            .execute(
                "INSERT INTO plans(id,json) VALUES(?1,?2)",
                params![plan.id, serde_json::to_string(&plan).unwrap()],
            )
            .map_err(db_error)?;
        to_value(plan)
    }
    fn plan(&self, id: &str) -> Result<Plan> {
        valid_id(id)?;
        let s: Option<String> = self
            .db
            .query_row("SELECT json FROM plans WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        serde_json::from_str(&s.ok_or_else(|| ApiError::new("NOT_FOUND", "Plan not found", 2))?)
            .map_err(|e| state_error(e.to_string()))
    }
    pub fn inspect_plan(&self, id: &str) -> Result<Value> {
        to_value(self.plan(id)?)
    }
    fn check_plan(&self, p: &Plan) -> Result<()> {
        if p.digest != digest(p)? {
            return Err(ApiError::new(
                "DIGEST_MISMATCH",
                "Stored plan integrity check failed",
                5,
            ));
        }
        if p.host != host()? || p.user != unsafe { libc::geteuid() } {
            return Err(ApiError::new(
                "PLAN_BINDING_MISMATCH",
                "Plan belongs to another host or user",
                5,
            ));
        }
        let expiry = chrono::DateTime::parse_from_rfc3339(&p.expires_at)
            .map_err(|e| state_error(e.to_string()))?;
        if expiry < chrono::Utc::now() {
            return Err(ApiError::new(
                "PLAN_EXPIRED",
                "Plan expired; create and accept a new plan",
                5,
            ));
        }
        Ok(())
    }
    /// Check only the originally captured target. Never rebuild a manifest to resolve a mismatch.
    pub fn validate_cleanup_item(
        &self,
        action: &ActionSpec,
        backend: &dyn ActionBackend,
        active: &std::collections::HashSet<PathBuf>,
    ) -> Result<()> {
        if active.contains(&files::params(action)?.path.to_path()?) {
            return Err(ApiError::new("IN_USE", "An app is using this item.", 4));
        }
        self.validate_action(action, backend)
    }

    fn validate_action(&self, a: &ActionSpec, backend: &dyn ActionBackend) -> Result<()> {
        if files::is_file(&a.kind) {
            if a.kind == "files.quarantine" {
                self.quarantine_destination()?;
            }
            files::validate(a)?;
            if files::params(a)?.provider_guard.is_some() {
                backend.validate(a)?;
            }
            Ok(())
        } else {
            backend.validate(a)
        }
    }
    // Permission readiness belongs to execution, not reviewable plan creation,
    // metadata validation, or retry planning. A successful plan validation does
    // not imply that macOS currently permits the future mutation.
    fn validate_execution_access(&self, action: &ActionSpec) -> Result<()> {
        if action.kind == "files.trash" {
            let source = files::params(action)?.path.to_path()?;
            #[cfg(test)]
            if let Some(directory) = &self.fixture_trash {
                files::trash_directory_access(directory)?;
            } else {
                files::native_trash_preflight(&source)?;
            }
            #[cfg(not(test))]
            files::native_trash_preflight(&source)?;
        }
        Ok(())
    }
    fn preflight(&self, p: &Plan, backend: &dyn ActionBackend) -> Result<()> {
        self.check_plan(p)?;
        if p.actions
            .iter()
            .any(|a| a.expected["check_open_files"] == true)
        {
            let active = open_cleanup_paths()?;
            for action in &p.actions {
                if action.expected["check_open_files"] == true
                    && active.contains(&files::params(action)?.path.to_path()?)
                {
                    return Err(ApiError::new(
                        "IN_USE",
                        "A reviewed item is now in use. Check the files again.",
                        4,
                    ));
                }
            }
        }
        for prereq in &p.prerequisites {
            let value = self.reconcile_action(&prereq.action, Some(&prereq.receipt), backend)?;
            if value["state"] != "completed" {
                return Err(ApiError::new(
                    "PREREQUISITE_CHANGED",
                    "Completed action postcondition no longer holds",
                    5,
                ));
            }
        }
        for a in &p.actions {
            self.validate_action(a, backend)?;
        }
        Ok(())
    }
    pub fn validate_plan(&self, id: &str, backend: &dyn ActionBackend) -> Result<Value> {
        let p = self.plan(id)?;
        self.preflight(&p, backend)?;
        Ok(
            json!({"plan_id":id,"digest":p.digest,"valid":true,"action_count":p.actions.len(),"execution_access":"checked_during_apply"}),
        )
    }
    fn save_operation(&self, op: &Operation) -> Result<()> {
        self.db
            .execute(
                "UPDATE operations SET json=?2 WHERE id=?1",
                params![op.id, serde_json::to_string(op).unwrap()],
            )
            .map_err(db_error)?;
        Ok(())
    }
    fn operation(&self, id: &str) -> Result<Operation> {
        valid_id(id)?;
        let s: Option<String> = self
            .db
            .query_row("SELECT json FROM operations WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_error)?;
        let mut op: Operation = serde_json::from_str(
            &s.ok_or_else(|| ApiError::new("NOT_FOUND", "Operation not found", 2))?,
        )
        .map_err(|e| state_error(e.to_string()))?;
        if op.state == "running" {
            op.state = "reconciliation_required".into();
        }
        Ok(op)
    }
    pub fn apply(&self, params: Value, backend: &dyn ActionBackend) -> Result<Value> {
        let args: Apply = decode(params)?;
        if args.idempotency_key.is_empty() || args.idempotency_key.len() > 200 {
            return Err(ApiError::invalid(
                "idempotency_key requires 1..=200 characters",
            ));
        }
        let _lock = UserLock::acquire()?;
        let prior: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT id,plan_id FROM operations WHERE key=?1",
                [&args.idempotency_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        if let Some((id, plan_id)) = prior {
            if plan_id != args.plan_id {
                return Err(ApiError::new(
                    "IDEMPOTENCY_CONFLICT",
                    "Key already belongs to another plan",
                    6,
                ));
            }
            let op = self.operation(&id)?;
            if op.digest != args.accept_digest {
                return Err(ApiError::new(
                    "DIGEST_MISMATCH",
                    "Accepted digest differs",
                    5,
                ));
            }
            return operation_result(op, args.skip_unavailable_cleanup);
        }
        if self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM operations WHERE plan_id=?1)",
                [&args.plan_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_error)?
        {
            return Err(ApiError::new(
                "PLAN_ALREADY_APPLIED",
                "Use the existing operation or create a retry plan",
                6,
            ));
        }
        let p = self.plan(&args.plan_id)?;
        if p.digest != args.accept_digest {
            return Err(ApiError::new(
                "DIGEST_MISMATCH",
                "Exact plan digest must be accepted",
                5,
            ));
        }
        if p.actions.iter().any(|a| a.irreversible) && !args.allow_irreversible {
            return Err(ApiError::new(
                "IRREVERSIBLE_ACK_REQUIRED",
                "allow_irreversible must be true",
                2,
            ));
        }
        if args.skip_unavailable_cleanup {
            self.check_plan(&p)?;
            if !p.prerequisites.is_empty()
                || !p.actions.iter().all(|action| {
                    action.expected["check_open_files"] == true
                        && action.expected["policy_ref"].is_null()
                        && matches!(
                            action.kind.as_str(),
                            "files.trash" | "files.quarantine" | "trash.purge"
                        )
                })
            {
                return Err(ApiError::invalid(
                    "Skipping unavailable items requires a reviewed cleanup batch",
                ));
            }
        } else {
            self.preflight(&p, backend)?;
            for action in &p.actions {
                self.validate_execution_access(action)?;
            }
        }
        let mut op = Operation {
            id: new_id("op"),
            plan_id: p.id,
            digest: p.digest,
            idempotency_key: args.idempotency_key,
            state: "running".into(),
            created_at: now(),
            updated_at: now(),
            actions: p
                .actions
                .into_iter()
                .map(|action| Item {
                    action,
                    state: "not_started".into(),
                    receipt: None,
                    error: None,
                })
                .collect(),
            bytes_moved_to_trash: 0,
            bytes_deleted_logical: 0,
            bytes_quarantined: 0,
            bytes_restored: 0,
            estimated_reclaimable_bytes: None,
            observed_free_space_delta: None,
            accounting_complete: true,
        };
        self.db
            .execute(
                "INSERT INTO operations(id,plan_id,key,json) VALUES(?1,?2,?3,?4)",
                params![
                    op.id,
                    op.plan_id,
                    op.idempotency_key,
                    serde_json::to_string(&op).unwrap()
                ],
            )
            .map_err(db_error)?;
        let total = op.actions.len();
        let mut cleaned = 0usize;
        let mut skipped = 0usize;
        let report = |phase: &str, item: Option<&str>, cleaned: usize, skipped: usize| {
            if args.skip_unavailable_cleanup {
                backend.on_event(&json!({"type":"cleanup.progress","phase":phase,"item":item,
                    "total":total,"cleaned":cleaned,"skipped":skipped}));
            }
        };
        for index in 0..op.actions.len() {
            if backend.is_cancelled() {
                op.state = "cancelled".into();
                break;
            }
            let action = op.actions[index].action.clone();
            let name = action.params["path"]["display"]
                .as_str()
                .and_then(|path| Path::new(path).file_name())
                .and_then(|name| name.to_str());
            report("checking", name, cleaned, skipped);
            let validation = if args.skip_unavailable_cleanup {
                files::params(&action).and_then(|params| {
                    if files::cleanup_target_open(&params.path.to_path()?)? {
                        return Err(ApiError::new("IN_USE", "An app is using this item.", 4));
                    }
                    self.validate_action(&action, backend)
                })
            } else {
                self.validate_action(&action, backend)
            };
            if let Err(error) = validation.and_then(|()| self.validate_execution_access(&action)) {
                if args.skip_unavailable_cleanup && cleanup_item_unavailable(&error) {
                    skipped += 1;
                    op.actions[index].state = "skipped".into();
                    op.actions[index].error = Some(error);
                    op.updated_at = now();
                    self.save_operation(&op)?;
                    backend.on_event(&json!({"type":"action.finished","operation_id":op.id,"action_id":action.id,"kind":action.kind,"state":"skipped"}));
                    continue;
                }
                op.actions[index].state = "failed_precondition".into();
                op.actions[index].error = Some(error);
                op.state = "partial".into();
                break;
            }
            op.actions[index].state = "started".into();
            op.updated_at = now();
            self.save_operation(&op)?;
            backend.on_event(&json!({"type":"action.started","operation_id":op.id,"action_id":action.id,"kind":action.kind,"state":"started"}));
            report(
                if action.irreversible {
                    "deleting"
                } else {
                    "moving"
                },
                name,
                cleaned,
                skipped,
            );
            let execution = self.execute_action(&action, backend, &mut |receipt| {
                op.actions[index].receipt = Some(receipt.clone());
                self.save_operation(&op)
            });
            match execution {
                Ok(receipt) => {
                    op.actions[index].state = "completed".into();
                    op.actions[index].receipt = Some(receipt.clone());
                    self.account(&mut op, &action, &receipt);
                    self.save_operation(&op)?;
                    backend.on_event(&json!({"type":"action.finished","operation_id":op.id,"action_id":action.id,"kind":action.kind,"state":"completed"}));
                    self.record_entry(&action, &receipt)?;
                    cleaned += 1;
                }
                Err(error) => {
                    op.actions[index].state = "uncertain".into();
                    op.accounting_complete = false;
                    op.actions[index].error = Some(error);
                    op.state = "reconciliation_required".into();
                    break;
                }
            }
        }
        report("finishing", None, cleaned, skipped);
        if op.state == "running" {
            op.state = if op.actions.iter().any(|i| i.state == "skipped") {
                "completed_with_skips"
            } else {
                "completed"
            }
            .into();
        }
        op.updated_at = now();
        self.save_operation(&op)?;
        for item in &op.actions {
            if matches!(item.state.as_str(), "uncertain" | "failed_precondition") {
                backend.on_event(&json!({"type":"action.finished","operation_id":op.id,"action_id":item.action.id,"kind":item.action.kind,"state":item.state}));
            }
        }
        operation_result(op, args.skip_unavailable_cleanup)
    }
    fn account(&self, op: &mut Operation, a: &ActionSpec, r: &Value) {
        let bytes = r["logical_bytes"].as_u64().unwrap_or(0);
        if files::is_file(&a.kind) && r["logical_bytes"].is_null() {
            op.accounting_complete = false;
        }
        match a.kind.as_str() {
            "files.trash" => op.bytes_moved_to_trash += bytes,
            "files.delete" | "trash.purge" => op.bytes_deleted_logical += bytes,
            "files.restore" => op.bytes_restored += bytes,
            "files.quarantine" => op.bytes_quarantined += bytes,
            _ => {}
        }
    }
    fn execute_action(
        &self,
        a: &ActionSpec,
        backend: &dyn ActionBackend,
        checkpoint: &mut dyn FnMut(&Value) -> Result<()>,
    ) -> Result<Value> {
        if !files::is_file(&a.kind) {
            return backend.execute(a);
        }
        let p = files::params(a)?;
        let path = p.path.to_path()?;
        let destination = match a.kind.as_str() {
            "files.delete" | "trash.purge" => {
                files::delete_exact(a)?;
                None
            }
            "files.trash" => {
                #[cfg(test)]
                let destination = if let Some(dir) = &self.fixture_trash {
                    let destination = dir.join(&a.id);
                    files::move_exact(&path, &destination)?;
                    destination
                } else {
                    files::native_trash(&path)?
                };
                #[cfg(not(test))]
                let destination = files::native_trash(&path)?;
                Some(destination)
            }
            "files.restore" | "files.quarantine" => {
                let destination = p.destination.as_ref().unwrap().to_path()?;
                files::move_exact(&path, &destination)?;
                Some(destination)
            }
            _ => unreachable!(),
        };
        // Persist the actual OS destination immediately, before inspecting moved contents.
        checkpoint(
            &json!({"state":"unverified","source":p.path,"destination":destination.as_deref().map(PathValue::from_path),"logical_bytes":null}),
        )?;
        let mut moved_manifest = if let Some(destination) = &destination {
            Some(files::snapshot(destination)?)
        } else {
            None
        };
        // Renames change ctime; compare stable identity and tree content metadata.
        if let Some(current) = &moved_manifest {
            let expected = files::manifest(a)?;
            if !same_moved_tree(&expected, current) {
                return Err(files::fail_stale());
            }
        }
        let restrict_permissions =
            a.kind == "files.quarantine" && a.expected["cleanup_recovery"] != true;
        let original_permissions = if restrict_permissions {
            Some(files::original_permissions(&files::manifest(a)?))
        } else {
            None
        };
        if let Some(destination) = &destination
            && (restrict_permissions || p.restore_permissions.is_some())
        {
            files::set_permissions(
                destination,
                moved_manifest.as_ref().unwrap(),
                p.restore_permissions.as_deref(),
            )?;
            moved_manifest = Some(files::snapshot(destination)?);
        }
        Ok(
            json!({"state":"completed","source":p.path,"destination":destination.as_deref().map(PathValue::from_path),"destination_manifest":moved_manifest,"original_permissions":original_permissions,"logical_bytes":a.estimated_bytes,"verified_at":now()}),
        )
    }
    fn record_entry(&self, a: &ActionSpec, r: &Value) -> Result<()> {
        if matches!(a.kind.as_str(), "files.trash" | "files.quarantine") {
            let entry = json!({"id":a.id,"kind":a.kind,"source":r["source"],"destination":r["destination"],"manifest":r["destination_manifest"],"logical_bytes":r["logical_bytes"],"original_permissions":r["original_permissions"],"created_at":now(),"managed":true});
            self.db
                .execute(
                    "INSERT OR REPLACE INTO entries(id,json) VALUES(?1,?2)",
                    params![a.id, entry.to_string()],
                )
                .map_err(db_error)?;
        }
        Ok(())
    }
    fn reconcile_action(
        &self,
        a: &ActionSpec,
        receipt: Option<&Value>,
        backend: &dyn ActionBackend,
    ) -> Result<Value> {
        if !files::is_file(&a.kind) {
            return backend.reconcile(a, receipt);
        }
        let p = files::params(a)?;
        let source = p.path.to_path()?;
        if matches!(a.kind.as_str(), "files.delete" | "trash.purge")
            && fs::symlink_metadata(files::holding_path(a)?).is_ok()
        {
            return Ok(
                json!({"state":"uncertain","reason":"Deletion holding directory requires inspection","holding_path":PathValue::from_path(&files::holding_path(a)?)}),
            );
        }
        let source_state = files::snapshot(&source);
        if source_state
            .as_ref()
            .is_ok_and(|v| Some(v) == files::manifest(a).ok().as_ref())
        {
            return Ok(json!({"state":"not_executed"}));
        }
        // Only definite absence counts. Permission errors and replaced resources remain ambiguous.
        let absent = files::parent(&source).is_ok()
            && fs::symlink_metadata(&source)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if absent {
            if matches!(a.kind.as_str(), "files.delete" | "trash.purge") {
                return Ok(
                    json!({"state":"completed","receipt":receipt.filter(|r|r["state"]=="completed").cloned().unwrap_or_else(||json!({"state":"completed","source":p.path,"logical_bytes":null,"reconciled":true,"attribution":"postcondition_only"}))}),
                );
            }
            let mut expected_moved = files::manifest(a)?;
            let restrict_permissions =
                a.kind == "files.quarantine" && a.expected["cleanup_recovery"] != true;
            let original_permissions = if restrict_permissions {
                Some(files::original_permissions(&expected_moved))
            } else {
                None
            };
            if restrict_permissions || p.restore_permissions.is_some() {
                for (index, entry) in expected_moved.iter_mut().enumerate() {
                    let mode = p.restore_permissions.as_ref().map_or(
                        if entry.identity.mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFDIR)
                        {
                            0o700
                        } else {
                            0o600
                        },
                        |m| m[index].mode,
                    );
                    entry.identity.mode = (entry.identity.mode & !0o7777) | mode;
                }
            }
            let destination = receipt
                .and_then(|r| serde_json::from_value::<PathValue>(r["destination"].clone()).ok())
                .or(p.destination);
            if let Some(destination) = destination
                && let Ok(current) = files::snapshot(&destination.to_path()?)
                && same_moved_tree(&expected_moved, &current)
            {
                return Ok(
                    json!({"state":"completed","receipt":receipt.filter(|r|r["state"]=="completed").cloned().unwrap_or_else(||json!({"state":"completed","source":p.path,"destination":destination,"destination_manifest":current,"original_permissions":original_permissions,"logical_bytes":null,"reconciled":true,"attribution":"postcondition_only"}))}),
                );
            }
        }
        Ok(
            json!({"state":"uncertain","reason":"Source/destination do not prove a unique outcome; no replay allowed"}),
        )
    }
    fn reconcile(&self, id: &str, backend: &dyn ActionBackend) -> Result<Value> {
        let _lock = UserLock::acquire()?;
        let mut op = self.operation(id)?;
        for i in 0..op.actions.len() {
            if !matches!(op.actions[i].state.as_str(), "started" | "uncertain") {
                continue;
            }
            let action = op.actions[i].action.clone();
            let outcome =
                self.reconcile_action(&action, op.actions[i].receipt.as_ref(), backend)?;
            match outcome["state"].as_str() {
                Some("completed") => {
                    let receipt = outcome.get("receipt").cloned().unwrap_or(outcome.clone());
                    op.actions[i].state = "completed".into();
                    op.actions[i].receipt = Some(receipt.clone());
                    self.account(&mut op, &action, &receipt);
                    self.record_entry(&action, &receipt)?;
                }
                Some("not_executed") => {
                    op.actions[i].state = "not_started".into();
                }
                _ => {
                    op.actions[i].state = "uncertain".into();
                }
            }
        }
        op.state = if op.actions.iter().all(|a| a.state == "completed") {
            "completed"
        } else if op
            .actions
            .iter()
            .all(|a| matches!(a.state.as_str(), "completed" | "skipped"))
        {
            "completed_with_skips"
        } else if op
            .actions
            .iter()
            .any(|a| a.state == "uncertain" || a.state == "started")
        {
            "reconciliation_required"
        } else {
            "partial"
        }
        .into();
        op.updated_at = now();
        self.save_operation(&op)?;
        // Recreate managed indexes if a crash interrupted indexing after the durable receipt.
        for item in &op.actions {
            if item.state == "completed"
                && let Some(receipt) = &item.receipt
            {
                self.record_entry(&item.action, receipt)?;
            }
        }
        to_value(op)
    }
    fn retry_plan(&self, id: &str, backend: &dyn ActionBackend) -> Result<Value> {
        self.reconcile(id, backend)?;
        let op = self.operation(id)?;
        if op
            .actions
            .iter()
            .any(|a| matches!(a.state.as_str(), "uncertain" | "started"))
        {
            return Err(ApiError::new(
                "RECONCILIATION_REQUIRED",
                "Uncertain actions cannot be retried",
                6,
            ));
        }
        let mut actions = vec![];
        let mut prerequisites = self.plan(&op.plan_id)?.prerequisites;
        for item in op.actions {
            if item.state == "completed" {
                prerequisites.push(Prerequisite {
                    action: item.action,
                    receipt: item
                        .receipt
                        .ok_or_else(|| state_error("Missing completed receipt"))?,
                });
            } else {
                self.validate_action(&item.action, backend)?;
                let mut a = item.action;
                a.id = new_id("a");
                actions.push(a);
            }
        }
        let mut seen = std::collections::HashSet::new();
        prerequisites.retain(|p| seen.insert(p.action.id.clone()));
        self.create_with_prerequisites(actions, prerequisites)
    }
    fn undo_plan(&self, id: &str) -> Result<Value> {
        let op = self.operation(id)?;
        if op.state == "reconciliation_required" {
            return Err(ApiError::new(
                "RECONCILIATION_REQUIRED",
                "Reconcile operation before undo planning",
                6,
            ));
        }
        let mut actions = vec![];
        for item in op.actions.iter().rev() {
            if item.state != "completed" {
                continue;
            }
            if !matches!(
                item.action.kind.as_str(),
                "files.trash" | "files.quarantine" | "files.restore"
            ) {
                return Err(ApiError::unsupported(
                    "Operation contains an action without safe undo",
                ));
            }
            let r = item
                .receipt
                .as_ref()
                .ok_or_else(|| state_error("Missing receipt"))?;
            let path: PathValue = decode(r["destination"].clone())?;
            let current = files::snapshot(&path.to_path()?)?;
            let expected: Vec<files::Entry> = decode(r["destination_manifest"].clone())?;
            if current != expected {
                return Err(files::fail_stale());
            }
            actions.push(prepare_file(&Intent {
                kind: "files.restore".into(),
                path: Some(path),
                destination: Some(decode(r["source"].clone())?),
                params: json!({"acknowledge_activity_unknown":true,"restore_permissions":r["original_permissions"]}),
            })?);
        }
        self.create_plan(actions)
    }
    fn entry(&self, id: &str) -> Result<Value> {
        valid_id(id)?;
        let entry: Option<String> = self
            .db
            .query_row("SELECT json FROM entries WHERE id=?1", [id], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        let mut entry: Value = serde_json::from_str(
            &entry.ok_or_else(|| ApiError::new("NOT_FOUND", "Managed entry not found", 2))?,
        )
        .map_err(|e| state_error(e.to_string()))?;
        let path: PathValue = decode(entry["destination"].clone())?;
        entry["status"] = json!(match files::snapshot(&path.to_path()?) {
            Ok(m) if serde_json::to_value(&m).unwrap() == entry["manifest"] => "available",
            Ok(_) => "changed",
            Err(_) => "unavailable",
        });
        Ok(entry)
    }
    fn trash_plan(&self, params: Value, purge: bool) -> Result<Value> {
        let s: Selection = decode(params)?;
        if s.ids.is_empty() {
            return Err(ApiError::invalid("ids must select managed entries"));
        }
        let mut actions = vec![];
        for id in s.ids {
            let entry = self.inspect_entry(&id)?;
            let native = entry["managed"] == false;
            if native && !purge {
                return Err(ApiError::invalid(
                    "Native Trash original path is unknown; create files.restore with explicit destination",
                ));
            }
            if !native && entry["status"] != "available" {
                return Err(files::fail_stale());
            }
            actions.push(prepare_file(&Intent {
                kind: if purge {
                    "trash.purge"
                } else {
                    "files.restore"
                }
                .into(),
                path: Some(decode(if native {
                    entry["path"].clone()
                } else {
                    entry["destination"].clone()
                })?),
                destination: if purge {
                    None
                } else {
                    Some(decode(entry["source"].clone())?)
                },
                params: json!({"acknowledge_activity_unknown":true,"restore_permissions":if purge{Value::Null}else{entry["original_permissions"].clone()}}),
            })?);
        }
        self.create_plan(actions)
    }
    fn native_inventory(&self, limit: usize) -> Value {
        let root = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".Trash"));
        #[cfg(test)]
        let root = self.fixture_trash.clone().or(root);
        let Some(root) = root else {
            return json!({"status":"unavailable","reason":"HOME unavailable","items":[]});
        };
        if let Err(error) = files::open_target(&root) {
            return json!({"status":"unavailable","error":error,"items":[]});
        }
        let entries = match fs::read_dir(&root) {
            Ok(v) => v,
            Err(e) => return json!({"status":"unavailable","error":ApiError::io(e),"items":[]}),
        };
        let mut items = vec![];
        let mut issues = vec![];
        let mut truncated = false;
        for entry in entries {
            if items.len() + issues.len() >= limit {
                truncated = true;
                break;
            }
            match entry {
                Ok(entry) => {
                    let path = entry.path();
                    match fs::symlink_metadata(&path) {
                        Ok(meta) => {
                            use std::os::unix::ffi::OsStrExt;
                            let hash = Sha256::digest(path.as_os_str().as_bytes())
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>();
                            let value = PathValue::from_path(&path);
                            let managed:Option<Value>=self.db.query_row("SELECT json FROM entries WHERE json_extract(json,'$.destination.display')=?1 AND json_extract(json,'$.destination.bytes_base64') IS ?2",params![value.display,value.bytes_base64],|r|r.get::<_,String>(0)).optional().ok().flatten().and_then(|v|serde_json::from_str(&v).ok()).filter(|v:&Value|v["manifest"][0]["identity"]["inode"]==meta.ino()&&v["manifest"][0]["identity"]["device"]==meta.dev());
                            items.push(json!({"id":format!("native_{hash}"),"path":value,"managed":managed.is_some(),"managed_id":managed.as_ref().map(|m|m["id"].clone()),"original_path":managed.as_ref().map(|m|m["source"].clone()),"original_path_status":if managed.is_some(){"recorded"}else{"unknown"},"logical_bytes":if meta.is_file(){Some(meta.len())}else{None},"kind":if meta.is_dir(){"directory"}else if meta.is_file(){"file"}else{"unsupported"},"restore":if managed.is_some(){"managed_restore_plan"}else{"explicit_destination_required"}}));
                        }
                        Err(e) => issues.push(
                            json!({"path":PathValue::from_path(&path),"error":ApiError::io(e)}),
                        ),
                    }
                }
                Err(e) => issues.push(json!({"error":ApiError::io(e)})),
            }
        }
        items.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        json!({"status":if truncated||!issues.is_empty(){"partial"}else{"complete"},"root":PathValue::from_path(&root),"items":items,"issues":issues,"truncated":truncated,"scope":"current_user_home_trash","volume_trashes":"not_included","observed_at":now()})
    }
    fn inspect_entry(&self, id: &str) -> Result<Value> {
        if !id.starts_with("native_") {
            return self.entry(id);
        }
        let inventory = self.native_inventory(1000);
        let item=inventory["items"].as_array().and_then(|items|items.iter().find(|v|v["id"]==id)).cloned().ok_or_else(||ApiError::new("NOT_FOUND","Native Trash entry not found in bounded inventory; use an explicit path intent",2))?;
        if let Some(managed) = item["managed_id"].as_str() {
            return self.entry(managed);
        }
        Ok(item)
    }
    fn list(&self, table: &str, params: Value) -> Result<Value> {
        let p: List = decode(params)?;
        if p.compact && table != "entries" {
            return Err(ApiError::invalid(
                "compact is only available for trash.list",
            ));
        }
        if !(1..=1000).contains(&p.limit) {
            return Err(ApiError::invalid("limit must be 1..=1000"));
        }
        let (snapshot, before) = if let Some(cursor) = p.cursor {
            let parts: Vec<_> = cursor.split(':').collect();
            if parts.len() != 3 || parts[0] != table {
                return Err(ApiError::invalid("Cursor belongs to another query"));
            }
            let snapshot = parts[1]
                .parse::<i64>()
                .map_err(|_| ApiError::invalid("Invalid cursor"))?;
            let before = parts[2]
                .parse::<i64>()
                .map_err(|_| ApiError::invalid("Invalid cursor"))?;
            if snapshot < 0 || before < 0 || before > snapshot {
                return Err(ApiError::invalid("Invalid cursor"));
            }
            (snapshot, before)
        } else {
            let max = self
                .db
                .query_row(
                    &format!("SELECT COALESCE(MAX(rowid),0) FROM {table}"),
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(db_error)?;
            (max, max.saturating_add(1))
        };
        let query = format!(
            "SELECT rowid,id FROM {table} WHERE rowid<=?1 AND rowid<?2 ORDER BY rowid DESC LIMIT ?3"
        );
        let mut stmt = self.db.prepare(&query).map_err(db_error)?;
        let ids = stmt
            .query_map(params![snapshot, before, (p.limit + 1) as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_error)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(db_error)?;
        let more = ids.len() > p.limit;
        let next = if more {
            Some(format!("{table}:{snapshot}:{}", ids[p.limit - 1].0))
        } else {
            None
        };
        let mut items = vec![];
        for (_, id) in ids.into_iter().take(p.limit) {
            items.push(if table == "entries" {
                let mut entry = self.entry(&id)?;
                if p.compact {
                    entry.as_object_mut().unwrap().retain(|key, _| {
                        matches!(key.as_str(), "id" | "source" | "logical_bytes" | "status")
                    });
                }
                entry
            } else {
                to_value(self.operation(&id)?)?
            });
        }
        Ok(
            json!({"items":items,"next_cursor":next,"inventory":if table=="entries"{"managed_and_native"}else{"operations"},"native_trash_inventory":if table=="entries" && !p.compact {self.native_inventory(p.limit)}else{Value::Null}}),
        )
    }
}
fn same_moved_tree(expected: &[files::Entry], actual: &[files::Entry]) -> bool {
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(e, a)| {
            e.relative == a.relative
                && e.identity.device == a.identity.device
                && e.identity.inode == a.identity.inode
                && e.identity.size == a.identity.size
                && e.identity.modified_sec == a.identity.modified_sec
                && e.identity.modified_nsec == a.identity.modified_nsec
                && e.identity.mode == a.identity.mode
                && e.identity.uid == a.identity.uid
                && e.identity.links == a.identity.links
        })
}

pub fn handle(
    method: &str,
    params: Value,
    state: &Path,
    backend: &dyn ActionBackend,
) -> Option<Result<Value>> {
    if !METHODS.contains(&method) {
        return None;
    }
    Some((|| {
        let executor = Executor::open(state)?;
        match method {
            "operations.list" => executor.list("operations", params),
            "trash.list" => executor.list("entries", params),
            "trash.restore-plan" => executor.trash_plan(params, false),
            "trash.purge-plan" => executor.trash_plan(params, true),
            _ => {
                let p: macctl_core::IdParams = decode(params)?;
                match method {
                    "operations.inspect" => to_value(executor.operation(&p.id)?),
                    "operations.reconcile" => executor.reconcile(&p.id, backend),
                    "operations.retry-plan" => executor.retry_plan(&p.id, backend),
                    "operations.undo-plan" => executor.undo_plan(&p.id),
                    "trash.inspect" => executor.inspect_entry(&p.id),
                    _ => unreachable!(),
                }
            }
        }
    })())
}
const METHODS: &[&str] = &[
    "operations.list",
    "operations.inspect",
    "operations.undo-plan",
    "operations.retry-plan",
    "operations.reconcile",
    "trash.list",
    "trash.inspect",
    "trash.restore-plan",
    "trash.purge-plan",
];
pub fn methods() -> Vec<Value> {
    METHODS.iter().map(|m|json!({"method":m,"availability":"available","side_effect":if m.ends_with("-plan")||m.ends_with("reconcile"){"local_state"}else{"inspect"},"network":false,"background":false})).collect()
}
pub fn schema(method: &str) -> Option<Value> {
    let props = match method {
        "plan.apply" => {
            json!({"plan_id":{"type":"string"},"accept_digest":{"type":"string"},"idempotency_key":{"type":"string"},"allow_irreversible":{"type":"boolean","default":false},"skip_unavailable_cleanup":{"type":"boolean","default":false}})
        }
        "operations.list" | "trash.list" => {
            let mut fields = json!({"limit":{"type":"integer","minimum":1,"maximum":1000,"default":100},"cursor":{"type":["string","null"]}});
            if method == "trash.list" {
                fields["compact"] = json!({"type":"boolean","default":false});
            }
            fields
        }
        "trash.restore-plan" | "trash.purge-plan" => {
            json!({"ids":{"type":"array","items":{"type":"string"},"minItems":1}})
        }
        m if METHODS.contains(&m) => json!({"id":{"type":"string"}}),
        _ => return None,
    };
    let required = match method {
        "plan.apply" => json!(["plan_id", "accept_digest", "idempotency_key"]),
        "operations.list" | "trash.list" => json!([]),
        "trash.restore-plan" | "trash.purge-plan" => json!(["ids"]),
        _ => json!(["id"]),
    };
    Some(
        json!({"type":"object","additionalProperties":false,"properties":props,"required":required}),
    )
}

#[cfg(test)]
mod tests;

/// Actual persisted execution resources for CLI and future application schema discovery.
pub fn resource_schemas() -> Value {
    json!({"plan":schemars::schema_for!(Plan),"operation":schemars::schema_for!(Operation),"action":schemars::schema_for!(ActionSpec)})
}
