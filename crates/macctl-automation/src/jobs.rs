use crate::{
    Runner, record, request,
    store::{Store, db_error, event, get, private_write, put},
    types::{Events, JobStart},
};
use macctl_core::{ApiError, Request, Result, decode};
use rusqlite::{TransactionBehavior, params};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};
fn terminal(s: &str) -> bool {
    matches!(s, "succeeded" | "failed" | "cancelled" | "interrupted")
}
pub(crate) fn start(s: &mut Store, state: &Path, p: JobStart, offline: bool) -> Result<Value> {
    if p.request.api_version != 1
        || ![
            "scan",
            "storage.usage",
            "storage.tree",
            "cleanup.inspect",
            "care.inspect",
            "duplicates.scan",
            "security.scan",
            "diagnostics.collect",
            "updates.check",
            "performance.sample",
            "plan.apply",
            "policies.run",
        ]
        .contains(&p.request.method.as_str())
    {
        return Err(ApiError::invalid(
            "Unsupported job request method/API version",
        ));
    }
    let mut job = record(
        "j",
        json!({"request":p.request,"offline":offline,"status":"queued","cancel_requested":false,"worker_pid":null,"result":null}),
    );
    let id = job["id"].as_str().expect("record id").to_owned();
    let tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
    tx.execute(
        "INSERT INTO records(kind,id,version,body) VALUES('job',?,1,?)",
        params![id, job.to_string()],
    )
    .map_err(db_error)?;
    event(&tx, &id, "queued", json!({}))?;
    tx.commit().map_err(db_error)?;
    if p.detach {
        let result = spawn(s, state, &id, offline);
        if let Err(error) = result {
            let tx =
                s.db.transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(db_error)?;
            job = get(&tx, "job", &id)?;
            if job["status"] == "queued" {
                job["status"] = json!("failed");
                job["error"] = json!(error);
                put(&tx, &job)?;
                event(&tx, &id, "failed", json!({"reason":"worker_spawn_failed"}))?;
            }
            tx.commit().map_err(db_error)?;
            return Err(error);
        }
    }
    Ok(job)
}
fn spawn(s: &Store, state: &Path, id: &str, offline: bool) -> Result<()> {
    let executable = std::env::current_exe().map_err(ApiError::io)?;
    let file = s.root.join("requests").join(format!("{id}.json"));
    private_write(
        &file,
        &serde_json::to_vec(&request("jobs.work", json!({"id":id})))
            .map_err(|e| ApiError::invalid(e.to_string()))?,
    )?;
    let mut command = Command::new(executable);
    command
        .args(crate::worker_arguments(
            &fs::canonicalize(state).map_err(ApiError::io)?,
            &file,
            offline,
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Only the current executable is launched; no shell or caller-provided program.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(file);
            Err(ApiError::io(e))
        }
    }
}
/// A single atomic update preserves concurrent cancellation and terminal-state writes.
pub fn report_storage_progress(state: &Path, id: &str, visited: usize) -> Result<()> {
    let store = Store::open(state)?;
    store.db.execute("UPDATE records SET body=json_set(body, '$.visited_entries', ?1) WHERE kind='job' AND id=?2 AND json_extract(body,'$.status')='running'", params![visited as i64,id]).map_err(db_error)?;
    Ok(())
}
/// One connection per cleanup worker. Updates are advisory and leave job ownership intact.
pub struct CleanupProgressWriter {
    db: std::sync::Mutex<rusqlite::Connection>,
    job_id: String,
}
impl CleanupProgressWriter {
    pub fn open(state: &Path, id: &str) -> Result<Self> {
        let db = Store::open(state)?.db;
        db.busy_timeout(std::time::Duration::from_millis(25))
            .map_err(db_error)?;
        Ok(Self {
            db: std::sync::Mutex::new(db),
            job_id: id.to_owned(),
        })
    }

    pub fn report(&self, progress: &Value) {
        if let Ok(db) = self.db.lock() {
            let _ = db.execute("UPDATE records SET body=json_set(body, '$.cleanup_progress', json(?1)) WHERE kind='job' AND id=?2 AND json_extract(body,'$.status')='running'",
                params![progress.to_string(), self.job_id]);
        }
    }
}

pub(crate) fn inspect(s: &mut Store, id: &str) -> Result<Value> {
    let ownership = crate::store::worker_lock(&s.root, id)?;
    let tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
    let mut job = get(&tx, "job", id)?;
    if job["status"] == "running" && ownership.is_some() {
        job["status"] = json!("interrupted");
        job["error"] = json!({"code":"WORKER_INTERRUPTED","message":"Worker exited before recording a terminal result; inspect operations before retrying"});
        put(&tx, &job)?;
        event(&tx, id, "interrupted", json!({}))?;
    }
    tx.commit().map_err(db_error)?;
    Ok(job)
}
pub(crate) fn cancel(s: &mut Store, id: &str) -> Result<Value> {
    let marker = s.cancel_path(id)?;
    let tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
    let mut job = get(&tx, "job", id)?;
    if !terminal(job["status"].as_str().unwrap_or("")) {
        match private_write(&marker, b"cancel\n") {
            Ok(()) => {}
            Err(_) if marker.exists() => {}
            Err(e) => return Err(e),
        }
        job["cancel_requested"] = json!(true);
        if job["status"] == "queued" {
            job["status"] = json!("cancelled");
        }
        put(&tx, &job)?;
        event(
            &tx,
            id,
            "cancellation_requested",
            json!({"status":job["status"]}),
        )?;
    }
    tx.commit().map_err(db_error)?;
    Ok(job)
}
pub(crate) fn work(s: &mut Store, id: &str, r: &dyn Runner) -> Result<Value> {
    let _ownership = crate::store::worker_lock(&s.root, id)?.ok_or_else(|| {
        ApiError::new("JOB_BUSY", "Job worker already owns the execution lock", 5)
    })?;
    let marker = s.cancel_path(id)?;
    let tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
    let mut job = get(&tx, "job", id)?;
    if terminal(job["status"].as_str().unwrap_or("")) {
        return Ok(job);
    }
    if job["status"] != "queued" {
        return Err(ApiError::new(
            "JOB_BUSY",
            "Job already has a worker; inspect interrupted jobs before creating a new job",
            5,
        ));
    }
    if marker.exists() {
        job["status"] = json!("cancelled");
        put(&tx, &job)?;
        event(&tx, id, "cancelled", json!({}))?;
        tx.commit().map_err(db_error)?;
        return Ok(job);
    }
    job["status"] = json!("running");
    job["worker_pid"] = json!(std::process::id());
    job["started_at"] = json!(macctl_core::now());
    put(&tx, &job)?;
    event(&tx, id, "running", json!({"pid":std::process::id()}))?;
    tx.commit().map_err(db_error)?;
    let _ = fs::remove_file(s.root.join("requests").join(format!("{id}.json")));
    let req: Request = decode(job["request"].clone())?;
    let inspection = matches!(
        req.method.as_str(),
        "storage.tree" | "cleanup.inspect" | "care.inspect"
    );
    let response = if marker.exists() {
        macctl_core::Response::failure(ApiError::new(
            "CANCELLED",
            "Job cancelled before execution",
            3,
        ))
    } else {
        r.run_job(
            req,
            &marker,
            job["offline"].as_bool().unwrap_or(true) || r.is_offline(),
        )
    };
    let status = if response
        .error
        .as_ref()
        .is_some_and(|e| e.code == "CANCELLED")
        || response.data["state"] == "cancelled"
    {
        "cancelled"
    } else if response.error.is_none()
        && (response.status == "ok" || (inspection && response.status == "partial"))
    {
        "succeeded"
    } else {
        "failed"
    };
    let result = serde_json::to_value(response).map_err(|e| ApiError::invalid(e.to_string()))?;
    let tx =
        s.db.transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
    job = get(&tx, "job", id)?;
    job["status"] = json!(status);
    job["result"] = result;
    job["finished_at"] = json!(macctl_core::now());
    put(&tx, &job)?;
    event(&tx, id, status, json!({"result":job["result"]}))?;
    tx.commit().map_err(db_error)?;
    Ok(job)
}
pub(crate) fn events(s: &Store, p: Events) -> Result<Value> {
    s.get("job", &p.id)?;
    if !(1..=1000).contains(&p.limit) {
        return Err(ApiError::invalid("Event limit must be 1..=1000"));
    }
    let mut stmt =
        s.db.prepare("SELECT body FROM events WHERE job_id=? AND seq>? ORDER BY seq LIMIT ?")
            .map_err(db_error)?;
    let rows = stmt
        .query_map(
            params![p.id, p.after.min(i64::MAX as u64) as i64, p.limit as i64],
            |r| r.get::<_, String>(0),
        )
        .map_err(db_error)?;
    let items: Vec<Value> = rows
        .map(|v| {
            serde_json::from_str(&v.map_err(db_error)?)
                .map_err(|e| ApiError::invalid(e.to_string()))
        })
        .collect::<Result<_>>()?;
    Ok(
        json!({"next_after":items.last().map(|v|v["seq"].clone()).unwrap_or(json!(p.after)),"items":items}),
    )
}
