use macctl_core::{ActionSpec, PathValue};
use macctl_providers::{action_schema, inspect, prepare, validate_file_guard};
use serde_json::json;
use std::{fs, os::unix::fs::symlink};

#[test]
fn new_unplanned_sidecars_invalidate_apply_and_restore_guards() {
    let home = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
    let missing = home.path().join("History.db-wal");
    let action = ActionSpec {
        id: "fixture".into(),
        kind: "files.trash".into(),
        params: json!({"provider_guard":{"privacy_absent_paths":[PathValue::from_path(&missing)]}}),
        expected: json!({}),
        irreversible: false,
        estimated_bytes: 0,
    };
    validate_file_guard(&action).unwrap();
    fs::write(&missing, b"new WAL").unwrap();
    assert_eq!(validate_file_guard(&action).unwrap_err().code, "PLAN_STALE");
    let mut restored = action.clone();
    restored.kind = "files.restore".into();
    assert_eq!(
        validate_file_guard(&restored).unwrap_err().code,
        "PLAN_STALE"
    );
    fs::remove_file(&missing).unwrap();
    symlink(home.path().join("missing-target"), &missing).unwrap();
    assert_eq!(
        validate_file_guard(&restored).unwrap_err().code,
        "PLAN_STALE"
    );
}

#[test]
fn date_range_mutation_is_explicitly_unsupported_and_does_not_touch_database() {
    let home = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
    let safari = home.path().join("Library/Safari");
    fs::create_dir_all(&safari).unwrap();
    let history = safari.join("History.db");
    fs::write(&history, b"unchanged fixture").unwrap();
    let error = prepare("privacy.clear","safari",json!({"home":home.path(),"profile":"Default","data_type":"history","time_range":"range","start_unix_ms":1000,"end_unix_ms":2000})).unwrap_err();
    assert_eq!(error.code, "UNSUPPORTED_CAPABILITY");
    assert_eq!(fs::read(history).unwrap(), b"unchanged fixture");
    assert!(prepare("privacy.clear","safari",json!({"home":home.path(),"profile":"Default","data_type":"history","start_unix_ms":1000})).is_err());
    assert!(prepare("privacy.clear","safari",json!({"home":home.path(),"profile":"Default","data_type":"history","end_unix_mss":2000})).is_err());
    let schema = action_schema("privacy.clear").unwrap();
    assert_eq!(
        schema["properties"]["options"]["additionalProperties"],
        false
    );
    assert_eq!(
        schema["properties"]["options"]["properties"]["start_unix_ms"]["type"],
        "integer"
    );
}

#[test]
fn public_privacy_schema_dispatch_does_not_ignore_range_fields() {
    let schema = macctl_providers::schema("privacy.inventory").unwrap();
    assert!(schema["properties"]["start_unix_ms"].is_object());
    let error = inspect(
        "privacy.inventory",
        json!({"browser":"safari","data_type":"history","time_range":"range","start_unix_ms":1000}),
        true,
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(error.code, "INVALID_INPUT");
}
