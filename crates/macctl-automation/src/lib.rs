//! Durable automation composed through the engine; never a second mutation path.
mod jobs;
pub use jobs::{CleanupProgressWriter, report_storage_progress};
mod policy;
mod schedules;
mod store;
mod types;
use macctl_core::{ApiError, Request, Response, Result, decode};
use serde_json::{Value, json};
use std::path::Path;
use store::Store;
use types::*;
pub trait Runner {
    /// Only hosts implementing the CLI worker entry point may self-launch.
    fn supports_worker_protocol(&self) -> bool {
        false
    }
    fn is_offline(&self) -> bool {
        false
    }
    fn run_job(&self, request: Request, cancel_file: &Path, offline: bool) -> Response {
        if offline != self.is_offline() {
            return Response::failure(ApiError::new(
                "EXECUTION_CONTEXT_UNSUPPORTED",
                "Runner cannot restore the job offline context",
                7,
            ));
        }
        self.run_cancellable(request, cancel_file)
    }
    fn run(&self, request: Request) -> Response;
    /// `cancel_file.exists()` requests cancellation at safe action boundaries.
    fn run_cancellable(&self, request: Request, _cancel_file: &Path) -> Response {
        self.run(request)
    }
}
const METHODS: &[&str] = &[
    "policies.create",
    "policies.update",
    "policies.delete",
    "policies.list",
    "policies.inspect",
    "policies.run",
    "schedules.create",
    "schedules.update",
    "schedules.delete",
    "schedules.list",
    "schedules.inspect",
    "schedules.enable",
    "schedules.disable",
    "schedules.run-due",
    "schedules.install",
    "schedules.uninstall",
    "jobs.start",
    "jobs.work",
    "jobs.list",
    "jobs.inspect",
    "jobs.cancel",
    "jobs.events",
];
pub fn methods() -> Vec<Value> {
    METHODS.iter().map(|m|json!({"method":m,"availability":"available","side_effect":if m.ends_with(".list")||m.ends_with(".inspect")||m.ends_with(".events"){"inspect"}else{"local_state_or_policy_execution"},"background":false,"network":false,"required_access":"current_user","limitations":if m.starts_with("schedules."){vec!["launchd installation is macOS only"]}else{vec![]}})).collect()
}
pub fn schema(method: &str) -> Option<Value> {
    use schemars::schema_for;
    let input = match method {
        "policies.create" => schema_for!(PolicyCreate),
        "policies.update" => schema_for!(PolicyUpdate),
        "policies.run" => schema_for!(PolicyRun),
        "schedules.create" => schema_for!(ScheduleCreate),
        "schedules.update" => schema_for!(ScheduleUpdate),
        "policies.delete" | "schedules.delete" | "schedules.enable" | "schedules.disable" => {
            schema_for!(Versioned)
        }
        "policies.inspect" | "schedules.inspect" | "jobs.inspect" | "jobs.cancel" | "jobs.work" => {
            schema_for!(macctl_core::IdParams)
        }
        "jobs.start" => schema_for!(JobStart),
        "jobs.events" => schema_for!(Events),
        "schedules.install" => schema_for!(Install),
        "policies.list"
        | "schedules.list"
        | "jobs.list"
        | "schedules.run-due"
        | "schedules.uninstall" => schema_for!(macctl_core::Empty),
        _ => return None,
    };
    Some(serde_json::to_value(input).expect("schema serialization"))
}
pub fn handle(
    method: &str,
    params: Value,
    state: &Path,
    runner: &dyn Runner,
) -> Option<Result<Value>> {
    if !METHODS.contains(&method) {
        return None;
    }
    Some(dispatch(method, params, state, runner))
}
fn dispatch(method: &str, params: Value, state: &Path, runner: &dyn Runner) -> Result<Value> {
    let mut s = Store::open(state)?;
    let configuration_edit = matches!(
        method,
        "policies.update"
            | "policies.delete"
            | "schedules.create"
            | "schedules.update"
            | "schedules.delete"
            | "schedules.enable"
            | "schedules.disable"
    );
    if configuration_edit {
        s.db.execute_batch("BEGIN IMMEDIATE")
            .map_err(store::db_error)?;
    }
    let result = match method {
        "policies.create" => {
            let p: PolicyCreate = decode(params)?;
            policy::validate(&p.policy)?;
            let v = record("pol", json!({"policy":p.policy}));
            s.insert("policy", &v)?;
            Ok(v)
        }
        "policies.update" => {
            let p: PolicyUpdate = decode(params)?;
            policy::validate(&p.policy)?;
            let mut v = s.get("policy", &p.id)?;
            v["policy"] = json!(p.policy);
            s.replace("policy", &p.id, p.version, v)
        }
        "policies.run" => {
            let p: PolicyRun = decode(params)?;
            policy::run(&s, &p, runner)
        }
        "schedules.create" => {
            let p: ScheduleCreate = decode(params)?;
            schedules::validate(&s, &p.schedule)?;
            let v = record(
                "sch",
                json!({"next_run_at":schedules::next_due(&p.schedule,timestamp())?,"schedule":p.schedule,"running":null}),
            );
            s.insert("schedule", &v)?;
            Ok(v)
        }
        "schedules.update" => {
            let p: ScheduleUpdate = decode(params)?;
            schedules::validate(&s, &p.schedule)?;
            let mut v = s.get("schedule", &p.id)?;
            if !v["running"].is_null() {
                return Err(ApiError::new("BUSY", "Schedule is running", 5));
            }
            v["next_run_at"] = json!(schedules::next_due(&p.schedule, timestamp())?);
            v["schedule"] = json!(p.schedule);
            s.replace("schedule", &p.id, p.version, v)
        }
        "policies.delete" | "schedules.delete" => {
            let p: Versioned = decode(params)?;
            let kind = if method.starts_with("policies") {
                "policy"
            } else {
                "schedule"
            };
            if kind == "schedule" && !s.get(kind, &p.id)?["running"].is_null() {
                return Err(ApiError::new("BUSY", "Cannot delete a running schedule", 5));
            }
            s.delete(kind, &p.id, p.version)
        }
        "policies.inspect" | "schedules.inspect" => {
            let p: macctl_core::IdParams = decode(params)?;
            s.get(
                if method.starts_with("policies") {
                    "policy"
                } else {
                    "schedule"
                },
                &p.id,
            )
        }
        "policies.list" | "schedules.list" | "jobs.list" => {
            let _: macctl_core::Empty = decode(params)?;
            let kind = match method {
                "policies.list" => "policy",
                "schedules.list" => "schedule",
                _ => "job",
            };
            Ok(json!({"items":s.list(kind)?}))
        }
        "schedules.enable" | "schedules.disable" => {
            let p: Versioned = decode(params)?;
            let mut v = s.get("schedule", &p.id)?;
            v["schedule"]["enabled"] = json!(method.ends_with(".enable"));
            s.replace("schedule", &p.id, p.version, v)
        }
        "schedules.run-due" => {
            let _: macctl_core::Empty = decode(params)?;
            schedules::run_due(&mut s, runner)
        }
        "schedules.install" => {
            let p: Install = decode(params)?;
            require_worker_host(runner)?;
            schedules::install(state, p.interval_seconds, runner.is_offline())
        }
        "schedules.uninstall" => {
            let _: macctl_core::Empty = decode(params)?;
            schedules::uninstall(state)
        }
        "jobs.start" => {
            let p: JobStart = decode(params)?;
            if p.detach {
                require_worker_host(runner)?;
            }
            jobs::start(&mut s, state, p, runner.is_offline())
        }
        "jobs.work" => {
            let p: macctl_core::IdParams = decode(params)?;
            jobs::work(&mut s, &p.id, runner)
        }
        "jobs.inspect" => {
            let p: macctl_core::IdParams = decode(params)?;
            jobs::inspect(&mut s, &p.id)
        }
        "jobs.cancel" => {
            let p: macctl_core::IdParams = decode(params)?;
            jobs::cancel(&mut s, &p.id)
        }
        "jobs.events" => jobs::events(&s, decode(params)?),
        _ => Err(ApiError::unsupported(method)),
    };
    if configuration_edit && result.is_ok() {
        s.db.execute_batch("COMMIT").map_err(store::db_error)?;
    }
    result
}
pub(crate) fn record(prefix: &str, mut data: Value) -> Value {
    data["id"] = json!(macctl_core::new_id(prefix));
    data["version"] = json!(1);
    data["schema_version"] = json!(1);
    data["created_at"] = json!(macctl_core::now());
    data["updated_at"] = json!(macctl_core::now());
    data
}
pub(crate) fn timestamp() -> i64 {
    chrono::Utc::now().timestamp()
}
pub(crate) fn request(method: &str, params: Value) -> Request {
    Request {
        api_version: 1,
        request_id: None,
        method: method.into(),
        params,
    }
}
pub(crate) fn invoke(r: &dyn Runner, m: &str, p: Value) -> Result<(Value, Value)> {
    let v = r.run(request(m, p));
    if let Some(e) = v.error {
        return Err(e);
    }
    if v.status != "ok" {
        let mut error = ApiError::new(
            if v.data["state"] == "cancelled" {
                "CANCELLED"
            } else {
                "INCOMPLETE_RESULT"
            },
            format!("{m} did not complete successfully"),
            3,
        );
        error.details = json!({"method":m,"result":v.data,"meta":v.meta});
        return Err(error);
    }
    Ok((v.data, v.meta))
}

/// Shared by detached workers and launchd; paths remain individual argv values.
pub(crate) fn worker_arguments(
    state: &Path,
    request_file: &Path,
    offline: bool,
) -> Vec<std::ffi::OsString> {
    let mut args = vec!["--state-dir".into(), state.as_os_str().to_owned()];
    if offline {
        args.push("--offline".into());
    }
    args.extend([
        "call".into(),
        "--request".into(),
        request_file.as_os_str().to_owned(),
    ]);
    args
}

fn require_worker_host(runner: &dyn Runner) -> Result<()> {
    if runner.supports_worker_protocol() {
        Ok(())
    } else {
        Err(ApiError::new(
            "WORKER_HOST_REQUIRED",
            "Detached jobs and scheduler installation require a host implementing the macctl CLI worker protocol; embedded hosts may queue with detach:false and run jobs.work themselves",
            7,
        ))
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;
    #[test]
    fn offline_worker_arguments_preserve_context_and_paths() {
        let args = worker_arguments(
            Path::new("/state with spaces"),
            Path::new("/request with spaces"),
            true,
        );
        let expected: Vec<std::ffi::OsString> = [
            "--state-dir",
            "/state with spaces",
            "--offline",
            "call",
            "--request",
            "/request with spaces",
        ]
        .iter()
        .map(Into::into)
        .collect();
        assert_eq!(args, expected);
        assert!(
            !worker_arguments(Path::new("/state"), Path::new("/request"), false)
                .iter()
                .any(|v| v == "--offline")
        );
    }
}
