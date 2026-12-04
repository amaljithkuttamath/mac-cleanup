use crate::*;
use macctl_core::PathValue;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{BufReader, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn fingerprint(p: &Path) -> Result<Value> {
    let m = fs::symlink_metadata(p).map_err(ApiError::io)?;
    if m.file_type().is_symlink() {
        return Err(ApiError::invalid("symlink targets are excluded"));
    }
    Ok(
        json!({"device":m.dev(),"inode":m.ino(),"size":m.len(),"mtime":m.mtime(),"mtime_nsec":m.mtime_nsec(),"ctime":m.ctime(),"ctime_nsec":m.ctime_nsec(),"uid":m.uid(),"mode":m.mode()}),
    )
}
pub(crate) fn no_symlinks(p: &Path) -> Result<()> {
    if !p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(ApiError::invalid(
            "absolute path without parent traversal required",
        ));
    }
    for a in p.ancestors() {
        if fs::symlink_metadata(a)
            .map_err(ApiError::io)?
            .file_type()
            .is_symlink()
        {
            return Err(ApiError::invalid("symlink traversal excluded"));
        }
    }
    Ok(())
}
pub(crate) fn file(p: &Path) -> Result<File> {
    no_symlinks(p)?;
    let metadata = fs::symlink_metadata(p).map_err(ApiError::io)?;
    if !metadata.is_file() {
        return Err(ApiError::invalid("content reads require regular files"));
    }
    #[cfg(target_os = "macos")]
    if std::os::macos::fs::MetadataExt::st_flags(&metadata) & 0x40000000 != 0 {
        return Err(ApiError::new(
            "CLOUD_PLACEHOLDER",
            "Dataless file excluded without hydrating content",
            7,
        ));
    }
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p)
        .map_err(ApiError::io)
}
pub(crate) fn digest(p: &Path, budget: &mut u64) -> Result<String> {
    let before = fingerprint(p)?;
    let f = file(p)?;
    let m = f.metadata().map_err(ApiError::io)?;
    #[cfg(target_os = "macos")]
    if std::os::macos::fs::MetadataExt::st_flags(&m) & 0x40000000 != 0 {
        return Err(ApiError::new(
            "CLOUD_PLACEHOLDER",
            "Dataless file excluded; content hydration is not authorized",
            7,
        ));
    }
    if !m.is_file() {
        return Err(ApiError::invalid("regular file required"));
    }
    if m.len() > *budget {
        return Err(ApiError::new(
            "BUDGET_EXCEEDED",
            "content byte budget exhausted",
            3,
        ));
    }
    let mut h = Sha256::new();
    let mut reader = BufReader::new(f);
    let mut buf = [0u8; 65536];
    loop {
        let n = reader.read(&mut buf).map_err(ApiError::io)?;
        if n == 0 {
            break;
        }
        if n as u64 > *budget {
            return Err(ApiError::new(
                "BUDGET_EXCEEDED",
                "content byte budget exhausted",
                3,
            ));
        }
        *budget -= n as u64;
        h.update(&buf[..n]);
    }
    if fingerprint(p)? != before {
        return Err(ApiError::new("PLAN_STALE", "file changed while reading", 5));
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
pub(crate) fn equal(a: &Path, b: &Path, budget: &mut u64) -> Result<bool> {
    let mut a = file(a)?;
    let mut b = file(b)?;
    let mut x = [0; 65536];
    let mut y = [0; 65536];
    loop {
        let n = a.read(&mut x).map_err(ApiError::io)?;
        let m = b.read(&mut y).map_err(ApiError::io)?;
        let cost = (n + m) as u64;
        if cost > *budget {
            return Err(ApiError::new(
                "BUDGET_EXCEEDED",
                "comparison byte budget exhausted",
                3,
            ));
        }
        *budget -= cost;
        if n != m || x[..n] != y[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}
#[derive(Default)]
pub(crate) struct Walk {
    pub files: Vec<PathBuf>,
    pub errors: Vec<Value>,
    pub visited: usize,
    pub truncated: bool,
}
pub(crate) fn walk(roots: &[PathBuf], max: usize) -> Walk {
    let mut w = Walk::default();
    let mut stack: Vec<(PathBuf, Option<u64>)> =
        roots.iter().rev().map(|p| (p.clone(), None)).collect();
    let mut seen = HashSet::new();
    while let Some((p, device)) = stack.pop() {
        if w.visited >= max {
            w.truncated = true;
            break;
        }
        w.visited += 1;
        if let Err(e) = no_symlinks(&p) {
            w.errors
                .push(json!({"path":PathValue::from_path(&p),"code":e.code}));
            continue;
        }
        let m = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                w.errors
                    .push(json!({"path":PathValue::from_path(&p),"error":e.to_string()}));
                continue;
            }
        };
        if device.is_some_and(|d| d != m.dev()) {
            continue;
        }
        if !seen.insert((m.dev(), m.ino())) {
            continue;
        }
        if m.is_file() {
            #[cfg(target_os = "macos")]
            if std::os::macos::fs::MetadataExt::st_flags(&m) & 0x40000000 != 0 {
                w.errors.push(
                    json!({"path":PathValue::from_path(&p),"code":"CLOUD_PLACEHOLDER_EXCLUDED"}),
                );
                continue;
            }
            if !p.to_string_lossy().ends_with(".icloud") {
                w.files.push(p)
            }
            continue;
        }
        if !m.is_dir() {
            continue;
        }
        match fs::read_dir(&p) {
            Ok(rd) => {
                let mut children = Vec::new();
                for entry in rd {
                    match entry {
                        Ok(e) => {
                            children.push(e.path());
                            if children.len() + stack.len() + w.visited >= max {
                                w.truncated = true;
                                break;
                            }
                        }
                        Err(e) => w
                            .errors
                            .push(json!({"path":PathValue::from_path(&p),"error":e.to_string()})),
                    }
                }
                children.sort();
                stack.extend(children.into_iter().rev().map(|c| (c, Some(m.dev()))));
            }
            Err(e) => w
                .errors
                .push(json!({"path":PathValue::from_path(&p),"error":e.to_string()})),
        }
    }
    w.files.sort();
    w
}
const CATEGORIES: &[(&str, &str, &str)] = &[
    (
        "cleanup.caches",
        "Library/Caches",
        "Application cache; owning app activity requires verification",
    ),
    (
        "cleanup.logs",
        "Library/Logs",
        "Diagnostic logs; retain evidence needed for troubleshooting",
    ),
    (
        "cleanup.downloads",
        "Downloads",
        "User downloads; age alone does not establish disposability",
    ),
    (
        "cleanup.temporary",
        "Library/Caches/TemporaryItems",
        "User temporary items; application inactivity and explicit selection required",
    ),
    (
        "cleanup.installers",
        "Downloads",
        "Installer image/package candidates need explicit filename and ownership review; age alone never authorizes removal",
    ),
    (
        "developer.xcode.derived-data",
        "Library/Developer/Xcode/DerivedData",
        "Rebuildable Xcode outputs; next build is slower",
    ),
    (
        "developer.xcode.archives",
        "Library/Developer/Xcode/Archives",
        "Release archives; not disposable cache",
    ),
    (
        "developer.simulator.devices",
        "Library/Developer/CoreSimulator/Devices",
        "Simulator user data; not disposable cache",
    ),
    (
        "developer.npm.cache",
        ".npm/_cacache",
        "npm package cache; may be required offline",
    ),
    (
        "developer.pip.cache",
        "Library/Caches/pip",
        "pip download and wheel cache",
    ),
    (
        "developer.cargo.cache",
        ".cargo/registry/cache",
        "Cargo package archives; may be required offline",
    ),
    (
        "developer.cargo.sources",
        ".cargo/registry/src",
        "Offline package sources; separate from build output",
    ),
];
pub(crate) fn categories() -> Value {
    json!({"items":CATEGORIES.iter().map(|(id,p,r)|json!({"id":id,"relative_path":p,"reason":r,"automatic_eligible":false})).collect::<Vec<_>>()})
}
pub(crate) fn inventory(o: &InspectOptions, developer: bool) -> Result<Value> {
    let h = o.home()?;
    let mut items = Vec::new();
    for (id, relative, reason) in CATEGORIES
        .iter()
        .filter(|(id, _, _)| id.starts_with(if developer { "developer." } else { "cleanup." }))
    {
        let p = h.join(relative);
        let state = match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => "excluded_symlink",
            Ok(_) => "available",
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "absent",
            Err(_) => "permission_required",
        };
        let c = crate::classify(&p, &h).unwrap_or_else(|| json!({}));
        items.push(json!({"category":id,"path":PathValue::from_path(&p),"availability":state,"automatic_eligible":state=="available"&&c["automatic_eligible"]==true,"in_use":c["in_use"],"risk":c["risk"],"regenerable":c["regenerable"],"provider_guard":c["provider_guard"],"reason":reason,"supported_actions":if id.contains("archives")||id.contains("devices")||id.contains("sources"){vec![]}else{vec!["files.trash"]}}));
    }
    let containers = if developer {
        crate::platform::containers()
    } else {
        Value::Null
    };
    Ok(
        json!({"items":items,"containers":containers,"coverage":"known_user_locations","ownership":"review_required"}),
    )
}
pub(crate) fn storage_files(o: &InspectOptions, method: &str) -> Result<Value> {
    if o.roots.is_empty() {
        return Err(ApiError::invalid("explicit roots required"));
    }
    let w = walk(&o.roots, o.max_entries);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let cutoff = now.saturating_sub(o.older_than_days.saturating_mul(86400));
    let mut rows = Vec::new();
    for p in &w.files {
        let m = fs::metadata(p).map_err(ApiError::io)?;
        if (method == "storage.large" && m.len() >= o.min_bytes)
            || (method == "storage.old" && m.mtime().max(0) as u64 <= cutoff)
        {
            rows.push(json!({"path":PathValue::from_path(p),"logical_bytes":m.len(),"allocated_bytes":m.blocks()*512,"modified_unix":m.mtime(),"automatic_eligible":false}))
        }
    }
    rows.sort_by(|a, b| {
        b["logical_bytes"]
            .as_u64()
            .cmp(&a["logical_bytes"].as_u64())
    });
    let total = rows.len();
    rows.truncate(o.limit);
    Ok(
        json!({"items":rows,"matched":total,"visited":w.visited,"coverage":if w.truncated||!w.errors.is_empty(){"partial"}else{"complete"},"errors":w.errors,"truncated":w.truncated||total>o.limit}),
    )
}
pub(crate) fn duplicates(o: &InspectOptions) -> Result<Value> {
    if o.roots.is_empty() {
        return Err(ApiError::invalid(
            "explicit roots required for content reads",
        ));
    }
    let w = walk(&o.roots, o.max_entries);
    let mut errors = w.errors;
    let mut sizes: BTreeMap<u64, Vec<PathBuf>> = BTreeMap::new();
    for p in w.files {
        match fs::metadata(&p) {
            Ok(m) => sizes.entry(m.len()).or_default().push(p),
            Err(e) => errors.push(json!({"path":PathValue::from_path(&p),"error":e.to_string()})),
        }
    }
    let mut budget = o.max_bytes;
    let mut groups = Vec::new();
    let mut truncated = w.truncated;
    for (size, paths) in sizes.into_iter().filter(|(_, v)| v.len() > 1) {
        let mut hashes: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for p in paths {
            match digest(&p, &mut budget) {
                Ok(h) => hashes.entry(h).or_default().push(p),
                Err(e) => {
                    truncated |= e.code == "BUDGET_EXCEEDED";
                    errors.push(json!({"path":PathValue::from_path(&p),"code":e.code}));
                }
            }
        }
        for (hash, members) in hashes.into_iter().filter(|(_, v)| v.len() > 1) {
            let keeper = &members[0];
            let mut verified =
                vec![json!({"path":PathValue::from_path(keeper),"identity":fingerprint(keeper)?})];
            for p in &members[1..] {
                match equal(keeper, p, &mut budget) {
                    Ok(true) => verified
                        .push(json!({"path":PathValue::from_path(p),"identity":fingerprint(p)?})),
                    Ok(false) => {}
                    Err(e) => {
                        truncated = true;
                        errors.push(json!({"code":e.code}));
                    }
                }
            }
            if verified.len() > 1 {
                groups.push(json!({"id":format!("sha256:{hash}"),"sha256":hash,"logical_bytes_each":size,"members":verified,"suggested_keeper":PathValue::from_path(keeper),"verification":"sha256_and_byte_comparison","automatic_eligible":false}));
            }
        }
    }
    let count = groups.len();
    groups.truncate(o.limit);
    Ok(
        json!({"groups":groups,"group_count":count,"bytes_read":o.max_bytes-budget,"errors":errors,"coverage":if truncated||!errors.is_empty(){"partial"}else{"complete"},"truncated":truncated||count>o.limit,"hardlinks":"collapsed_by_device_and_inode","cloud_placeholders":"excluded"}),
    )
}
pub(crate) fn plist(p: &Path) -> Result<Value> {
    no_symlinks(p)?;
    if fs::metadata(p).map_err(ApiError::io)?.len() > 1024 * 1024 {
        return Err(ApiError::invalid("plist exceeds 1 MiB"));
    }
    let out = crate::platform::run(
        "/usr/bin/plutil",
        &[
            "-convert".into(),
            "json".into(),
            "-o".into(),
            "-".into(),
            p.to_str()
                .ok_or_else(|| ApiError::invalid("native plist command requires UTF-8 path"))?
                .to_owned(),
        ],
        5,
    )?;
    serde_json::from_str(&out).map_err(|e| ApiError::invalid(format!("invalid plist: {e}")))
}
pub(crate) fn app(p: &Path, h: &Path) -> Result<Value> {
    no_symlinks(p)?;
    if p.extension().is_none_or(|s| s != "app") {
        return Err(ApiError::invalid("application bundle (.app) required"));
    }
    let info = plist(&p.join("Contents/Info.plist"))?;
    let id = info["CFBundleIdentifier"]
        .as_str()
        .ok_or_else(|| ApiError::invalid("bundle identifier missing"))?;
    if !valid_id(id) {
        return Err(ApiError::invalid("invalid bundle identifier"));
    }
    let mut components = vec![
        json!({"component":"bundle","path":PathValue::from_path(p),"ownership":"bundle","selected_by_default":true}),
    ];
    for (kind, rel, default) in [
        ("cache", format!("Library/Caches/{id}"), false),
        (
            "preferences",
            format!("Library/Preferences/{id}.plist"),
            false,
        ),
        (
            "support",
            format!("Library/Application Support/{id}"),
            false,
        ),
        ("container", format!("Library/Containers/{id}"), false),
    ] {
        let path = h.join(rel);
        if path.exists() {
            components.push(json!({"component":kind,"path":PathValue::from_path(&path),"ownership":"exact_bundle_identifier_association","selected_by_default":default,"requires_review":true}));
        }
    }
    Ok(
        json!({"id":format!("app:{}",fingerprint(p)?["inode"]),"path":PathValue::from_path(p),"bundle_id":id,"version":info["CFBundleShortVersionString"],"executable":info["CFBundleExecutable"],"components":components,"shared_groups":"excluded","helpers":"excluded_without_ownership_evidence","user_documents":"excluded","running":crate::platform::running(&[p.to_string_lossy().into_owned()])?,"managed_installation":p.to_string_lossy().contains("/Caskroom/")}),
    )
}
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() < 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !id.contains("..")
}
pub(crate) fn apps(o: &InspectOptions, method: &str) -> Result<Value> {
    let h = o.home()?;
    if method == "apps.inspect" {
        return app(
            o.path
                .as_deref()
                .ok_or_else(|| ApiError::invalid("path required"))?,
            &h,
        );
    }
    if method == "apps.leftovers" {
        let id =
            o.id.as_deref()
                .ok_or_else(|| ApiError::invalid("id (exact bundle identifier) required"))?;
        if !valid_id(id) {
            return Err(ApiError::invalid("invalid bundle identifier"));
        }
        let mut items = Vec::new();
        for rel in [
            format!("Library/Caches/{id}"),
            format!("Library/Preferences/{id}.plist"),
            format!("Library/Application Support/{id}"),
            format!("Library/Containers/{id}"),
        ] {
            let p = h.join(rel);
            if p.exists() {
                items.push(json!({"path":PathValue::from_path(&p),"ownership":"association_only","automatic_eligible":false}))
            }
        }
        return Ok(
            json!({"items":items,"bundle_id":id,"absence_of_owner":"not_proven","shared_groups":"excluded"}),
        );
    }
    let roots = if o.roots.is_empty() {
        vec![PathBuf::from("/Applications"), h.join("Applications")]
    } else {
        o.roots.clone()
    };
    let mut items = Vec::new();
    let mut errors = Vec::new();
    let mut seen = 0;
    let started = std::time::Instant::now();
    let mut timed_out = false;
    'roots: for root in roots {
        match fs::read_dir(&root) {
            Ok(rd) => {
                for e in rd.take(o.max_entries.saturating_sub(seen)) {
                    if started.elapsed() > std::time::Duration::from_secs(30) {
                        timed_out = true;
                        errors.push(json!({"code":"BUDGET_EXCEEDED"}));
                        break 'roots;
                    }
                    seen += 1;
                    match e {
                        Ok(e) if e.path().extension().is_some_and(|s| s == "app") => {
                            match app(&e.path(), &h) {
                                Ok(a) => items.push(a),
                                Err(e) => errors.push(json!({"code":e.code,"message":e.message})),
                            }
                        }
                        Ok(_) => {}
                        Err(e) => errors.push(json!({"error":e.to_string()})),
                    }
                }
            }
            Err(e) => {
                errors.push(json!({"path":PathValue::from_path(&root),"error":e.to_string()}))
            }
        }
    }
    items.sort_by(|a, b| {
        a["path"]["display"]
            .as_str()
            .cmp(&b["path"]["display"].as_str())
    });
    let count = items.len();
    items.truncate(o.limit);
    Ok(
        json!({"items":items,"errors":errors,"coverage":"top_level_application_bundles","truncated":timed_out||count>o.limit||seen>=o.max_entries}),
    )
}
// Privacy has a separate strict option schema so date ranges cannot be silently ignored.
#[path = "privacy.rs"]
pub(crate) mod privacy;
pub(crate) use privacy::{
    inspect as privacy_inspect, paths as privacy_paths, schema as privacy_schema,
};
