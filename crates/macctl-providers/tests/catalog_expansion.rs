use serde_json::json;
use std::fs;
#[test]
fn expanded_inventory_distinguishes_models_backups_and_caches() {
    let dir = tempfile::tempdir().unwrap();
    let h = dir.path().canonicalize().unwrap();
    fs::create_dir_all(h.join(".ollama/models")).unwrap();
    fs::create_dir_all(h.join("Library/Application Support/MobileSync/Backup")).unwrap();
    let ai = macctl_providers::inspect(
        "cleanup.specialized",
        json!({"home":h,"sections":["ai"]}),
        false,
    )
    .expect("specialized API")
    .unwrap();
    let model = ai["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["category"] == "ai.ollama.models")
        .unwrap();
    assert_eq!(model["automatic_eligible"], false);
    assert_eq!(model["availability"], "available");
    let all = macctl_providers::inspect("cleanup.specialized", json!({"home":h}), false)
        .unwrap()
        .unwrap();
    assert!(
        all["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["category"] == "backups.ios")
    );
}
#[test]
fn project_discovery_does_not_descend_matched_artifacts_or_symlinks() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("project/node_modules/nested/node_modules")).unwrap();
    std::os::unix::fs::symlink("/", root.join("escape")).unwrap();
    let v = macctl_providers::inspect("developer.projects", json!({"roots":[root]}), false)
        .expect("project API")
        .unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    assert_eq!(v["items"][0]["automatic_eligible"], false);
}
#[test]
fn similar_image_action_protects_a_distinct_unchanged_keeper() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let a = root.join("a.png");
    let b = root.join("b.png");
    fs::write(&a, b"first version").unwrap();
    fs::write(&b, b"second version").unwrap();
    assert!(
        macctl_providers::prepare("images.trash", a.to_str().unwrap(), json!({"keeper":a}))
            .is_err()
    );
    let intents =
        macctl_providers::prepare("images.trash", a.to_str().unwrap(), json!({"keeper":b}))
            .unwrap();
    assert!(intents[0].params["provider_guard"]["keeper_sha256"].is_string());
    assert_ne!(
        intents[0].params["provider_guard"]["sha256"],
        intents[0].params["provider_guard"]["keeper_sha256"]
    );
}
#[test]
fn inaccessible_trash_is_partial_not_empty_success() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let blocked = root.join("blocked");
    fs::create_dir_all(blocked.join(".Trash")).unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let result = macctl_providers::inspect(
        "trash.volumes",
        json!({"home":blocked,"roots":[root.join("no_volume")]}),
        false,
    )
    .unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    let result = result.unwrap();
    assert_eq!(result["coverage"], "partial");
    assert!(!result["errors"].as_array().unwrap().is_empty());
}
