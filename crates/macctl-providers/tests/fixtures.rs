use macctl_core::{ActionBackend, ActionSpec};
use macctl_providers::{Providers, inspect, prepare, prepare_external};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path};
fn root() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("macctl-provider-test-")
        .tempdir_in("/private/tmp")
        .unwrap()
}
fn inspect_ok(method: &str, p: Value) -> Value {
    inspect(method, p, true).unwrap().unwrap()
}
#[test]
fn schemas_and_strict_options() {
    for m in macctl_providers::METHODS {
        let schema = macctl_providers::schema(m).unwrap();
        assert_eq!(schema["additionalProperties"], false);
    }
    assert!(inspect("unknown", json!({}), true).is_none());
    assert!(
        inspect("cleanup.categories", json!({"limti":10}), true)
            .unwrap()
            .is_err()
    );
    assert!(
        inspect("storage.large", json!({"roots":["relative"]}), true)
            .unwrap()
            .is_err()
    );
}
#[test]
fn duplicates_exclude_hardlinks_and_symlinks_and_obey_budget() {
    let t = root();
    fs::write(t.path().join("a"), b"same bytes").unwrap();
    fs::write(t.path().join("b"), b"same bytes").unwrap();
    fs::hard_link(t.path().join("a"), t.path().join("hardlink")).unwrap();
    symlink(t.path().join("a"), t.path().join("link")).unwrap();
    fs::write(t.path().join("different"), b"diff bytes").unwrap();
    let result = inspect_ok("duplicates.scan", json!({"roots":[t.path()]}));
    assert_eq!(result["groups"].as_array().unwrap().len(), 1);
    assert_eq!(result["groups"][0]["members"].as_array().unwrap().len(), 2);
    let tiny = inspect_ok("duplicates.scan", json!({"roots":[t.path()],"max_bytes":1}));
    assert_eq!(tiny["groups"], json!([]));
    assert_eq!(tiny["coverage"], "partial");
}
#[test]
fn duplicate_guard_rejects_changed_keeper_and_same_inode() {
    let t = root();
    let a = t.path().join("a");
    let b = t.path().join("b");
    fs::write(&a, "identical").unwrap();
    fs::write(&b, "identical").unwrap();
    let intents = prepare("duplicates.trash", a.to_str().unwrap(), json!({"keeper":b})).unwrap();
    let action = ActionSpec {
        id: "test".into(),
        kind: "files.trash".into(),
        params: intents[0].params.clone(),
        expected: Value::Null,
        irreversible: false,
        estimated_bytes: 9,
    };
    let provider = Providers { offline: true };
    provider.validate(&action).unwrap();
    fs::write(&b, "different").unwrap();
    assert!(provider.validate(&action).is_err());
    assert!(prepare("duplicates.trash", a.to_str().unwrap(), json!({"keeper":a})).is_err());
}
#[test]
fn storage_metadata_scan_bounds_and_filters() {
    let t = root();
    fs::write(t.path().join("small"), "s").unwrap();
    fs::write(t.path().join("large"), vec![0; 100]).unwrap();
    let result = inspect_ok("storage.large", json!({"roots":[t.path()],"min_bytes":50}));
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(result["items"][0]["logical_bytes"], 100);
    assert_eq!(
        inspect_ok("storage.large", json!({"roots":[t.path()],"max_entries":1}))["truncated"],
        true
    );
}
#[test]
fn cleanup_classification_preserves_user_data() {
    let t = root();
    let p = t.path().join(".cargo/registry/cache");
    fs::create_dir_all(&p).unwrap();
    let c = macctl_providers::classify(&p, t.path()).unwrap();
    assert_eq!(c["category"], "developer.cargo.cache");
    let archives =
        macctl_providers::classify(&t.path().join("Library/Developer/Xcode/Archives"), t.path())
            .unwrap();
    assert_eq!(archives["disposable"], false);
    assert!(
        prepare(
            "developer.clean",
            t.path()
                .join("Library/Developer/Xcode/Archives")
                .to_str()
                .unwrap(),
            json!({"home":t.path()})
        )
        .is_err()
    );
    assert!(macctl_providers::classify(&t.path().join("Documents"), t.path()).is_none());
}
#[cfg(target_os = "macos")]
fn app_fixture(root: &Path) {
    let p = root.join("Applications/Test.app/Contents");
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("Info.plist"),r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.macctl.fixture</string><key>CFBundleShortVersionString</key><string>1.2.3</string><key>CFBundleExecutable</key><string>MacctlTestFixture</string></dict></plist>"#).unwrap();
}
#[test]
#[cfg(target_os = "macos")]
fn app_components_exclude_shared_groups_and_require_explicit_data() {
    let t = root();
    app_fixture(t.path());
    for p in [
        "Library/Caches/test.macctl.fixture",
        "Library/Application Support/test.macctl.fixture",
        "Library/Group Containers/test.macctl.fixture",
    ] {
        fs::create_dir_all(t.path().join(p)).unwrap();
    }
    let path = t.path().join("Applications/Test.app");
    let app = inspect_ok("apps.inspect", json!({"home":t.path(),"path":path}));
    assert_eq!(app["bundle_id"], "test.macctl.fixture");
    assert_eq!(app["version"], "1.2.3");
    let actions = prepare(
        "apps.uninstall",
        path.to_str().unwrap(),
        json!({"home":t.path()}),
    )
    .unwrap();
    assert_eq!(actions.len(), 1);
    for action in &actions {
        assert!(
            !action
                .path
                .as_ref()
                .unwrap()
                .display
                .contains("Group Containers")
        );
        assert!(
            !action
                .path
                .as_ref()
                .unwrap()
                .display
                .contains("Application Support")
        );
    }
    assert!(
        prepare(
            "apps.reset",
            path.to_str().unwrap(),
            json!({"home":t.path(),"components":["bundle"]})
        )
        .is_err()
    );
}
#[test]
fn privacy_scopes_exclude_credentials_and_refuse_partial_ranges() {
    let t = root();
    let profile = t
        .path()
        .join("Library/Application Support/Firefox/Profiles/test.profile");
    fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join("cookies.sqlite"), "fixture").unwrap();
    fs::write(profile.join("logins.json"), "secret fixture").unwrap();
    let result = inspect_ok(
        "privacy.inventory",
        json!({"home":t.path(),"browser":"firefox","profile":"test.profile","data_type":"history"}),
    );
    assert_eq!(result["items"][0]["availability"], "unsupported_capability");
    assert!(prepare("privacy.clear","firefox",json!({"home":t.path(),"profile":"test.profile","data_type":"cookies","time_range":"last_hour"})).is_err());
    assert!(
        prepare(
            "privacy.clear",
            "firefox",
            json!({"home":t.path(),"profile":"../escape","data_type":"cookies"})
        )
        .is_err()
    );
}
#[test]
fn unsupported_operations_never_create_successful_intents() {
    for (kind, target) in [
        ("cloud.evict", "/tmp/a"),
        ("snapshots.delete", "snapshot"),
        ("apps.update", "wget"),
        ("maintenance.run", "arbitrary shell"),
    ] {
        assert!(prepare(kind, target, json!({})).is_err());
    }
}
#[test]
#[cfg(target_os = "macos")]
fn process_termination_is_bound_to_test_owned_identity() {
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = child.id();
    let result = std::panic::catch_unwind(|| {
        let intents = prepare("processes.terminate", &pid.to_string(), json!({})).unwrap();
        let action = prepare_external(&intents[0]).unwrap();
        let provider = Providers { offline: true };
        provider.validate(&action).unwrap();
        let mut forged = action.clone();
        forged.expected["started_usec"] = json!(9999999);
        assert!(provider.validate(&forged).is_err());
        let result = provider.execute(&action).unwrap();
        assert_eq!(result["signal_delivered"], true);
    });
    let _ = child.kill();
    let _ = child.wait();
    result.unwrap();
}
#[test]
fn diagnostic_collect_excludes_sensitive_inventory() {
    let t = root();
    let result = inspect_ok(
        "diagnostics.collect",
        json!({"home":t.path(),"sections":["system"]}),
    );
    assert_eq!(result["upload"], false);
    assert!(!result.to_string().contains(t.path().to_str().unwrap()));
    assert!(
        inspect(
            "diagnostics.collect",
            json!({"home":t.path(),"sections":["environment"]}),
            true
        )
        .unwrap()
        .is_err()
    );
}
#[test]
#[cfg(target_os = "macos")]
fn staged_update_requires_verified_signatures_without_moving_bundles() {
    let t = root();
    let source_home = t.path().join("staged");
    let target_home = t.path().join("installed");
    fs::create_dir_all(&source_home).unwrap();
    fs::create_dir_all(&target_home).unwrap();
    app_fixture(&source_home);
    app_fixture(&target_home);
    let source = source_home.join("Applications/Test.app");
    let target = target_home.join("Applications/Test.app");
    let result = prepare(
        "apps.update",
        target.to_str().unwrap(),
        json!({"source":source}),
    );
    assert!(result.is_err());
    assert!(source.join("Contents/Info.plist").exists());
    assert!(target.join("Contents/Info.plist").exists());
    assert_eq!(
        macctl_providers::action_schema("apps.update").unwrap()["properties"]["options"]["required"],
        json!(["source"])
    );
    assert!(
        prepare(
            "apps.update",
            target.to_str().unwrap(),
            json!({"source":source,"mode":"delete"})
        )
        .is_err()
    );
}

#[test]
fn remote_update_routes_require_explicit_network_and_report_staging_writes() {
    let t = root();
    for (offline, online) in [(true, true), (true, false), (false, false)] {
        let error = inspect(
            "updates.stage",
            json!({"path":"/missing.app","staging_directory":t.path(),"online":online}),
            offline,
        )
        .unwrap()
        .unwrap_err();
        assert!(error.message.contains("requires explicit online"));
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 0);
    }
    assert!(
        inspect("updates.available", json!({"path":"relative"}), false)
            .unwrap()
            .is_err()
    );
    assert!(
        inspect(
            "updates.available",
            json!({"path":"/missing.app","onlien":true}),
            false
        )
        .unwrap()
        .is_err()
    );
    let methods = macctl_providers::methods();
    let stage = methods
        .iter()
        .find(|m| m["method"] == "updates.stage")
        .unwrap();
    assert_eq!(stage["side_effect"], "staging_files");
    assert_eq!(stage["network"], true);
    assert_eq!(stage["background"], false);
}
