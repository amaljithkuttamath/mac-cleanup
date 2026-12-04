use serde_json::{Value, json};
#[cfg(not(target_os = "macos"))]
use std::os::unix::ffi::OsStringExt;
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    process::{Command, Stdio},
};
use tempfile::TempDir;
struct Harness {
    temp: TempDir,
}
impl Harness {
    fn new() -> Self {
        Self {
            temp: tempfile::tempdir().unwrap(),
        }
    }
    fn root(&self) -> std::path::PathBuf {
        self.temp.path().join("files")
    }
    fn state(&self) -> std::path::PathBuf {
        self.temp.path().join("state")
    }
    fn run(&self, args: &[&str]) -> (i32, Value) {
        let o = Command::new(env!("CARGO_BIN_EXE_macctl"))
            .args([
                "--format",
                "json",
                "--state-dir",
                self.state().to_str().unwrap(),
            ])
            .args(args)
            .output()
            .unwrap();
        (
            o.status.code().unwrap(),
            serde_json::from_slice(&o.stdout)
                .unwrap_or_else(|_| panic!("stdout {:?} stderr {:?}", o.stdout, o.stderr)),
        )
    }
    fn call(&self, r: Value) -> (i32, Value) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_macctl"))
            .args([
                "--state-dir",
                self.state().to_str().unwrap(),
                "call",
                "--request",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all(r.to_string().as_bytes())
            .unwrap();
        let o = c.wait_with_output().unwrap();
        (
            o.status.code().unwrap(),
            serde_json::from_slice(&o.stdout).unwrap(),
        )
    }
    fn fixture(&self) {
        fs::create_dir(self.root()).unwrap();
        fs::write(self.root().join("one.bin"), b"hello").unwrap();
    }
    fn scan(&self) -> String {
        let (c, v) = self.run(&["scan", "--root", self.root().to_str().unwrap()]);
        assert_eq!(c, 0, "{v}");
        v["data"]["id"].as_str().unwrap().into()
    }
    fn plan(&self) -> Value {
        let s = self.scan();
        let (_, v) = self.run(&["candidates", "list", "--scan", &s]);
        let id = v["data"]["items"][0]["id"].as_str().unwrap();
        let (c, p) = self.run(&["plan", "create", "--scan", &s, "--select", id]);
        assert_eq!(c, 0, "{p}");
        p["data"].clone()
    }
}
#[test]
fn version_envelope() {
    let h = Harness::new();
    let (c, v) = h.run(&["version"]);
    assert_eq!(c, 0);
    assert_eq!(v["api_version"], 1);
    assert_eq!(v["status"], "ok");
    assert!(v["data"]["version"].is_string());
    assert!(!h.state().exists());
}
#[test]
fn parser_errors_are_json() {
    let h = Harness::new();
    let (c, v) = h.run(&["invalid-command"]);
    assert_eq!(c, 2);
    assert_eq!(v["error"]["code"], "INVALID_INPUT");
}
#[test]
fn missing_plan_cannot_mutate() {
    let h = Harness::new();
    h.fixture();
    let (c, v) = h.run(&[
        "plan",
        "apply",
        "p_x",
        "--accept-digest",
        "sha256:x",
        "--idempotency-key",
        "x",
    ]);
    assert_eq!(c, 2);
    assert_eq!(v["error"]["code"], "NOT_FOUND");
    assert_eq!(fs::read(h.root().join("one.bin")).unwrap(), b"hello");
    let (_, v) = h.run(&["capabilities"]);
    assert!(
        v["data"]["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["method"] == "plan.apply" && m["availability"] == "available")
    );
}
#[test]
fn call_validation() {
    let h = Harness::new();
    let (c, v) = h.call(json!({"api_version":1,"request_id":"r1","method":"version","params":{}}));
    assert_eq!(c, 0);
    assert_eq!(v["request_id"], "r1");
    let (c, v) = h.call(json!({"api_version":9,"method":"version","params":{}}));
    assert_eq!(c, 7);
    assert_eq!(v["error"]["code"], "UNSUPPORTED_API_VERSION");
    let (c, _) = h.call(json!({"api_version":1,"method":"version","params":{"typo":1}}));
    assert_eq!(c, 2);
    let (c, _) = h.call(json!({"api_version":1,"method":"version","params":{},"typo":1}));
    assert_eq!(c, 2);
}
#[test]
fn schemas() {
    let h = Harness::new();
    let (c, v) = h.run(&["schema", "--method", "plan.create"]);
    assert_eq!(c, 0);
    assert!(v["data"]["input"]["properties"]["candidate_ids"].is_object());
    assert_eq!(v["data"]["input"]["additionalProperties"], false);
}
#[test]
fn system_info() {
    let h = Harness::new();
    let (c, v) = h.run(&["system", "info"]);
    assert_eq!(c, 0);
    assert_eq!(v["data"]["os"], std::env::consts::OS);
    assert!(v["data"]["logical_cpus"].as_u64().unwrap() > 0);
}
#[test]
fn scan_counts_links_and_persistence() {
    let h = Harness::new();
    h.fixture();
    fs::create_dir(h.root().join("nested")).unwrap();
    fs::write(h.root().join("nested/two"), b"1234567").unwrap();
    fs::hard_link(h.root().join("one.bin"), h.root().join("alias")).unwrap();
    let outside = h.temp.path().join("secret");
    fs::write(&outside, b"do not count").unwrap();
    symlink(&outside, h.root().join("escape")).unwrap();
    symlink(h.root(), h.root().join("cycle")).unwrap();
    let s = h.scan();
    let (c, v) = h.run(&["scans", "inspect", &s]);
    assert_eq!(c, 0);
    assert_eq!(v["data"]["logical_bytes"], 12);
    assert_eq!(v["data"]["file_count"], 2);
    assert_eq!(v["data"]["excluded_symlinks"], 2);
    assert_eq!(v["data"]["duplicate_links"], 1);
    let (_, v) = h.run(&["candidates", "list", "--scan", &s]);
    assert_eq!(v["data"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(v["data"]["items"][0]["automatic_eligible"], false);
    assert_eq!(fs::read(outside).unwrap(), b"do not count");
}
#[test]
fn scan_budget_partial() {
    let h = Harness::new();
    h.fixture();
    fs::write(h.root().join("two"), b"abc").unwrap();
    let (c, v) = h.run(&[
        "scan",
        "--root",
        h.root().to_str().unwrap(),
        "--max-entries",
        "1",
    ]);
    assert_eq!(c, 3);
    assert_eq!(v["meta"]["coverage"], "partial");
    assert_eq!(v["data"]["complete"], false);
    let (c, v) = h.run(&[
        "scan",
        "--root",
        h.root().to_str().unwrap(),
        "--budget",
        "0ms",
    ]);
    assert_eq!(c, 3);
    assert_eq!(v["data"]["file_count"], 0);
    assert_eq!(v["data"]["complete"], false);
}
#[test]
fn reject_symlink_root() {
    let h = Harness::new();
    h.fixture();
    let l = h.temp.path().join("link");
    symlink(h.root(), &l).unwrap();
    let (c, v) = h.run(&["scan", "--root", l.to_str().unwrap()]);
    assert_eq!(c, 2);
    assert_eq!(v["error"]["code"], "INVALID_SCOPE");
    let (c, _) = h.run(&["scan", "--root", "/path/missing/macctl"]);
    assert_ne!(c, 0);
}
#[cfg(not(target_os = "macos"))]
#[test]
fn non_utf8_filename() {
    let h = Harness::new();
    h.fixture();
    fs::write(
        h.root().join(std::ffi::OsString::from_vec(vec![b'x', 255])),
        b"x",
    )
    .unwrap();
    let s = h.scan();
    let (_, v) = h.run(&["candidates", "list", "--scan", &s]);
    assert!(
        v["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["path"]["bytes_base64"].is_string())
    );
}
#[test]
fn changed_target_invalidates_plan() {
    let h = Harness::new();
    h.fixture();
    let p = h.plan();
    let id = p["id"].as_str().unwrap();
    assert_eq!(p["actions"][0]["kind"], "files.trash");
    assert!(p["digest"].as_str().unwrap().starts_with("sha256:"));
    let (c, v) = h.run(&["plan", "validate", id]);
    assert_eq!(c, 0, "{v}");
    fs::write(h.root().join("one.bin"), b"changed content").unwrap();
    let (c, v) = h.run(&["plan", "validate", id]);
    assert_eq!(c, 5);
    assert_eq!(v["error"]["code"], "PLAN_STALE");
    let (_, v) = h.run(&["plan", "inspect", id]);
    assert_eq!(v["data"]["digest"], p["digest"]);
}
#[test]
fn missing_target_invalidates_plan() {
    let h = Harness::new();
    h.fixture();
    let p = h.plan();
    fs::remove_file(h.root().join("one.bin")).unwrap();
    let (c, _) = h.run(&["plan", "validate", p["id"].as_str().unwrap()]);
    assert_eq!(c, 5);
}
#[test]
fn invalid_selection() {
    let h = Harness::new();
    h.fixture();
    let s = h.scan();
    let (c, _) = h.run(&["plan", "create", "--scan", &s, "--select", "c_missing"]);
    assert_eq!(c, 2);
    let(c,_)=h.call(json!({"api_version":1,"method":"plan.create","params":{"scan_id":s,"candidate_ids":[],"mode":"trash"}}));
    assert_eq!(c, 2);
}
#[test]
fn pagination() {
    let h = Harness::new();
    h.fixture();
    fs::write(h.root().join("two"), b"2").unwrap();
    let s = h.scan();
    let (_, a) = h.run(&["candidates", "list", "--scan", &s, "--limit", "1"]);
    let cur = a["meta"]["next_cursor"].as_str().unwrap();
    let (_, b) = h.run(&[
        "candidates",
        "list",
        "--scan",
        &s,
        "--limit",
        "1",
        "--cursor",
        cur,
    ]);
    assert_ne!(a["data"]["items"][0]["id"], b["data"]["items"][0]["id"]);
    assert!(b["meta"]["next_cursor"].is_null());
    let s2 = h.scan();
    let (c, _) = h.run(&["candidates", "list", "--scan", &s2, "--cursor", cur]);
    assert_eq!(c, 2);
}
#[test]
fn private_store() {
    let h = Harness::new();
    h.fixture();
    h.scan();
    assert_eq!(
        fs::metadata(h.state()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(h.state().join("index.sqlite3"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let h2 = Harness::new();
    h2.fixture();
    symlink(h.state(), h2.state()).unwrap();
    let (c, v) = h2.run(&["scan", "--root", h2.root().to_str().unwrap()]);
    assert_eq!(c, 4);
    assert_eq!(v["error"]["code"], "UNSAFE_STATE_DIRECTORY");
}
#[test]
fn overview_cache() {
    let h = Harness::new();
    let (_, v) = h.run(&["overview"]);
    assert_eq!(v["data"]["storage"]["status"], "not_scanned");
    h.fixture();
    h.scan();
    let (_, v) = h.run(&["overview"]);
    assert_eq!(v["data"]["storage"]["status"], "cached");
    assert_eq!(v["data"]["storage"]["scan"]["logical_bytes"], 5);
}
#[test]
fn ndjson_terminal() {
    let o = Command::new(env!("CARGO_BIN_EXE_macctl"))
        .args(["--format", "ndjson", "version"])
        .output()
        .unwrap();
    let t = String::from_utf8(o.stdout).unwrap();
    let e: Vec<Value> = t
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(e.last().unwrap()["type"], "result");
    assert_eq!(e.iter().filter(|v| v["type"] == "result").count(), 1);
    assert_eq!(e.last().unwrap()["result"]["status"], "ok");
    assert!(
        e.windows(2)
            .all(|w| w[0]["sequence"].as_u64() < w[1]["sequence"].as_u64())
    );
}

#[test]
fn directory_syntax_cannot_hide_symlink_roots_or_stores() {
    let h = Harness::new();
    h.fixture();
    let root_link = h.temp.path().join("root-link");
    symlink(h.root(), &root_link).unwrap();
    for suffix in ["/", "/."] {
        let spelling = format!("{}{suffix}", root_link.display());
        let (code, value) = h.run(&["scan", "--root", &spelling]);
        assert_eq!(code, 2, "{value}");
        assert_eq!(value["error"]["code"], "INVALID_SCOPE");
    }
    let private = h.temp.path().join("private");
    fs::create_dir(&private).unwrap();
    fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
    let state_link = h.temp.path().join("state-link");
    symlink(&private, &state_link).unwrap();
    for suffix in ["/", "/."] {
        let spelling = format!("{}{suffix}", state_link.display());
        let output = Command::new(env!("CARGO_BIN_EXE_macctl"))
            .args([
                "--format",
                "json",
                "--state-dir",
                &spelling,
                "scan",
                "--root",
                h.root().to_str().unwrap(),
            ])
            .output()
            .unwrap();
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(4), "{value}");
        assert_eq!(value["error"]["code"], "UNSAFE_STATE_DIRECTORY");
        assert!(!private.join("index.sqlite3").exists());
    }
}

#[test]
fn future_store_version_is_rejected_without_modification() {
    let h = Harness::new();
    fs::create_dir(h.state()).unwrap();
    fs::set_permissions(h.state(), fs::Permissions::from_mode(0o700)).unwrap();
    let db = h.state().join("index.sqlite3");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch("PRAGMA user_version=999; CREATE TABLE future_sentinel (id INTEGER);")
            .unwrap();
    }
    fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).unwrap();
    let (code, value) = h.run(&["overview"]);
    assert_eq!(code, 7, "{value}");
    assert_eq!(value["error"]["code"], "STORE_VERSION_UNSUPPORTED");
    let conn = rusqlite::Connection::open(&db).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 999);
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
}

#[test]
fn overview_uses_summary_independently_of_candidate_payload() {
    let h = Harness::new();
    h.fixture();
    h.scan();
    {
        let conn = rusqlite::Connection::open(h.state().join("index.sqlite3")).unwrap();
        // The summary view must not decode this deliberately unavailable detail payload.
        conn.execute("UPDATE scans SET data=?1", ["x".repeat(2_000_000)])
            .unwrap();
    }
    let (code, value) = h.run(&["overview"]);
    assert_eq!(code, 0, "{value}");
    assert_eq!(value["data"]["storage"]["scan"]["logical_bytes"], 5);
}

#[test]
fn overview_preserves_partial_scan_coverage() {
    let h = Harness::new();
    h.fixture();
    let (code, _) = h.run(&[
        "scan",
        "--root",
        h.root().to_str().unwrap(),
        "--budget",
        "0ms",
    ]);
    assert_eq!(code, 3);
    let (code, value) = h.run(&["overview"]);
    assert_eq!(code, 3, "{value}");
    assert_eq!(value["meta"]["coverage"], "partial");
}
