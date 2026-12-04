use super::*;
use std::sync::Mutex;
static TEST_LOCK: Mutex<()> = Mutex::new(());
struct Backend;
impl ActionBackend for Backend {
    fn validate(&self, _: &ActionSpec) -> Result<()> {
        Ok(())
    }
    fn execute(&self, _: &ActionSpec) -> Result<Value> {
        Err(ApiError::unsupported("fixture external execution"))
    }
    fn reconcile(&self, _: &ActionSpec, _: Option<&Value>) -> Result<Value> {
        Ok(json!({"state":"uncertain"}))
    }
}
fn fixture() -> (tempfile::TempDir, Executor, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    let trash = root.join("trash");
    fs::create_dir(&trash).unwrap();
    let mut executor = Executor::open(&state).unwrap();
    executor.fixture_trash = Some(trash);
    (tmp, executor, root)
}
fn action(path: &Path, kind: &str) -> ActionSpec {
    prepare_file(&Intent {
        kind: kind.into(),
        path: Some(PathValue::from_path(path)),
        destination: None,
        params: json!({"acknowledge_activity_unknown":true}),
    })
    .unwrap()
}
fn apply(ex: &Executor, p: &Value, key: &str) -> Result<Value> {
    ex.apply(json!({"plan_id":p["id"],"accept_digest":p["digest"],"idempotency_key":key,"allow_irreversible":true}),&Backend)
}
#[test]
fn trash_restore_and_collision() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let file = root.join("sample");
    fs::write(&file, b"hello").unwrap();
    let plan = ex.create_plan(vec![action(&file, "files.trash")]).unwrap();
    let op = apply(&ex, &plan, "trash").unwrap();
    assert!(!file.exists());
    assert_eq!(op["bytes_moved_to_trash"], 5);
    assert_eq!(op["bytes_deleted_logical"], 0);
    fs::write(&file, b"collision").unwrap();
    assert_eq!(
        ex.undo_plan(op["id"].as_str().unwrap()).unwrap_err().code,
        "DESTINATION_CONFLICT"
    );
    fs::remove_file(&file).unwrap();
    let undo = ex.undo_plan(op["id"].as_str().unwrap()).unwrap();
    assert_eq!(apply(&ex, &undo, "undo").unwrap()["state"], "completed");
    assert_eq!(fs::read(file).unwrap(), b"hello");
}
#[test]
fn stale_and_symlink_replacement_fail_preflight() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let file = root.join("sample");
    fs::write(&file, b"hello").unwrap();
    let plan = ex.create_plan(vec![action(&file, "files.delete")]).unwrap();
    fs::write(&file, b"changed").unwrap();
    assert_eq!(apply(&ex, &plan, "stale").unwrap_err().code, "PLAN_STALE");
    let plan = ex.create_plan(vec![action(&file, "files.delete")]).unwrap();
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(root.join("missing"), &file).unwrap();
    assert!(apply(&ex, &plan, "symlink").is_err());
    assert!(fs::symlink_metadata(file).unwrap().file_type().is_symlink());
}
#[test]
fn digest_idempotency_and_irreversible_ack() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let file = root.join("sample");
    fs::write(&file, b"hello").unwrap();
    let plan = ex.create_plan(vec![action(&file, "files.delete")]).unwrap();
    let base = json!({"plan_id":plan["id"],"accept_digest":plan["digest"],"idempotency_key":"key"});
    assert_eq!(
        ex.apply(base.clone(), &Backend).unwrap_err().code,
        "IRREVERSIBLE_ACK_REQUIRED"
    );
    let mut wrong = base;
    wrong["accept_digest"] = json!("bad");
    assert_eq!(
        ex.apply(wrong, &Backend).unwrap_err().code,
        "DIGEST_MISMATCH"
    );
    let op = apply(&ex, &plan, "key").unwrap();
    assert_eq!(apply(&ex, &plan, "key").unwrap()["id"], op["id"]);
    assert_eq!(
        apply(&ex, &plan, "other-key").unwrap_err().code,
        "PLAN_ALREADY_APPLIED"
    );
    fs::write(&file, b"new").unwrap();
    let next = ex.create_plan(vec![action(&file, "files.delete")]).unwrap();
    assert_eq!(
        apply(&ex, &next, "key").unwrap_err().code,
        "IDEMPOTENCY_CONFLICT"
    );
    assert!(file.exists());
}
#[test]
fn directory_manifest_rejects_added_entries_then_exact_delete() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let directory = root.join("tree");
    fs::create_dir_all(directory.join("child")).unwrap();
    fs::write(directory.join("child/first"), b"a").unwrap();
    let plan = ex
        .create_plan(vec![action(&directory, "files.delete")])
        .unwrap();
    fs::write(directory.join("new"), b"bb").unwrap();
    assert_eq!(
        apply(&ex, &plan, "stale-directory").unwrap_err().code,
        "PLAN_STALE"
    );
    assert!(directory.join("child/first").exists());
    let plan = ex
        .create_plan(vec![action(&directory, "files.delete")])
        .unwrap();
    let op = apply(&ex, &plan, "exact").unwrap();
    assert_eq!(op["state"], "completed");
    assert_eq!(op["bytes_deleted_logical"], 3);
    assert!(!directory.exists());
}
#[test]
fn whole_plan_preflight_prevents_partial_mutation() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let one = root.join("one");
    let two = root.join("two");
    fs::write(&one, b"1").unwrap();
    fs::write(&two, b"2").unwrap();
    let p = ex
        .create_plan(vec![
            action(&one, "files.delete"),
            action(&two, "files.delete"),
        ])
        .unwrap();
    fs::write(&two, b"changed").unwrap();
    assert!(apply(&ex, &p, "preflight").is_err());
    assert!(one.exists());
}
#[test]
fn uncertainty_never_replays_and_retry_is_new_plan() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let file = root.join("sample");
    fs::write(&file, b"hello").unwrap();
    let p = ex.create_plan(vec![action(&file, "files.trash")]).unwrap();
    let mut plan: Plan = decode(p.clone()).unwrap();
    let a = plan.actions.remove(0);
    let mut op = Operation {
        id: new_id("op"),
        plan_id: plan.id,
        digest: plan.digest,
        idempotency_key: "crash".into(),
        state: "running".into(),
        created_at: now(),
        updated_at: now(),
        actions: vec![Item {
            action: a,
            state: "started".into(),
            receipt: None,
            error: None,
        }],
        bytes_moved_to_trash: 0,
        bytes_deleted_logical: 0,
        bytes_quarantined: 0,
        bytes_restored: 0,
        estimated_reclaimable_bytes: None,
        observed_free_space_delta: None,
        accounting_complete: true,
    };
    ex.db
        .execute(
            "INSERT INTO operations(id,plan_id,key,json)VALUES(?1,?2,?3,?4)",
            params![
                op.id,
                op.plan_id,
                op.idempotency_key,
                serde_json::to_string(&op).unwrap()
            ],
        )
        .unwrap();
    fs::rename(&file, root.join("unknown-trash-location")).unwrap();
    assert_eq!(
        ex.reconcile(&op.id, &Backend).unwrap()["state"],
        "reconciliation_required"
    );
    assert_eq!(
        ex.retry_plan(&op.id, &Backend).unwrap_err().code,
        "RECONCILIATION_REQUIRED"
    );
    assert_eq!(
        apply(&ex, &p, "crash").unwrap()["state"],
        "reconciliation_required"
    );
    fs::rename(root.join("unknown-trash-location"), &file).unwrap();
    op.actions[0].action = action(&file, "files.trash");
    op.actions[0].state = "not_started".into();
    ex.save_operation(&op).unwrap();
    let retry = ex.retry_plan(&op.id, &Backend).unwrap();
    assert_ne!(retry["id"], p["id"]);
    assert_eq!(
        apply(&ex, &retry, "new-retry").unwrap()["state"],
        "completed"
    );
}
#[test]
fn schema_unknown_inputs_and_unsafe_targets() {
    let (_tmp, ex, root) = fixture();
    let file = root.join("sample");
    fs::write(&file, b"hello").unwrap();
    assert!(ex.apply(json!({"plan_id":"p","accept_digest":"d","idempotency_key":"k","allow_irreversble":true}),&Backend).is_err());
    assert!(
        prepare_file(&Intent {
            kind: "files.delete".into(),
            path: Some(PathValue::from_path(Path::new("/"))),
            destination: None,
            params: json!({})
        })
        .is_err()
    );
    std::os::unix::fs::symlink(&root, root.join("alias")).unwrap();
    assert!(
        prepare_file(&Intent {
            kind: "files.delete".into(),
            path: Some(PathValue::from_path(&root.join("alias/sample"))),
            destination: None,
            params: json!({})
        })
        .is_err()
    );
}

#[test]
fn newly_added_children_survive_exact_delete_even_after_preflight() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, _ex, root) = fixture();
    let tree = root.join("tree");
    fs::create_dir(&tree).unwrap();
    fs::write(tree.join("selected"), b"selected").unwrap();
    let selected = action(&tree, "files.delete");
    fs::write(tree.join("new-after-preflight"), b"preserve").unwrap();
    let error = files::delete_exact(&selected).unwrap_err();
    assert_eq!(error.details["holding_directory_preserved"], true);
    let holding = files::holding_path(&selected).unwrap();
    assert_eq!(
        fs::read(holding.join("1/new-after-preflight")).unwrap(),
        b"preserve"
    );
}

#[test]
fn guard_validation_repeats_and_retry_checks_completed_prerequisites() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Guard(AtomicUsize);
    impl ActionBackend for Guard {
        fn validate(&self, _: &ActionSpec) -> Result<()> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 1 {
                Err(ApiError::new("ACTIVE", "Fixture became active", 6))
            } else {
                Ok(())
            }
        }
        fn execute(&self, _: &ActionSpec) -> Result<Value> {
            unreachable!()
        }
        fn reconcile(&self, _: &ActionSpec, _: Option<&Value>) -> Result<Value> {
            unreachable!()
        }
    }
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let one = root.join("one");
    let two = root.join("two");
    fs::write(&one, b"one").unwrap();
    fs::write(&two, b"two").unwrap();
    let mut guarded = action(&two, "files.delete");
    guarded.params["provider_guard"] = json!({"process_names":["fixture"]});
    let plan = ex
        .create_plan(vec![action(&one, "files.trash"), guarded])
        .unwrap();
    let guard = Guard(AtomicUsize::new(0));
    let op = ex.apply(json!({"plan_id":plan["id"],"accept_digest":plan["digest"],"idempotency_key":"guard","allow_irreversible":true}), &guard).unwrap();
    assert_eq!(op["state"], "partial");
    assert_eq!(op["actions"][0]["state"], "completed");
    assert_eq!(op["actions"][1]["state"], "failed_precondition");
    assert_eq!(guard.0.load(Ordering::SeqCst), 2);
    let retry = ex.retry_plan(op["id"].as_str().unwrap(), &Backend).unwrap();
    assert_eq!(retry["actions"].as_array().unwrap().len(), 1);
    assert_eq!(retry["prerequisites"].as_array().unwrap().len(), 1);
    let destination: PathValue =
        decode(op["actions"][0]["receipt"]["destination"].clone()).unwrap();
    fs::rename(destination.to_path().unwrap(), &one).unwrap();
    assert_eq!(
        apply(&ex, &retry, "retry").unwrap_err().code,
        "PREREQUISITE_CHANGED"
    );
    assert_eq!(fs::read(two).unwrap(), b"two");
}

#[test]
fn cancellation_and_shared_lock_across_stores() {
    struct Cancel;
    impl ActionBackend for Cancel {
        fn validate(&self, _: &ActionSpec) -> Result<()> {
            Ok(())
        }
        fn execute(&self, _: &ActionSpec) -> Result<Value> {
            unreachable!()
        }
        fn reconcile(&self, _: &ActionSpec, _: Option<&Value>) -> Result<Value> {
            unreachable!()
        }
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let file = root.join("file");
    fs::write(&file, b"unchanged").unwrap();
    let plan = ex.create_plan(vec![action(&file, "files.delete")]).unwrap();
    let user_lock = UserLock::acquire().unwrap();
    let other = Executor::open(&root.join("other-state")).unwrap();
    let other_plan = other
        .create_plan(vec![action(&file, "files.delete")])
        .unwrap();
    assert_eq!(
        apply(&other, &other_plan, "busy").unwrap_err().code,
        "EXECUTOR_BUSY"
    );
    drop(user_lock);
    let op=ex.apply(json!({"plan_id":plan["id"],"accept_digest":plan["digest"],"idempotency_key":"cancel","allow_irreversible":true}),&Cancel).unwrap();
    assert_eq!(op["state"], "cancelled");
    assert_eq!(op["actions"][0]["state"], "not_started");
    assert_eq!(fs::read(file).unwrap(), b"unchanged");
}

#[test]
fn keeper_selection_and_hardlink_deletion_rejected() {
    let (_tmp, ex, root) = fixture();
    let one = root.join("one");
    let keeper = root.join("keeper");
    fs::write(&one, b"same").unwrap();
    fs::write(&keeper, b"same").unwrap();
    let mut guarded = action(&one, "files.trash");
    guarded.params["provider_guard"] = json!({"keeper":PathValue::from_path(&keeper)});
    assert!(
        ex.create_plan(vec![guarded, action(&keeper, "files.trash")])
            .is_err()
    );
    fs::hard_link(&one, root.join("linked")).unwrap();
    assert!(
        prepare_file(&Intent {
            kind: "files.delete".into(),
            path: Some(PathValue::from_path(&one)),
            destination: None,
            params: json!({})
        })
        .is_err()
    );
}

#[test]
fn managed_pagination_and_native_inventory_are_distinct() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    for n in 0..3 {
        let file = root.join(format!("file-{n}"));
        fs::write(&file, b"x").unwrap();
        let p = ex.create_plan(vec![action(&file, "files.trash")]).unwrap();
        apply(&ex, &p, &format!("key-{n}")).unwrap();
    }
    let first = ex.list("entries", json!({"limit":2})).unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 2);
    assert_eq!(first["native_trash_inventory"]["status"], "partial");
    let second = ex
        .list("entries", json!({"limit":2,"cursor":first["next_cursor"]}))
        .unwrap();
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    assert_eq!(
        ex.list("operations", json!({"cursor":first["next_cursor"]}))
            .unwrap_err()
            .code,
        "INVALID_INPUT"
    );
    fs::write(
        ex.fixture_trash.as_ref().unwrap().join("unmanaged"),
        b"native",
    )
    .unwrap();
    let inventory = ex.native_inventory(1000);
    let native_id = inventory["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["managed"] == false)
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let native = ex.inspect_entry(native_id).unwrap();
    assert_eq!(native["original_path"], Value::Null);
    let purge = ex.trash_plan(json!({"ids":[native_id]}), true).unwrap();
    assert_eq!(purge["actions"][0]["kind"], "trash.purge");
}

#[test]
fn missing_target_is_stale() {
    let (_tmp, ex, root) = fixture();
    let file = root.join("gone");
    fs::write(&file, b"x").unwrap();
    let plan = ex.create_plan(vec![action(&file, "files.delete")]).unwrap();
    fs::remove_file(file).unwrap();
    let error = ex
        .validate_plan(plan["id"].as_str().unwrap(), &Backend)
        .unwrap_err();
    assert_eq!(error.code, "PLAN_STALE");
    assert_eq!(error.exit_code, 5);
}

#[test]
fn private_quarantine_removes_execute_permissions_and_undo_restores() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let file = root.join("benign-fixture");
    fs::write(&file, b"benign data, never execute").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    let destination = ex.quarantine_destination().unwrap();
    let intent = Intent {
        kind: "files.quarantine".into(),
        path: Some(PathValue::from_path(&file)),
        destination: Some(PathValue::from_path(&destination)),
        params: json!({"scanner_evidence":{"fixture":true}}),
    };
    let plan = ex
        .create_plan(vec![prepare_file(&intent).unwrap()])
        .unwrap();
    let op = apply(&ex, &plan, "quarantine").unwrap();
    assert_eq!(op["state"], "completed");
    assert_eq!(fs::metadata(&destination).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(destination.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );
    let undo = ex.undo_plan(op["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        apply(&ex, &undo, "restore-quarantine").unwrap()["state"],
        "completed"
    );
    assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o755);
    assert_eq!(fs::read(file).unwrap(), b"benign data, never execute");
}

#[test]
fn retry_of_retry_preserves_inherited_prerequisites() {
    struct Cancel;
    impl ActionBackend for Cancel {
        fn validate(&self, _: &ActionSpec) -> Result<()> {
            Ok(())
        }
        fn execute(&self, _: &ActionSpec) -> Result<Value> {
            unreachable!()
        }
        fn reconcile(&self, _: &ActionSpec, _: Option<&Value>) -> Result<Value> {
            unreachable!()
        }
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let first = root.join("first");
    let second = root.join("second");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let initial = ex.create_plan(vec![action(&first, "files.trash")]).unwrap();
    let first_op = apply(&ex, &initial, "first-op").unwrap();
    let prior = Prerequisite {
        action: decode(first_op["actions"][0]["action"].clone()).unwrap(),
        receipt: first_op["actions"][0]["receipt"].clone(),
    };
    let retry1 = ex
        .create_with_prerequisites(vec![action(&second, "files.delete")], vec![prior])
        .unwrap();
    let cancelled=ex.apply(json!({"plan_id":retry1["id"],"accept_digest":retry1["digest"],"idempotency_key":"cancel-retry","allow_irreversible":true}),&Cancel).unwrap();
    let destination: PathValue =
        decode(first_op["actions"][0]["receipt"]["destination"].clone()).unwrap();
    fs::rename(destination.to_path().unwrap(), &first).unwrap();
    let retry2 = ex
        .retry_plan(cancelled["id"].as_str().unwrap(), &Backend)
        .unwrap();
    assert_eq!(retry2["prerequisites"].as_array().unwrap().len(), 1);
    assert_eq!(
        apply(&ex, &retry2, "retry2").unwrap_err().code,
        "PREREQUISITE_CHANGED"
    );
    assert!(second.exists());
}

#[test]
fn action_events_follow_durable_execution_order() {
    struct Events(Mutex<Vec<Value>>);
    impl ActionBackend for Events {
        fn validate(&self, _: &ActionSpec) -> Result<()> {
            Ok(())
        }
        fn execute(&self, _: &ActionSpec) -> Result<Value> {
            unreachable!()
        }
        fn reconcile(&self, _: &ActionSpec, _: Option<&Value>) -> Result<Value> {
            unreachable!()
        }
        fn on_event(&self, event: &Value) {
            self.0.lock().unwrap().push(event.clone());
        }
    }
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let file = root.join("event-fixture");
    fs::write(&file, b"x").unwrap();
    let plan = ex.create_plan(vec![action(&file, "files.delete")]).unwrap();
    let backend = Events(Mutex::new(vec![]));
    let op=ex.apply(json!({"plan_id":plan["id"],"accept_digest":plan["digest"],"idempotency_key":"events","allow_irreversible":true}),&backend).unwrap();
    let events = backend.0.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["type"], "action.started");
    assert_eq!(events[1]["type"], "action.finished");
    assert_eq!(events[1]["state"], "completed");
    assert_eq!(events[0]["operation_id"], op["id"]);
    assert_eq!(events[0]["action_id"], events[1]["action_id"]);
}

#[test]
fn unreadable_trash_fails_whole_plan_before_any_mutation_or_operation() {
    if unsafe { libc::geteuid() } == 0 {
        return; // Root bypasses this POSIX permission fixture.
    }
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let first = root.join("must-not-delete");
    let source = root.join("must-not-trash");
    fs::write(&first, b"keep first").unwrap();
    fs::write(&source, b"keep source").unwrap();
    let before = files::snapshot(&source).unwrap();
    let trash = ex.fixture_trash.as_ref().unwrap();
    fs::set_permissions(trash, fs::Permissions::from_mode(0o000)).unwrap();
    let plan = ex
        .create_plan(vec![
            action(&first, "files.delete"),
            action(&source, "files.trash"),
        ])
        .unwrap();
    let validation = ex.validate_plan(plan["id"].as_str().unwrap(), &Backend);
    let execution = apply(&ex, &plan, "unreadable-trash");
    fs::set_permissions(trash, fs::Permissions::from_mode(0o700)).unwrap();
    let validation = validation.unwrap();
    assert_eq!(validation["valid"], true);
    assert_eq!(validation["execution_access"], "checked_during_apply");
    assert_eq!(execution.unwrap_err().code, "ACCESS_DENIED");
    assert_eq!(files::snapshot(&source).unwrap(), before);
    assert_eq!(fs::read(first).unwrap(), b"keep first");
    let operations: i64 = ex
        .db
        .query_row("SELECT COUNT(*) FROM operations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(operations, 0);
    assert_eq!(fs::read_dir(trash).unwrap().count(), 0);
}

#[test]
fn trash_access_is_rechecked_before_action_started() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    struct AccessRevoked(PathBuf);
    impl ActionBackend for AccessRevoked {
        fn validate(&self, _: &ActionSpec) -> Result<()> {
            Ok(())
        }
        fn execute(&self, _: &ActionSpec) -> Result<Value> {
            unreachable!()
        }
        fn reconcile(&self, _: &ActionSpec, _: Option<&Value>) -> Result<Value> {
            unreachable!()
        }
        fn is_cancelled(&self) -> bool {
            // Simulate an access change after whole-plan preflight, before the
            // immediate action validation. Only this disposable fixture changes.
            fs::set_permissions(&self.0, fs::Permissions::from_mode(0o000)).unwrap();
            false
        }
    }
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let source = root.join("must-remain");
    fs::write(&source, b"unchanged").unwrap();
    let plan = ex
        .create_plan(vec![action(&source, "files.trash")])
        .unwrap();
    let trash = ex.fixture_trash.as_ref().unwrap();
    let outcome = ex.apply(json!({"plan_id":plan["id"],"accept_digest":plan["digest"],"idempotency_key":"revoked-trash"}), &AccessRevoked(trash.clone()));
    fs::set_permissions(trash, fs::Permissions::from_mode(0o700)).unwrap();
    let operation = outcome.unwrap();
    assert_eq!(operation["state"], "partial");
    assert_eq!(operation["actions"][0]["state"], "failed_precondition");
    assert_eq!(operation["actions"][0]["error"]["code"], "ACCESS_DENIED");
    assert!(operation["actions"][0]["receipt"].is_null());
    assert_eq!(fs::read(source).unwrap(), b"unchanged");
    assert_eq!(fs::read_dir(trash).unwrap().count(), 0);
}

#[test]
fn absent_trash_is_not_created_and_source_is_not_moved() {
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, ex, root) = fixture();
    let source = root.join("keep");
    fs::write(&source, b"unchanged").unwrap();
    let plan = ex
        .create_plan(vec![action(&source, "files.trash")])
        .unwrap();
    let trash = ex.fixture_trash.as_ref().unwrap();
    fs::remove_dir(trash).unwrap();
    assert!(apply(&ex, &plan, "missing-trash").is_err());
    assert!(!trash.exists());
    assert_eq!(fs::read(source).unwrap(), b"unchanged");
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Bounded host check for native Trash/TCC denial; never moves the disposable fixture"]
fn native_trash_denial_preflight_keeps_new_host_fixture_unchanged() {
    struct CancelBeforeMutation;
    impl ActionBackend for CancelBeforeMutation {
        fn validate(&self, _: &ActionSpec) -> Result<()> {
            Ok(())
        }
        fn execute(&self, _: &ActionSpec) -> Result<Value> {
            unreachable!()
        }
        fn reconcile(&self, _: &ActionSpec, _: Option<&Value>) -> Result<Value> {
            unreachable!()
        }
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    let _lock = TEST_LOCK.lock().unwrap();
    let (_tmp, mut ex, root) = fixture();
    ex.fixture_trash = None;
    let source = root.join("new-disposable-native-trash-preflight-fixture");
    fs::write(&source, b"new disposable fixture; must not move").unwrap();
    let before = files::snapshot(&source).unwrap();
    match files::native_trash_preflight(&source) {
        Ok(()) => {
            eprintln!(
                "Native Trash is readable; denial-specific host check is not applicable. No mutation attempted."
            );
            return;
        }
        Err(error) => assert_eq!(
            error.code, "ACCESS_DENIED",
            "Expected the host access-denial case"
        ),
    }
    let plan = ex
        .create_plan(vec![action(&source, "files.trash")])
        .unwrap();
    assert_eq!(
        ex.validate_plan(plan["id"].as_str().unwrap(), &Backend)
            .unwrap()["valid"],
        true
    );
    // Even if host permissions change or preflight regresses, cancellation stops
    // the test before native mutation. Under denial it must fail earlier still.
    let outcome = ex.apply(json!({"plan_id":plan["id"],"accept_digest":plan["digest"],"idempotency_key":"native-denial-host"}), &CancelBeforeMutation);
    assert_eq!(outcome.unwrap_err().code, "ACCESS_DENIED");
    assert_eq!(files::snapshot(&source).unwrap(), before);
    assert_eq!(
        fs::read(source).unwrap(),
        b"new disposable fixture; must not move"
    );
    let operations: i64 = ex
        .db
        .query_row("SELECT COUNT(*) FROM operations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(operations, 0);
}
