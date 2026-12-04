use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};
use tempfile::TempDir;
struct App {
    temp: TempDir,
}
impl App {
    fn new() -> Self {
        Self {
            temp: tempfile::tempdir().unwrap(),
        }
    }
    fn state(&self) -> std::path::PathBuf {
        self.temp.path().join("state")
    }
    fn call(&self, method: &str, params: Value) -> (i32, Value) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_macctl"))
            .args([
                "--state-dir",
                self.state().to_str().unwrap(),
                "call",
                "--request",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(
                json!({"api_version":1,"method":method,"params":params})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
        let result = child.wait_with_output().unwrap();
        (
            result.status.code().unwrap(),
            serde_json::from_slice(&result.stdout).unwrap_or_else(|_| panic!("{:?}", result)),
        )
    }
}
#[test]
fn all_domains_have_discoverable_methods() {
    let a = App::new();
    let (c, v) = a.call("capabilities", json!({}));
    assert_eq!(c, 0);
    let methods = v["data"]["methods"].as_array().unwrap();
    for domain in [
        "cleanup.",
        "developer.",
        "apps.",
        "updates.",
        "duplicates.",
        "trash.",
        "startup.",
        "performance.",
        "processes.",
        "privacy.",
        "security.",
        "maintenance.",
        "diagnostics.",
        "policies.",
        "schedules.",
        "jobs.",
        "operations.",
    ] {
        assert!(
            methods
                .iter()
                .any(|m| m["method"].as_str().unwrap_or("").starts_with(domain)
                    && m["availability"] != "not_implemented"),
            "missing {domain}"
        );
    }
}
#[test]
fn direct_file_plan_requires_digest_and_can_delete_only_selected_fixture() {
    let a = App::new();
    let file = a.temp.path().join("selected");
    let kept = a.temp.path().join("keep");
    fs::write(&file, b"discard").unwrap();
    fs::write(&kept, b"retain").unwrap();
    let (c, p) = a.call(
        "plan.create",
        json!({"action":"files.delete","target":file,"options":{}}),
    );
    assert_eq!(c, 0, "{p}");
    let id = &p["data"]["id"];
    let digest = &p["data"]["digest"];
    let(c,_)=a.call("plan.apply",json!({"plan_id":id,"accept_digest":"sha256:wrong","idempotency_key":"one","allow_irreversible":true}));
    assert_ne!(c, 0);
    assert!(file.exists());
    let (c, _) = a.call(
        "plan.apply",
        json!({"plan_id":id,"accept_digest":digest,"idempotency_key":"one"}),
    );
    assert_ne!(c, 0);
    assert!(file.exists());
    let(c,result)=a.call("plan.apply",json!({"plan_id":id,"accept_digest":digest,"idempotency_key":"one","allow_irreversible":true}));
    assert_eq!(c, 0, "{result}");
    assert!(!file.exists());
    assert_eq!(fs::read(&kept).unwrap(), b"retain");
    let(c,retry)=a.call("plan.apply",json!({"plan_id":id,"accept_digest":digest,"idempotency_key":"one","allow_irreversible":true}));
    assert_eq!(c, 0, "{retry}");
    assert_eq!(retry["data"]["id"], result["data"]["id"]);
}
#[test]
fn app_facing_engine_and_cli_share_schema_discovery() {
    let a = App::new();
    for method in [
        "plan.apply",
        "policies.create",
        "jobs.start",
        "apps.list",
        "duplicates.scan",
    ] {
        let (c, v) = a.call("schema", json!({"method":method}));
        assert_eq!(c, 0, "{method}: {v}");
        assert!(v["data"].is_object());
    }
}
#[test]
fn duplicates_ignore_hardlinks_and_distinguish_content() {
    let a = App::new();
    let root = a.temp.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), b"same").unwrap();
    fs::write(root.join("b"), b"same").unwrap();
    fs::write(root.join("different"), b"diff").unwrap();
    fs::hard_link(root.join("a"), root.join("alias")).unwrap();
    let (c, v) = a.call("duplicates.scan", json!({"roots":[root]}));
    assert_eq!(c, 0, "{v}");
    let groups = v["data"]["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["members"].as_array().unwrap().len(), 2);
}
#[test]
fn provider_inspection_does_not_modify_fixture() {
    let a = App::new();
    let home = a.temp.path().join("home");
    let cache = home.join("Library/Caches/pip");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("payload"), b"keep").unwrap();
    for method in [
        "cleanup.categories",
        "cleanup.candidates",
        "developer.inventory",
        "privacy.inventory",
        "startup.list",
    ] {
        let (c, v) = a.call(method, json!({"home":home}));
        assert!(c == 0 || c == 3, "{method}: {v}");
    }
    assert_eq!(fs::read(cache.join("payload")).unwrap(), b"keep");
}
#[test]
fn friendly_domain_cli_routes_to_engine() {
    let a = App::new();
    let out = Command::new(env!("CARGO_BIN_EXE_macctl"))
        .args([
            "--state-dir",
            a.state().to_str().unwrap(),
            "cleanup",
            "categories",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "ok");
}

#[test]
fn detached_job_completes_through_same_engine_and_replays_events() {
    let a = App::new();
    // Keep the scanned fixture separate from the live job/SQLite state.
    let root = a.temp.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("one"), b"fixture").unwrap();
    fs::write(root.join("two"), b"fixture").unwrap();
    let (code,started)=a.call("jobs.start",json!({"request":{"api_version":1,"request_id":"fixture-job","method":"duplicates.scan","params":{"roots":[root],"max_entries":100}}}));
    assert_eq!(code, 0, "{started}");
    let id = started["data"]["id"].as_str().unwrap();
    let start = std::time::Instant::now();
    let finished = loop {
        let (code, v) = a.call("jobs.inspect", json!({"id":id}));
        assert_eq!(code, 0, "{v}");
        let state = v["data"]["status"].as_str().unwrap_or("");
        if ["succeeded", "failed", "cancelled", "interrupted"].contains(&state) {
            break v;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(15), "{v}");
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    assert_eq!(finished["data"]["status"], "succeeded", "{finished}");
    let (code, events) = a.call("jobs.events", json!({"id":id}));
    assert_eq!(code, 0, "{events}");
    assert!(!events["data"]["items"].as_array().unwrap().is_empty());
}
#[test]
fn saved_duplicate_groups_survive_a_separate_process() {
    let a = App::new();
    let root = a.temp.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), b"same").unwrap();
    fs::write(root.join("b"), b"same").unwrap();
    let (c, scan) = a.call("duplicates.scan", json!({"roots":[root]}));
    assert_eq!(c, 0, "{scan}");
    let (c, v) = a.call("duplicates.groups", json!({"id":scan["data"]["id"]}));
    assert_eq!(c, 0, "{v}");
    assert_eq!(v["data"]["groups"], scan["data"]["groups"]);
    assert_eq!(v["meta"]["freshness"], "cached");
}

#[test]
fn targeted_scan_classifies_with_distinct_home_and_scope() {
    let a = App::new();
    let home = a.temp.path().join("home");
    let root = home.join("Library/Caches/pip");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("wheel"), b"cache").unwrap();
    let (c, scan) = a.call(
        "scan",
        json!({"root":root,"home":home,"modules":["developer"],"budget_ms":10000}),
    );
    assert_eq!(c, 0, "{scan}");
    assert_eq!(scan["data"]["file_count"], 1);
    let (c, items) = a.call("candidates.list", json!({"scan_id":scan["data"]["id"]}));
    assert_eq!(c, 0, "{items}");
    assert!(
        items["data"]["items"][0]["category"]
            .as_str()
            .unwrap()
            .contains("pip"),
        "{items}"
    );
}

#[test]
fn manual_file_options_cannot_inject_provider_authority() {
    let a = App::new();
    let dir = a.temp.path().join("selected");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("payload"), b"keep").unwrap();
    let (code, result) = a.call(
        "plan.create",
        json!({"action":"files.delete","target":dir,"options":{"provider_guard":{}}}),
    );
    assert_eq!(code, 2, "{result}");
    assert!(dir.join("payload").exists());
}
#[test]
fn manual_file_target_rejects_custom_symlink_ancestor() {
    let a = App::new();
    let dir = a.temp.path().join("real");
    let alias = a.temp.path().join("alias");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("payload"), b"keep").unwrap();
    std::os::unix::fs::symlink(&dir, &alias).unwrap();
    let (code, result) = a.call(
        "plan.create",
        json!({"action":"files.delete","target":alias.join("payload")}),
    );
    assert_ne!(code, 0, "{result}");
    assert!(dir.join("payload").exists());
}

#[test]
fn history_pruning_preserves_frozen_execution_plans() {
    let a = App::new();
    let root = a.temp.path().join("data");
    fs::create_dir(&root).unwrap();
    let file = root.join("selected");
    fs::write(&file, b"keep until applied").unwrap();
    let (c, scan) = a.call("scan", json!({"root":root}));
    assert_eq!(c, 0, "{scan}");
    let (c, items) = a.call("candidates.list", json!({"scan_id":scan["data"]["id"]}));
    assert_eq!(c, 0, "{items}");
    let(c,plan)=a.call("plan.create",json!({"scan_id":scan["data"]["id"],"candidate_ids":[items["data"]["items"][0]["id"]],"mode":"delete"}));
    assert_eq!(c, 0, "{plan}");
    let (c, list) = a.call("scans.list", json!({"limit":1}));
    assert_eq!(c, 0, "{list}");
    assert_eq!(list["data"]["items"].as_array().unwrap().len(), 1);
    let (c, pruned) = a.call("history.prune", json!({"scan_ids":[scan["data"]["id"]]}));
    assert_eq!(c, 0, "{pruned}");
    let (c, valid) = a.call("plan.validate", json!({"id":plan["data"]["id"]}));
    assert_eq!(c, 0, "{valid}");
    assert!(file.exists());
}
#[test]
fn quarantine_roundtrip_preserves_file_and_original_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let a = App::new();
    let file = a.temp.path().join("selected");
    fs::write(&file, b"fixture only").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    let (c, plan) = a.call(
        "plan.create",
        json!({"action":"files.quarantine","target":file}),
    );
    assert_eq!(c, 0, "{plan}");
    let(c,operation)=a.call("plan.apply",json!({"plan_id":plan["data"]["id"],"accept_digest":plan["data"]["digest"],"idempotency_key":"quarantine"}));
    assert_eq!(c, 0, "{operation}");
    assert!(!file.exists());
    let (c, undo) = a.call(
        "operations.undo-plan",
        json!({"id":operation["data"]["id"]}),
    );
    assert_eq!(c, 0, "{undo}");
    let(c,restored)=a.call("plan.apply",json!({"plan_id":undo["data"]["id"],"accept_digest":undo["data"]["digest"],"idempotency_key":"restore"}));
    assert_eq!(c, 0, "{restored}");
    assert_eq!(fs::read(&file).unwrap(), b"fixture only");
    assert_eq!(
        fs::metadata(file).unwrap().permissions().mode() & 0o777,
        0o700
    );
}
#[test]
fn file_and_native_action_schemas_are_discoverable() {
    let a = App::new();
    for method in [
        "action.files.delete",
        "action.files.restore",
        "action.cloud.evict",
        "action.snapshots.delete",
        "history.prune",
        "scans.list",
    ] {
        let (code, v) = a.call("schema", json!({"method":method}));
        assert_eq!(code, 0, "{method}: {v}");
        assert!(v["data"]["input"].is_object());
    }
}

#[test]
fn candidate_cursor_binds_to_filter_and_projection_preserves_envelope() {
    let a = App::new();
    let root = a.temp.path().join("data");
    fs::create_dir(&root).unwrap();
    for name in ["a", "b", "c"] {
        fs::write(root.join(name), b"12345").unwrap();
    }
    let (c, scan) = a.call("scan", json!({"root":root}));
    assert_eq!(c, 0, "{scan}");
    let (c, page) = a.call(
        "candidates.list",
        json!({"scan_id":scan["data"]["id"],"limit":1,"min_bytes":1}),
    );
    assert_eq!(c, 0, "{page}");
    let(c,error)=a.call("candidates.list",json!({"scan_id":scan["data"]["id"],"limit":1,"min_bytes":2,"cursor":page["meta"]["next_cursor"]}));
    assert_eq!(c, 2, "{error}");
    let out = Command::new(env!("CARGO_BIN_EXE_macctl"))
        .args(["version", "--fields", "version"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "ok");
    assert!(v["meta"].is_object());
    assert_eq!(v["data"].as_object().unwrap().len(), 1);
}
