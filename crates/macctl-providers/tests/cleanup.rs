use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
fn file(home: &Path, name: &str) -> PathBuf {
    let p = home.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, vec![1; 8192]).unwrap();
    p
}
fn inspect(home: &Path) -> Value {
    macctl_providers::inspect(
        "cleanup.inspect",
        json!({"home":home,"include_shared":false,"include_external_trash":false}),
        true,
    )
    .unwrap()
    .unwrap()
}
#[test]
fn scopes_distinguish_trash_mail_backups_and_regenerable_data() {
    let tmp = tempfile::tempdir().unwrap();
    let h = tmp.path().canonicalize().unwrap();
    let entries = [
        ("system", "Library/Caches/com.example/files/cache"),
        ("xcode", "Library/Developer/Xcode/DerivedData/Project/build"),
        ("mail", "Library/Mail Downloads/attachment"),
        ("trash", ".Trash/old-file"),
        (
            "backups",
            "Library/Application Support/MobileSync/Backup/device/data",
        ),
    ];
    let mut expected = 0;
    for (_, f) in entries {
        expected += fs::metadata(file(&h, f)).unwrap().blocks() * 512;
    }
    for name in [
        "Downloads/keep.pdf",
        "Library/Mail/V10/message.emlx",
        "Library/Developer/Xcode/Archives/keep.xcarchive/data",
        "Library/Developer/CoreSimulator/Devices/keep/userdata",
    ] {
        file(&h, name);
    }
    let data = inspect(&h);
    assert_eq!(data["coverage"], "complete");
    assert_eq!(data["selection"], "none_by_default");
    assert_eq!(data["measured_bytes"], expected);
    assert_eq!(data["reviewable_bytes"], expected);
    for (id, _) in entries {
        let g = data["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == id)
            .unwrap();
        let rows = g["items"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]["action"],
            if id == "trash" {
                "cleanup.purge"
            } else {
                "cleanup.trash"
            }
        );
    }
}
#[test]
fn unreadable_or_replaced_locations_do_not_look_empty_and_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let h = tmp.path().canonicalize().unwrap();
    file(&h, "Documents/keep");
    fs::create_dir_all(h.join("Library")).unwrap();
    std::os::unix::fs::symlink(h.join("Documents"), h.join("Library/Logs")).unwrap();
    let data = inspect(&h);
    assert_eq!(data["coverage"], "partial");
    assert_eq!(data["error_count"], 1);
    assert_eq!(data["measured_bytes"], 0);
    assert_eq!(data["reviewable_bytes"], 0);
}
#[test]
fn reviewed_cleanup_cannot_expand_to_downloads_whole_cache_root_or_permanent_deletion() {
    let tmp = tempfile::tempdir().unwrap();
    let h = tmp.path().canonicalize().unwrap();
    let cache = file(&h, "Library/Caches/cache.bin");
    let personal = file(&h, "Downloads/keep.pdf");
    let opts = json!({"home":h,"acknowledge_activity_unknown":true});
    let intents =
        macctl_providers::prepare("cleanup.trash", cache.to_str().unwrap(), opts.clone()).unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].kind, "files.trash");
    assert_eq!(intents[0].params["acknowledge_activity_unknown"], true);
    let trash_file = file(&h, ".Trash/selected");
    let purge =
        macctl_providers::prepare("cleanup.purge", trash_file.to_str().unwrap(), opts.clone())
            .unwrap();
    assert_eq!(purge[0].kind, "trash.purge");
    assert!(
        macctl_providers::prepare("cleanup.purge", personal.to_str().unwrap(), opts.clone())
            .is_err()
    );
    assert!(
        macctl_providers::prepare(
            "cleanup.purge",
            trash_file.to_str().unwrap(),
            json!({"home":h})
        )
        .is_err()
    );
    assert!(cache.exists());
    for p in [personal, h.join("Library/Caches")] {
        assert!(
            macctl_providers::prepare("cleanup.trash", p.to_str().unwrap(), opts.clone()).is_err()
        );
    }
    assert!(
        macctl_providers::prepare(
            "cleanup.trash",
            cache.to_str().unwrap(),
            json!({"home":h,"mode":"delete","acknowledge_activity_unknown":true})
        )
        .is_err()
    );
    assert!(
        macctl_providers::prepare("cleanup.trash", cache.to_str().unwrap(), json!({"home":h}))
            .is_err()
    );
}
