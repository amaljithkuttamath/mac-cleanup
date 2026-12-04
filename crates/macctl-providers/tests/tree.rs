use serde_json::json;
use std::fs;
#[test]
fn tree_totals_and_navigation_are_bounded_and_do_not_follow_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    fs::write(root.join("folder/a"), vec![1; 200]).unwrap();
    fs::write(root.join("b"), vec![2; 100]).unwrap();
    std::os::unix::fs::symlink("/", root.join("escape")).unwrap();
    let result = macctl_providers::inspect("storage.tree", json!({"path":root}), false)
        .expect("tree API")
        .unwrap();
    assert_eq!(result["logical_bytes"], 300);
    assert_eq!(result["coverage"], "complete");
    assert_eq!(
        result["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == "folder")
            .unwrap()["logical_bytes"],
        200
    );
    assert_eq!(result["excluded_symlinks"], 1);
    let short =
        macctl_providers::inspect("storage.tree", json!({"path":root,"max_entries":1}), false)
            .unwrap()
            .unwrap();
    assert_eq!(short["coverage"], "partial");
}
#[test]
fn tree_rejects_symlink_root_and_parent_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::os::unix::fs::symlink("/", root.join("escape")).unwrap();
    for path in [root.join("escape"), root.join("../")] {
        assert!(
            macctl_providers::inspect("storage.tree", json!({"path":path}), false)
                .unwrap()
                .is_err()
        );
    }
}

#[test]
fn unfinished_siblings_are_marked_without_hiding_their_kind() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for name in ["one", "two"] {
        fs::create_dir(root.join(name)).unwrap();
        fs::write(root.join(name).join("payload"), vec![0; 4096]).unwrap();
    }
    let data =
        macctl_providers::inspect("storage.tree", json!({"path":root,"max_entries":2}), false)
            .unwrap()
            .unwrap();
    assert_eq!(data["coverage"], "partial");
    let rows = data["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|r| r["kind"] == "directory" && r["coverage"] == "partial")
    );
    assert_eq!(data["allocated_bytes"], 0);
}

#[test]
fn full_walk_keeps_full_totals_when_only_one_row_is_returned() {
    use std::os::unix::fs::MetadataExt;
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let mut path = root.join("large");
    for _ in 0..8 {
        path.push("nested");
    }
    fs::create_dir_all(&path).unwrap();
    let file = path.join("sparse");
    fs::write(&file, b"real data").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(32 * 1024 * 1024)
        .unwrap();
    fs::hard_link(&file, path.join("another name")).unwrap();
    let other = root.join("small");
    fs::write(&other, vec![2; 4096]).unwrap();
    std::os::unix::fs::symlink(&file, path.join("excluded link")).unwrap();
    let meta = fs::metadata(file).unwrap();
    let expected = (meta.blocks() + fs::metadata(other).unwrap().blocks()) * 512;
    let scan = macctl_providers::inspect(
        "storage.tree",
        json!({"path":root,"mode":"full","limit":1}),
        false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(scan["allocated_bytes"], expected);
    assert_eq!(scan["logical_bytes"], meta.len() + 4096);
    assert_eq!(
        scan["items"][0]["allocated_bytes"].as_u64().unwrap()
            + scan["omitted_allocated_bytes"].as_u64().unwrap(),
        expected
    );
    assert_eq!(scan["traversal_finished"], true);
    assert_eq!(scan["coverage"], "complete");
    assert_eq!(scan["deduplicated_hardlinks"], 1);
    assert_eq!(scan["excluded_symlinks"], 1);
    assert_eq!(scan["omitted_children"], 1);
    let partial =
        macctl_providers::inspect("storage.tree", json!({"path":root,"max_entries":3}), false)
            .unwrap()
            .unwrap();
    assert_eq!(partial["traversal_finished"], false);
    assert_eq!(partial["stop_reason"], "entry_limit");
    assert!(
        macctl_providers::inspect(
            "storage.tree",
            json!({"path":root,"mode":"full","max_entries":3}),
            false
        )
        .unwrap()
        .is_err()
    );
}

#[test]
fn full_walk_honors_cancellation_while_measuring_a_directory() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    for i in 0..300 {
        fs::write(root.join(i.to_string()), b"data").unwrap();
    }
    let checks = std::cell::Cell::new(0);
    let err = macctl_providers::inspect_cancellable(
        "storage.tree",
        json!({"path":root,"mode":"full"}),
        false,
        &|_| {
            checks.set(checks.get() + 1);
            checks.get() > 1
        },
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(err.code, "CANCELLED");
}
