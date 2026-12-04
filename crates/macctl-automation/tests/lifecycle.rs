use macctl_automation::{Runner, handle};
use macctl_core::{Request, Response};
use serde_json::{Value, json};
use std::{cell::RefCell, path::Path};
#[derive(Default)]
struct Fake {
    calls: RefCell<Vec<String>>,
}
impl Runner for Fake {
    fn run(&self, r: Request) -> Response {
        self.calls.borrow_mut().push(r.method);
        Response::success(json!({"done":true}))
    }
}
fn call(root: &Path, r: &dyn Runner, m: &str, p: Value) -> macctl_core::Result<Value> {
    handle(m, p, root, r).expect("implemented")
}
fn policy(root: &Path) -> Value {
    json!({"name":"bounded","roots":[root.canonicalize().unwrap().to_str().unwrap()],"categories":["cache"],"action_kinds":["files.trash"],"max_items":2,"max_bytes":100,"allowed_risks":["low"],"allow_irreversible":false})
}
#[test]
fn policy_versions_are_persistent_and_stale_edits_fail() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let p = call(
        d.path(),
        &r,
        "policies.create",
        json!({"policy":policy(d.path())}),
    )
    .unwrap();
    assert_eq!(p["version"], 1);
    let id = p["id"].clone();
    let p = call(
        d.path(),
        &r,
        "policies.update",
        json!({"id":id,"version":1,"policy":policy(d.path())}),
    )
    .unwrap();
    assert_eq!(p["version"], 2);
    assert_eq!(
        call(
            d.path(),
            &r,
            "policies.delete",
            json!({"id":id,"version":1})
        )
        .unwrap_err()
        .code,
        "VERSION_CONFLICT"
    );
    assert_eq!(
        call(d.path(), &r, "policies.inspect", json!({"id":id})).unwrap()["version"],
        2
    );
}
#[test]
fn queued_cancellation_is_durable_and_events_replay() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let j=call(d.path(),&r,"jobs.start",json!({"request":{"api_version":1,"method":"scan","params":{"root":"/tmp"}},"detach":false})).unwrap();
    let id = j["id"].clone();
    call(d.path(), &r, "jobs.cancel", json!({"id":id})).unwrap();
    let j = call(d.path(), &r, "jobs.work", json!({"id":id})).unwrap();
    assert_eq!(j["status"], "cancelled");
    assert!(r.calls.borrow().is_empty());
    let events = call(d.path(), &r, "jobs.events", json!({"id":id,"after":1})).unwrap();
    assert_eq!(events["items"][0]["seq"], 2);
}
#[test]
fn worker_executes_once_and_persists_result() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let j = call(
        d.path(),
        &r,
        "jobs.start",
        json!({"request":{"api_version":1,"method":"scan","params":{}},"detach":false}),
    )
    .unwrap();
    let id = j["id"].clone();
    let result = call(d.path(), &r, "jobs.work", json!({"id":id})).unwrap();
    assert_eq!(result["status"], "succeeded");
    assert_eq!(result["result"]["data"]["done"], true);
    call(d.path(), &r, "jobs.work", json!({"id":id})).unwrap();
    assert_eq!(r.calls.borrow().len(), 1);
}
#[test]
fn completed_storage_job_keeps_partial_coverage_in_its_result() {
    struct PartialTree;
    impl Runner for PartialTree {
        fn run(&self, _: Request) -> Response {
            let mut r = Response::success(
                json!({"coverage":"partial", "traversal_finished":true, "error_count":1}),
            );
            r.status = "partial".into();
            r
        }
    }
    let d = tempfile::tempdir().unwrap();
    let j=call(d.path(), &PartialTree,"jobs.start",json!({"request":{"api_version":1,"method":"storage.tree","params":{"path":"/tmp", "mode":"full"}},"detach":false})).unwrap();
    let r = call(d.path(), &PartialTree, "jobs.work", json!({"id": j["id"]})).unwrap();
    assert_eq!(r["status"], "succeeded");
    assert_eq!(r["result"]["status"], "partial");
    assert_eq!(r["result"]["data"]["error_count"], 1);
}
#[test]
fn unrestricted_policy_and_zero_interval_are_rejected() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let mut p = policy(d.path());
    p["roots"] = json!(["/"]);
    assert!(call(d.path(), &r, "policies.create", json!({"policy":p})).is_err());
    assert!(
        call(
            d.path(),
            &r,
            "schedules.create",
            json!({"schedule":{"name":"bad","policy_id":"p","interval_seconds":0}})
        )
        .is_err()
    );
}
struct PolicyFake {
    calls: RefCell<Vec<Request>>,
    root: String,
}
impl Runner for PolicyFake {
    fn run(&self, r: Request) -> Response {
        let data = match r.method.as_str() {
            "scan" => json!({"id":"s_fixture","complete":true}),
            "candidates.list" => json!({"items":[
 {"id":"good","path":{"display":format!("{}/good",self.root),"bytes_base64":null},"category":"cache","logical_bytes":40,"risk":"low","automatic_eligible":true,"in_use":"no","supported_actions":["files.trash"]},
 {"id":"outside","path":{"display":"/etc/outside"},"category":"cache","logical_bytes":1,"risk":"low","automatic_eligible":true,"in_use":"no","supported_actions":["files.trash"]},
 {"id":"big","path":{"display":format!("{}/big",self.root)},"category":"cache","logical_bytes":200,"risk":"low","automatic_eligible":true,"in_use":"no","supported_actions":["files.trash"]}]}),
            "plan.create" => {
                json!({"id":"p_fixture","digest":"sha256:fixture","actions":[{"kind":"files.trash","estimated_bytes":40,"irreversible":false,"params":{"path":{"display":format!("{}/good",self.root)}}}]})
            }
            "plan.apply" => json!({"id":"op_fixture","status":"succeeded"}),
            _ => panic!("unexpected {}", r.method),
        };
        self.calls.borrow_mut().push(r);
        Response::success(data)
    }
}
#[test]
fn policy_filters_scope_and_budget_before_plan_apply() {
    let d = tempfile::tempdir().unwrap();
    let r = PolicyFake {
        calls: RefCell::new(vec![]),
        root: d.path().canonicalize().unwrap().to_str().unwrap().into(),
    };
    let p = call(
        d.path(),
        &r,
        "policies.create",
        json!({"policy":policy(d.path())}),
    )
    .unwrap();
    let result = call(d.path(), &r, "policies.run", json!({"id":p["id"]})).unwrap();
    assert_eq!(result["runs"][0]["operation_id"], "op_fixture");
    let calls = r.calls.borrow();
    let create = calls.iter().find(|c| c.method == "plan.create").unwrap();
    assert_eq!(create.params["candidate_ids"], json!(["good"]));
    let apply = calls.iter().find(|c| c.method == "plan.apply").unwrap();
    assert_eq!(apply.params["plan_id"], "p_fixture");
}
#[test]
fn schedule_skips_not_due_occurrences() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let p = call(
        d.path(),
        &r,
        "policies.create",
        json!({"policy":policy(d.path())}),
    )
    .unwrap();
    call(d.path(),&r,"schedules.create",json!({"schedule":{"name":"hourly","policy_id":p["id"],"policy_version":1,"interval_seconds":3600}})).unwrap();
    let result = call(d.path(), &r, "schedules.run-due", json!({})).unwrap();
    assert_eq!(result["runs"], json!([]));
    assert!(r.calls.borrow().is_empty());
}

fn rewrite_record(state: &Path, id: &str, edit: impl FnOnce(&mut Value)) {
    let db = rusqlite::Connection::open(state.join("automation/state.sqlite3")).unwrap();
    let text: String = db
        .query_row("SELECT body FROM records WHERE id=?", [id], |r| r.get(0))
        .unwrap();
    let mut value: Value = serde_json::from_str(&text).unwrap();
    edit(&mut value);
    db.execute(
        "UPDATE records SET body=? WHERE id=?",
        rusqlite::params![value.to_string(), id],
    )
    .unwrap();
}
#[test]
fn unknown_store_schema_is_rejected_without_downgrade() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    call(d.path(), &r, "jobs.list", json!({})).unwrap();
    let db = rusqlite::Connection::open(d.path().join("automation/state.sqlite3")).unwrap();
    db.execute_batch("PRAGMA user_version=99").unwrap();
    assert_eq!(
        call(d.path(), &r, "jobs.list", json!({})).unwrap_err().code,
        "UNSUPPORTED_STORE_VERSION"
    );
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 99);
}
#[test]
fn interrupted_worker_is_not_replayed() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let job = call(
        d.path(),
        &r,
        "jobs.start",
        json!({"request":{"api_version":1,"method":"scan"},"detach":false}),
    )
    .unwrap();
    let id = job["id"].as_str().unwrap();
    rewrite_record(d.path(), id, |j| {
        j["status"] = json!("running");
        j["worker_pid"] = json!(2147483647);
    });
    assert_eq!(
        call(d.path(), &r, "jobs.inspect", json!({"id":id})).unwrap()["status"],
        "interrupted"
    );
    assert_eq!(
        call(d.path(), &r, "jobs.work", json!({"id":id})).unwrap()["status"],
        "interrupted"
    );
    assert!(r.calls.borrow().is_empty());
}
struct CancelDuring {
    state: std::path::PathBuf,
    id: String,
}
impl Runner for CancelDuring {
    fn run(&self, _: Request) -> Response {
        panic!("worker must use cancellable dispatch")
    }
    fn run_cancellable(&self, _: Request, marker: &Path) -> Response {
        let r = Fake::default();
        assert_eq!(
            call(&self.state, &r, "jobs.work", json!({"id":self.id}))
                .unwrap_err()
                .code,
            "JOB_BUSY"
        );
        assert_eq!(
            call(&self.state, &r, "jobs.cancel", json!({"id":self.id})).unwrap()["status"],
            "running"
        );
        assert!(marker.exists());
        Response::failure(macctl_core::ApiError::new("CANCELLED", "boundary", 3))
    }
}
#[test]
fn running_cancel_reaches_runner_and_duplicate_worker_is_excluded() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let job = call(
        d.path(),
        &r,
        "jobs.start",
        json!({"request":{"api_version":1,"method":"scan"},"detach":false}),
    )
    .unwrap();
    let id = job["id"].as_str().unwrap();
    let runner = CancelDuring {
        state: d.path().into(),
        id: id.into(),
    };
    let result = call(d.path(), &runner, "jobs.work", json!({"id":id})).unwrap();
    assert_eq!(result["status"], "cancelled");
    assert_eq!(result["cancel_requested"], true);
}
#[test]
fn missed_schedule_ticks_coalesce_and_active_runs_exclude_overlap() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let p = call(
        d.path(),
        &r,
        "policies.create",
        json!({"policy":policy(d.path())}),
    )
    .unwrap();
    let schedule=call(d.path(),&r,"schedules.create",json!({"schedule":{"name":"minute","policy_id":p["id"],"policy_version":1,"interval_seconds":60}})).unwrap();
    let id = schedule["id"].as_str().unwrap();
    rewrite_record(d.path(), id, |v| v["next_run_at"] = json!(0));
    let result = call(d.path(), &r, "schedules.run-due", json!({})).unwrap();
    assert_eq!(result["runs"].as_array().unwrap().len(), 1);
    assert_eq!(
        call(d.path(), &r, "schedules.run-due", json!({})).unwrap()["runs"],
        json!([])
    );
    assert_eq!(*r.calls.borrow(), vec!["policies.run"]);
    rewrite_record(d.path(), id, |v| {
        v["next_run_at"] = json!(0);
        v["running"] = json!({"id":"occ","pid":std::process::id()});
    });
    use std::os::fd::AsRawFd;
    let ownership = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(d.path().join("automation/workers").join(id))
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(ownership.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );

    assert_eq!(
        call(d.path(), &r, "schedules.run-due", json!({})).unwrap()["skipped"][0]["reason"],
        "overlap"
    );
    assert_eq!(r.calls.borrow().len(), 1);
}
struct BadPlan {
    inner: PolicyFake,
}
impl Runner for BadPlan {
    fn run(&self, r: Request) -> Response {
        let plan = r.method == "plan.create";
        let mut response = self.inner.run(r);
        if plan {
            response.data["actions"][0]["params"]["path"] = json!({"display":"/outside"});
        }
        response
    }
}
#[test]
fn policy_rechecks_frozen_scope_before_acceptance() {
    let d = tempfile::tempdir().unwrap();
    let r = BadPlan {
        inner: PolicyFake {
            calls: RefCell::new(vec![]),
            root: d.path().canonicalize().unwrap().to_str().unwrap().into(),
        },
    };
    let p = call(
        d.path(),
        &r,
        "policies.create",
        json!({"policy":policy(d.path())}),
    )
    .unwrap();
    assert_eq!(
        call(d.path(), &r, "policies.run", json!({"id":p["id"]}))
            .unwrap_err()
            .code,
        "POLICY_VIOLATION"
    );
    assert!(
        !r.inner
            .calls
            .borrow()
            .iter()
            .any(|c| c.method == "plan.apply")
    );
}
#[test]
fn automation_state_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    call(d.path(), &r, "jobs.list", json!({})).unwrap();
    for (path, mode) in [
        ("automation", 0o700),
        ("automation/requests", 0o700),
        ("automation/cancel", 0o700),
        ("automation/state.sqlite3", 0o600),
    ] {
        assert_eq!(
            std::fs::metadata(d.path().join(path))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            mode
        );
    }
}
struct CancelledOperation;
impl Runner for CancelledOperation {
    fn run(&self, _: Request) -> Response {
        let mut r = Response::success(json!({"id":"op_partial","state":"cancelled"}));
        r.status = "partial".into();
        r
    }
}
#[test]
fn cancelled_partial_operation_has_cancelled_job_state_and_retains_operation_id() {
    let d = tempfile::tempdir().unwrap();
    let r = CancelledOperation;
    let job = call(
        d.path(),
        &r,
        "jobs.start",
        json!({"request":{"api_version":1,"method":"plan.apply"},"detach":false}),
    )
    .unwrap();
    let j = call(d.path(), &r, "jobs.work", json!({"id":job["id"]})).unwrap();
    assert_eq!(j["status"], "cancelled");
    assert_eq!(j["result"]["data"]["id"], "op_partial");
}
#[test]
fn worker_liveness_does_not_trust_reused_process_ids() {
    let d = tempfile::tempdir().unwrap();
    let r = Fake::default();
    let job = call(
        d.path(),
        &r,
        "jobs.start",
        json!({"request":{"api_version":1,"method":"scan"},"detach":false}),
    )
    .unwrap();
    let id = job["id"].as_str().unwrap();
    rewrite_record(d.path(), id, |j| {
        j["status"] = json!("running");
        j["worker_pid"] = json!(std::process::id());
    });
    assert_eq!(
        call(d.path(), &r, "jobs.inspect", json!({"id":id})).unwrap()["status"],
        "interrupted"
    );
}

struct OfflineRunner(bool);
impl Runner for OfflineRunner {
    fn is_offline(&self) -> bool {
        self.0
    }
    fn run(&self, _: Request) -> Response {
        Response::success(json!({"offline":self.0}))
    }
    fn run_job(&self, _: Request, _: &Path, offline: bool) -> Response {
        Response::success(json!({"offline":offline}))
    }
}
#[test]
fn queued_job_freezes_offline_context_even_when_worker_is_online() {
    let d = tempfile::tempdir().unwrap();
    let job = call(
        d.path(),
        &OfflineRunner(true),
        "jobs.start",
        json!({"request":{"api_version":1,"method":"updates.check"},"detach":false}),
    )
    .unwrap();
    assert_eq!(job["offline"], true);
    let result = call(
        d.path(),
        &OfflineRunner(false),
        "jobs.work",
        json!({"id":job["id"]}),
    )
    .unwrap();
    assert_eq!(result["result"]["data"]["offline"], true);
}
#[test]
fn offline_worker_can_strengthen_queued_online_job_restriction() {
    let d = tempfile::tempdir().unwrap();
    let job = call(
        d.path(),
        &OfflineRunner(false),
        "jobs.start",
        json!({"request":{"api_version":1,"method":"updates.check"},"detach":false}),
    )
    .unwrap();
    let result = call(
        d.path(),
        &OfflineRunner(true),
        "jobs.work",
        json!({"id":job["id"]}),
    )
    .unwrap();
    assert_eq!(result["result"]["data"]["offline"], true);
}
struct LaterRootFailure {
    roots: Vec<String>,
    scans: std::cell::Cell<usize>,
    fail_at: &'static str,
}
impl Runner for LaterRootFailure {
    fn run(&self, r: Request) -> Response {
        if r.method == "scan" {
            self.scans.set(self.scans.get() + 1);
        }
        let index = self.scans.get() - 1;
        if index == 1 && r.method == "plan.apply" && self.fail_at == "partial.apply" {
            let mut response = Response::success(json!({"id":"op_partial","state":"partial"}));
            response.status = "partial".into();
            return response;
        }
        if index == 1 && r.method == self.fail_at {
            return Response::failure(macctl_core::ApiError::new(
                "FIXTURE_FAILED",
                "second root failure",
                5,
            ));
        }
        let fake = PolicyFake {
            calls: RefCell::new(vec![]),
            root: self.roots[index].clone(),
        };
        let is_plan = r.method == "plan.create";
        let mut response = fake.run(r);
        if index == 1 && is_plan && self.fail_at == "verify" {
            response.data["actions"][0]["params"]["path"] = json!({"display":"/outside"});
        }
        response
    }
}
#[test]
fn every_later_root_failure_preserves_completed_mutation_ids() {
    for stage in [
        "scan",
        "candidates.list",
        "plan.create",
        "verify",
        "plan.apply",
        "partial.apply",
    ] {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("one");
        let b = d.path().join("two");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let roots: Vec<String> = [a, b]
            .iter()
            .map(|p| p.canonicalize().unwrap().to_str().unwrap().into())
            .collect();
        let r = LaterRootFailure {
            roots: roots.clone(),
            scans: std::cell::Cell::new(0),
            fail_at: stage,
        };
        let mut spec = policy(d.path());
        spec["roots"] = json!(roots);
        let p = call(d.path(), &r, "policies.create", json!({"policy":spec})).unwrap();
        let error = call(d.path(), &r, "policies.run", json!({"id":p["id"]})).unwrap_err();
        assert_eq!(
            error.details["completed_runs"][0]["operation_id"], "op_fixture",
            "{stage}: {error}"
        );
        assert_eq!(error.details["completed_runs"][0]["plan_id"], "p_fixture");
        assert_eq!(error.details["partial"], true);
        assert_eq!(error.details["current_root"]["root"], roots[1]);
        if stage == "verify" {
            assert_eq!(error.details["plan_id"], "p_fixture");
        }
        if stage == "partial.apply" {
            assert_eq!(error.details["operation_id"], "op_partial");
        }
    }
}

#[test]
fn unsupported_runner_offline_restoration_fails_before_execution() {
    let d = tempfile::tempdir().unwrap();
    let job = call(
        d.path(),
        &OfflineRunner(true),
        "jobs.start",
        json!({"request":{"api_version":1,"method":"updates.check"},"detach":false}),
    )
    .unwrap();
    let worker = Fake::default();
    let result = call(d.path(), &worker, "jobs.work", json!({"id":job["id"]})).unwrap();
    assert_eq!(result["status"], "failed");
    assert_eq!(
        result["result"]["error"]["code"],
        "EXECUTION_CONTEXT_UNSUPPORTED"
    );
    assert!(worker.calls.borrow().is_empty());
}

#[test]
fn embedding_host_cannot_detach_or_install_a_worker_without_protocol_support() {
    let d = tempfile::tempdir().unwrap();
    let runner = Fake::default();
    let error = call(
        d.path(),
        &runner,
        "jobs.start",
        json!({"request":{"api_version":1,"method":"scan"}}),
    )
    .unwrap_err();
    assert_eq!(error.code, "WORKER_HOST_REQUIRED");
    assert_eq!(
        call(d.path(), &runner, "jobs.list", json!({})).unwrap()["items"],
        json!([])
    );
    assert_eq!(
        call(d.path(), &runner, "schedules.install", json!({}))
            .unwrap_err()
            .code,
        "WORKER_HOST_REQUIRED"
    );
}
