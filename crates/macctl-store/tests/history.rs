use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use macctl_core::{Plan, PlanMode, PlanOptions, Scan};
use macctl_store::Store;
use serde_json::{Value, json};
fn fixture(id: &str) -> Scan {
    let identity = json!({"device":1,"inode":1,"size":1,"modified_sec":1,"modified_nsec":0,"changed_sec":1,"changed_nsec":0,"mode":33152,"uid":1,"links":1});
    serde_json::from_value(json!({"summary":{"id":id,"root":{"display":"/fixture","bytes_base64":null},"root_identity":identity,"observed_at":"2026-01-01T00:00:00Z","finished_at":"2026-01-01T00:00:00Z","complete":true,"file_count":1,"logical_bytes":1,"allocated_bytes":1,"visited_entries":1,"excluded_symlinks":0,"excluded_mounts":0,"duplicate_links":0,"issues":[],"omitted_issues":0},"candidates":[{"id":format!("c_{id}"),"scan_id":id,"provider":"fixture","category":"cache","path":{"display":"/fixture/file","bytes_base64":null},"identity":identity,"logical_bytes":1,"allocated_bytes":1,"reclaimable_estimate_bytes":null,"risk":"low","automatic_eligible":false,"in_use":"unknown","reason_codes":[],"supported_actions":[],"preview_actions":["files.trash"]}]})).unwrap()
}
fn ids(items: &[macctl_core::ScanSummary]) -> Vec<&str> {
    items.iter().map(|i| i.id.as_str()).collect()
}
#[test]
fn snapshot_pages_exclude_new_scans_and_survive_pruning_between_pages() {
    let d = private_tempdir();
    let mut s = Store::open(d.path()).unwrap();
    for n in 1..=5 {
        s.save_scan(&fixture(&format!("s{n}"))).unwrap();
    }
    let (first, cursor) = s.list_scans(2, None).unwrap();
    assert_eq!(ids(&first), ["s5", "s4"]);
    s.save_scan(&fixture("s6")).unwrap();
    s.prune_history(&["s4".into()], &[]).unwrap();
    drop(s);
    let s = Store::open(d.path()).unwrap();
    let (second, cursor) = s.list_scans(2, cursor.as_deref()).unwrap();
    assert_eq!(ids(&second), ["s3", "s2"]);
    let (third, cursor) = s.list_scans(2, cursor.as_deref()).unwrap();
    assert_eq!(ids(&third), ["s1"]);
    assert!(cursor.is_none());
    assert_eq!(ids(&s.list_scans(1, None).unwrap().0), ["s6"]);
}
#[test]
fn cursor_rejects_malformed_foreign_unknown_and_out_of_range_values() {
    let d = private_tempdir();
    let mut s = Store::open(d.path()).unwrap();
    s.save_scan(&fixture("s1")).unwrap();
    s.save_scan(&fixture("s2")).unwrap();
    let cursor = s.list_scans(1, None).unwrap().1.unwrap();
    assert!(s.list_scans(0, None).is_err());
    assert!(s.list_scans(1001, None).is_err());
    for text in ["", "!garbage!", "e30", "W10", "bnVsbA"] {
        assert_eq!(
            s.list_scans(1, Some(text)).unwrap_err().code,
            "INVALID_INPUT"
        );
    }
    let decoded: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(&cursor).unwrap()).unwrap();
    for (key, value) in [
        ("version", json!(99)),
        ("max_seq", json!(999)),
        ("max_seq", json!(-1)),
        ("before_seq", json!(999)),
        ("before_seq", json!(0)),
        ("unknown", json!(true)),
    ] {
        let mut bad = decoded.clone();
        bad[key] = value;
        let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&bad).unwrap());
        assert_eq!(
            s.list_scans(1, Some(&encoded)).unwrap_err().code,
            "INVALID_INPUT",
            "{key}"
        );
    }
    let other = private_tempdir();
    let mut other = Store::open(other.path()).unwrap();
    other.save_scan(&fixture("other1")).unwrap();
    other.save_scan(&fixture("other2")).unwrap();
    assert!(other.list_scans(1, Some(&cursor)).is_err());
}
#[test]
fn exact_pruning_removes_indexes_but_preserves_preview_plans_and_other_resources() {
    let d = private_tempdir();
    let mut s = Store::open(d.path()).unwrap();
    let scan = fixture("s1");
    s.save_scan(&scan).unwrap();
    s.save_scan(&fixture("s2")).unwrap();
    let plan = Plan::create(
        &scan,
        PlanOptions {
            scan_id: "s1".into(),
            candidate_ids: vec!["c_s1".into()],
            mode: PlanMode::Trash,
        },
    )
    .unwrap();
    s.save_plan(&plan).unwrap();
    for kind in [
        "duplicates",
        "security",
        "diagnostics",
        "policy_binding",
        "operations",
        "jobs",
        "quarantine",
    ] {
        s.save_resource(kind, "r1", &json!({"marker":kind}))
            .unwrap();
    }
    let result = s
        .prune_history(
            &["s1".into()],
            &[
                ("duplicates".into(), "r1".into()),
                ("security".into(), "r1".into()),
            ],
        )
        .unwrap();
    assert_eq!(result["deleted_scans"], 1);
    assert_eq!(result["deleted_candidates"], 1);
    assert_eq!(result["deleted_resources"], 2);
    assert!(s.load_scan("s1").is_err());
    assert!(s.candidate("c_s1").is_err());
    assert_eq!(s.load_scan("s2").unwrap().summary.id, "s2");
    assert_eq!(s.load_plan(&plan.id).unwrap().id, plan.id);
    for kind in [
        "diagnostics",
        "policy_binding",
        "operations",
        "jobs",
        "quarantine",
    ] {
        assert!(s.resource(kind, "r1").unwrap().is_some());
    }
    assert!(s.resource("duplicates", "r1").unwrap().is_none());
}
#[test]
fn invalid_or_protected_selection_never_partially_deletes() {
    let d = private_tempdir();
    let mut s = Store::open(d.path()).unwrap();
    s.save_scan(&fixture("s1")).unwrap();
    s.save_resource("duplicates", "r1", &json!({})).unwrap();
    for kind in [
        "policy_binding",
        "plans",
        "operations",
        "jobs",
        "quarantine",
        "trash",
        "recovery",
        "_store",
    ] {
        assert!(
            s.prune_history(
                &["s1".into()],
                &[
                    ("duplicates".into(), "r1".into()),
                    (kind.into(), "protected".into())
                ]
            )
            .is_err()
        );
        assert!(s.load_scan("s1").is_ok());
        assert!(s.resource("duplicates", "r1").unwrap().is_some());
    }
    assert!(
        s.prune_history(
            &["s1".into(), "missing".into()],
            &[("duplicates".into(), "r1".into())]
        )
        .is_err()
    );
    assert!(
        s.prune_history(&["s1".into()], &[("security".into(), "missing".into())])
            .is_err()
    );
    assert!(s.prune_history(&["s1".into(), "s1".into()], &[]).is_err());
    assert!(
        s.prune_history(
            &[],
            &[
                ("duplicates".into(), "r1".into()),
                ("duplicates".into(), "r1".into())
            ]
        )
        .is_err()
    );
    assert!(s.prune_history(&[], &[]).is_err());
    assert!(s.load_scan("s1").is_ok());
    assert!(s.resource("duplicates", "r1").unwrap().is_some());
}
#[test]
fn summaries_do_not_require_parsing_large_scan_payloads() {
    let d = private_tempdir();
    let mut s = Store::open(d.path()).unwrap();
    s.save_scan(&fixture("s1")).unwrap();
    let db = rusqlite::Connection::open(d.path().join("index.sqlite3")).unwrap();
    db.execute("UPDATE scans SET data='invalid' WHERE id='s1'", [])
        .unwrap();
    assert_eq!(ids(&s.list_scans(10, None).unwrap().0), ["s1"]);
    assert_eq!(
        s.prune_history(&["s1".into()], &[]).unwrap()["deleted_scans"],
        1
    );
}

fn private_tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    directory
}

#[test]
fn deletion_failure_rolls_back_scan_indexes_and_inspection_resources() {
    let d = private_tempdir();
    let mut s = Store::open(d.path()).unwrap();
    s.save_scan(&fixture("s1")).unwrap();
    s.save_scan(&fixture("s2")).unwrap();
    s.save_resource("diagnostics", "r1", &json!({})).unwrap();
    let db = rusqlite::Connection::open(d.path().join("index.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fixture_refuse_delete BEFORE DELETE ON resources WHEN OLD.kind='diagnostics' BEGIN SELECT RAISE(ABORT,'fixture failure'); END;").unwrap();
    assert!(
        s.prune_history(
            &["s1".into(), "s2".into()],
            &[("diagnostics".into(), "r1".into())]
        )
        .is_err()
    );
    assert!(s.candidate("c_s1").is_ok());
    assert!(s.candidate("c_s2").is_ok());
    assert!(s.resource("diagnostics", "r1").unwrap().is_some());
}
#[test]
fn a_pruned_snapshot_stays_empty_when_new_scans_are_inserted() {
    let d = private_tempdir();
    let mut s = Store::open(d.path()).unwrap();
    s.save_scan(&fixture("s1")).unwrap();
    s.save_scan(&fixture("s2")).unwrap();
    let cursor = s.list_scans(1, None).unwrap().1.unwrap();
    s.prune_history(&["s1".into(), "s2".into()], &[]).unwrap();
    s.save_scan(&fixture("s3")).unwrap();
    let (items, next) = s.list_scans(10, Some(&cursor)).unwrap();
    assert!(items.is_empty());
    assert!(next.is_none());
    assert_eq!(ids(&s.list_scans(10, None).unwrap().0), ["s3"]);
}
