use super::*;
use std::{fs, os::unix::fs::PermissionsExt};
const UUID: &str = "11111111-2222-3333-4444-555555555555";
fn volume() -> snapshots::Volume {
    snapshots::Volume {
        device: "disk3s5".into(),
        uuid: UUID.into(),
        container_uuid: "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE".into(),
        roles: vec!["Data".into()],
        filesystem: "apfs".into(),
    }
}
fn snapshot() -> snapshots::Snapshot {
    snapshots::Snapshot {
        uuid: UUID.into(),
        name: "com.apple.TimeMachine.2026-11-03-120000.local".into(),
        xid: 123,
        sealed: None,
        purgeable: Some(true),
    }
}
fn cloud() -> Value {
    json!({"ubiquitous":true,"regular_file":true,"uploaded":true,"uploading":false,"downloading":false,"conflicts":false,"download_status":"current","upload_error":null,"download_error":null,"volume_uuid":UUID})
}
#[test]
fn safe_cloud_state_requires_every_affirmative_signal() {
    assert!(cloud::eligible(&cloud()).is_ok());
    for key in [
        "ubiquitous",
        "regular_file",
        "uploaded",
        "uploading",
        "downloading",
        "conflicts",
        "download_status",
        "volume_uuid",
    ] {
        let mut value = cloud();
        value[key] = Value::Null;
        assert!(cloud::eligible(&value).is_err(), "accepted unknown {key}");
    }
    for key in ["uploading", "downloading", "conflicts"] {
        let mut value = cloud();
        value[key] = json!(true);
        assert!(cloud::eligible(&value).is_err());
    }
    let mut value = cloud();
    value["upload_error"] = json!("offline pending upload");
    assert!(cloud::eligible(&value).is_err());
}
#[test]
fn identity_staleness_symlinks_and_hardlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let path = root.join("file");
    fs::write(&path, b"first").unwrap();
    let first = native::identity(&path).unwrap();
    fs::write(&path, b"changed").unwrap();
    let changed = native::identity(&path).unwrap();
    assert_eq!(
        cloud::validate_observation(&first, &cloud(), &changed, &cloud())
            .unwrap_err()
            .code,
        "PLAN_STALE"
    );
    std::os::unix::fs::symlink(&path, root.join("link")).unwrap();
    assert!(native::identity(&root.join("link")).is_err());
    fs::hard_link(&path, root.join("hardlink")).unwrap();
    assert!(native::identity(&path).is_err());
}
#[test]
fn cloud_resource_replacement_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap().join("file");
    fs::write(&path, b"fixture").unwrap();
    let identity = native::identity(&path).unwrap();
    let mut current = cloud();
    current["volume_uuid"] = json!("replacement");
    assert_eq!(
        cloud::validate_observation(&identity, &cloud(), &identity, &current)
            .unwrap_err()
            .code,
        "PLAN_STALE"
    );
}
#[test]
fn snapshot_uuid_and_volume_arguments_cannot_expand_selection() {
    for invalid in [
        "all",
        "-uuid",
        "1111",
        "11111111-2222-3333-4444-55555555555G",
    ] {
        assert!(snapshots::uuid(invalid).is_err());
    }
    for invalid in ["-all", "disk3s5 -uuid anything", "disk", "disk3s", "../"] {
        assert!(snapshots::volume_argument(invalid).is_err());
    }
    assert!(snapshots::volume_argument("disk3s5").is_ok());
    assert!(snapshots::volume_argument("/System/Volumes/Data").is_ok());
    assert!(
        prepare(
            "snapshots.delete",
            UUID,
            json!({"volume":"disk3s5","all":true})
        )
        .is_err()
    );
}
#[test]
fn protected_snapshot_and_volume_roles_refused() {
    let mut s = snapshot();
    assert!(snapshots::eligible(&volume(), &s).is_ok());
    s.name = "com.apple.os.update-ABC".into();
    assert_eq!(
        snapshots::eligible(&volume(), &s).unwrap_err().code,
        "PROTECTED_RESOURCE"
    );
    s = snapshot();
    s.sealed = Some(true);
    assert!(snapshots::eligible(&volume(), &s).is_err());
    let mut v = volume();
    v.roles = vec!["System".into()];
    assert!(snapshots::eligible(&v, &snapshot()).is_err());
}
#[test]
fn snapshot_parser_requires_identity_and_rejects_duplicate_uuid() {
    let rows =
        json!({"Snapshots":[{"SnapshotUUID":UUID,"Name":"fixture","XID":123,"Purgeable":true}]});
    assert_eq!(snapshots::parse_snapshots(&rows).unwrap()[0].xid, 123);
    assert!(snapshots::parse_snapshots(&json!({})).is_err());
    assert!(
        snapshots::parse_snapshots(&json!({"Snapshots":[{"SnapshotUUID":UUID,"Name":"fixture"}]}))
            .is_err()
    );
    assert!(
        snapshots::parse_snapshots(
            &json!({"Snapshots":[rows["Snapshots"][0],rows["Snapshots"][0]]})
        )
        .is_err()
    );
    assert!(
        snapshots::parse_snapshots(&json!({"Snapshots":[]}))
            .unwrap()
            .is_empty()
    );
}
#[test]
fn volume_binding_requires_uuid_device_and_known_roles() {
    let info = json!({"DeviceIdentifier":"disk3s5","FilesystemType":"apfs","VolumeUUID":UUID});
    let containers = json!({"Containers":[{"APFSContainerUUID":"AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE","Volumes":[{"DeviceIdentifier":"disk3s5","APFSVolumeUUID":UUID,"Roles":["Data"]}]}]});
    assert_eq!(
        snapshots::parse_volume(&info, &containers).unwrap(),
        volume()
    );
    let mut changed = info.clone();
    changed["VolumeUUID"] = json!("99999999-2222-3333-4444-555555555555");
    assert!(snapshots::parse_volume(&changed, &containers).is_err());
    let mut missing = containers;
    missing["Containers"][0]["Volumes"][0]
        .as_object_mut()
        .unwrap()
        .remove("Roles");
    assert!(snapshots::parse_volume(&info, &missing).is_err());
}
#[test]
fn unknown_fields_and_capability_contract() {
    assert!(
        inspect("storage.cloud", json!({"recursive":true}))
            .unwrap()
            .is_err()
    );
    assert!(
        inspect("storage.snapshots", json!({"limit":1001}))
            .unwrap()
            .is_err()
    );
    assert!(prepare("cloud.evict", "/fixture", json!({"force":true})).is_err());
    assert_eq!(action_methods()[1]["irreversible"], true);
    assert!(
        action_schema("snapshots.delete").unwrap()["properties"]["options"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("volume"))
    );
    assert!(inspect("unrelated", json!({})).is_none());
}
#[test]
fn permission_change_invalidates_frozen_cloud_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap().join("file");
    fs::write(&path, b"fixture").unwrap();
    let before = native::identity(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let after = native::identity(&path).unwrap();
    assert!(cloud::validate_observation(&before, &cloud(), &after, &cloud()).is_err());
}
#[cfg(target_os = "macos")]
#[test]
fn native_plist_fixture_parser() {
    let value = native::plist(include_bytes!("../tests/fixtures/snapshots.plist")).unwrap();
    let snapshots = snapshots::parse_snapshots(&value).unwrap();
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].uuid, UUID);
    assert_eq!(snapshots[0].xid, 123);
    assert!(native::plist(b"not a plist").is_err());
}

#[test]
fn snapshot_preflight_rejects_volume_rebinding_and_changed_transaction() {
    let expected = volume();
    let selected = snapshot();
    assert!(
        snapshots::validate_observation(
            &expected,
            &selected,
            &expected,
            std::slice::from_ref(&selected)
        )
        .is_ok()
    );
    let mut replacement = expected.clone();
    replacement.uuid = "99999999-2222-3333-4444-555555555555".into();
    assert_eq!(
        snapshots::validate_observation(
            &expected,
            &selected,
            &replacement,
            std::slice::from_ref(&selected)
        )
        .unwrap_err()
        .code,
        "PLAN_STALE"
    );
    let mut changed = selected.clone();
    changed.xid += 1;
    assert!(snapshots::validate_observation(&expected, &selected, &expected, &[changed]).is_err());
    assert!(snapshots::validate_observation(&expected, &selected, &expected, &[]).is_err());
}
#[test]
fn boot_snapshot_volume_resolution_requires_explicit_snapshot_identity() {
    let mut info = json!({"DeviceIdentifier":"disk3s5s1","FilesystemType":"apfs","VolumeUUID":UUID,"APFSSnapshot":true,"APFSSnapshotUUID":UUID});
    assert_eq!(
        snapshots::base_volume_device(&info).unwrap(),
        Some("disk3s5".into())
    );
    info["APFSSnapshotUUID"] = json!("99999999-2222-3333-4444-555555555555");
    assert!(snapshots::base_volume_device(&info).is_err());
    info["APFSSnapshot"] = json!(false);
    assert_eq!(snapshots::base_volume_device(&info).unwrap(), None);
}

#[cfg(target_os = "macos")]
#[test]
fn native_cloud_metadata_does_not_classify_local_fixture_as_cloud() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap().join("local-file");
    fs::write(&path, b"local fixture").unwrap();
    let value = native::status(&path).unwrap();
    assert_ne!(value["ubiquitous"], true);
    assert_eq!(
        cloud::eligible(&value).unwrap_err().code,
        "UNSUPPORTED_RESOURCE"
    );
    let identity = native::identity(&path).unwrap();
    // A local fixture fails native preflight before evictUbiquitousItemAtURL can run.
    let error = native::evict(&path, &identity).unwrap_err();
    assert_eq!(error.code, "PLAN_STALE");
    assert_eq!(error.exit_code, 5);
    assert_eq!(fs::read(path).unwrap(), b"local fixture");
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Read-only host smoke requires DiskManagement access outside a restricted sandbox"]
fn live_snapshot_inventory_read_only() {
    for volume in ["/", "/System/Volumes/Data"] {
        let value = inspect("storage.snapshots", json!({"volume":volume,"limit":100}))
            .unwrap()
            .unwrap();
        assert_eq!(value["volume"]["filesystem"], "apfs");
        assert!(value["items"].is_array());
        if volume == "/" {
            assert!(
                value["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|item| item["delete_availability"] == "protected")
            );
        }
    }
}

#[test]
fn missing_sealed_status_is_unknown_and_not_fabricated_false() {
    let value =
        json!({"Snapshots":[{"SnapshotUUID":UUID,"SnapshotName":"data-fixture","SnapshotXID":5}]});
    let parsed = snapshots::parse_snapshots(&value).unwrap();
    assert_eq!(parsed[0].sealed, None);
    assert!(snapshots::eligible(&volume(), &parsed[0]).is_ok());
}
#[test]
fn eviction_postcondition_rejects_inode_replacement_but_allows_ctime_change() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap().join("file");
    fs::write(&path, b"fixture").unwrap();
    let before = native::identity(&path).unwrap();
    let mut after = before.clone();
    after.changed_nsec += 1;
    assert!(native::same_evicted_identity(&before, &after));
    after.inode += 1;
    assert!(!native::same_evicted_identity(&before, &after));
}

#[cfg(target_os = "macos")]
#[test]
fn valid_non_json_plist_values_return_errors_without_crossing_ffi_exception() {
    for payload in [
        "<string>scalar fixture</string>",
        "<integer>7</integer>",
        "<dict><key>date</key><date>2026-11-03T00:00:00Z</date></dict>",
        "<dict><key>data</key><data>AQID</data></dict>",
    ] {
        let xml = format!("<?xml version=\"1.0\"?><plist version=\"1.0\">{payload}</plist>");
        assert_eq!(
            native::plist(xml.as_bytes()).unwrap_err().code,
            "INVALID_NATIVE_RESPONSE"
        );
    }
}
