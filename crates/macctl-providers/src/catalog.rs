use crate::*;
use macctl_core::PathValue;
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::MetadataExt,
    time::{Duration, Instant},
};
// (section, identifier, user-relative path, consequence). No entry grants automatic deletion authority.
const LOCATIONS: &[(&str, &str, &str, &str)] = &[
    (
        "developer",
        "developer.homebrew",
        "Library/Caches/Homebrew",
        "Downloaded packages; reinstalling may require network access",
    ),
    (
        "developer",
        "developer.yarn",
        "Library/Caches/Yarn",
        "Downloaded packages; close build tools first",
    ),
    (
        "developer",
        "developer.pnpm",
        "Library/pnpm/store",
        "Shared package store; builds may need downloads afterward",
    ),
    (
        "developer",
        "developer.uv",
        ".cache/uv",
        "Python package/build cache; offline environments may need it",
    ),
    (
        "developer",
        "developer.poetry",
        "Library/Caches/pypoetry",
        "Includes package and virtual environment data; inspect before removal",
    ),
    (
        "developer",
        "developer.bun",
        ".bun/install/cache",
        "Downloaded packages",
    ),
    (
        "developer",
        "developer.go",
        "Library/Caches/go-build",
        "Go build outputs; next compilation takes longer",
    ),
    (
        "developer",
        "developer.gradle",
        ".gradle/caches",
        "Gradle dependencies and build caches",
    ),
    (
        "developer",
        "developer.maven",
        ".m2/repository",
        "May contain locally installed artifacts that cannot be downloaded",
    ),
    (
        "developer",
        "developer.cocoapods",
        "Library/Caches/CocoaPods",
        "Downloaded CocoaPods artifacts",
    ),
    (
        "developer",
        "developer.swiftpm",
        "Library/Caches/org.swift.swiftpm",
        "Swift package cache",
    ),
    (
        "developer",
        "developer.xcode.device-support",
        "Library/Developer/Xcode/iOS DeviceSupport",
        "Symbols for debugging devices; may be needed for older OS versions",
    ),
    (
        "developer",
        "developer.xcode.documentation",
        "Library/Developer/Xcode/DocumentationCache",
        "Offline documentation",
    ),
    (
        "developer",
        "developer.vscode.cache",
        "Library/Application Support/Code/Cache",
        "Close Visual Studio Code before clearing",
    ),
    (
        "developer",
        "developer.vscode.cached-data",
        "Library/Application Support/Code/CachedData",
        "Close Visual Studio Code before clearing",
    ),
    (
        "developer",
        "developer.jetbrains",
        "Library/Caches/JetBrains",
        "Close JetBrains IDEs before clearing",
    ),
    (
        "ai",
        "ai.ollama.models",
        ".ollama/models",
        "Local models and custom models; may require large downloads or be irreplaceable",
    ),
    (
        "ai",
        "ai.huggingface.models",
        ".cache/huggingface/hub",
        "Shared model/dataset cache; applications may need these offline",
    ),
    (
        "ai",
        "ai.lmstudio.models",
        ".lmstudio/models",
        "Local models; custom models may be irreplaceable",
    ),
    (
        "ai",
        "ai.lmstudio.legacy-models",
        ".cache/lm-studio/models",
        "Legacy local model store",
    ),
    (
        "ai",
        "ai.ollama.logs",
        ".ollama/logs",
        "Diagnostic logs; preserve evidence needed for troubleshooting",
    ),
    (
        "ai",
        "ai.cursor.cache",
        "Library/Application Support/Cursor/Cache",
        "Close Cursor before clearing; projects and chat data excluded",
    ),
    (
        "mail",
        "mail.downloads",
        "Library/Containers/com.apple.mail/Data/Library/Mail Downloads",
        "Downloaded attachment copies; preserve edited attachments and close Mail",
    ),
    (
        "mail",
        "mail.legacy-downloads",
        "Library/Mail Downloads",
        "Legacy downloaded attachment copies; preserve edits and close Mail",
    ),
    (
        "backups",
        "backups.ios",
        "Library/Application Support/MobileSync/Backup",
        "Device backups may be the only recovery copy; review individual backups",
    ),
];
pub(crate) fn specialized(o: &InspectOptions) -> Result<Value> {
    let home = o.home()?;
    crate::files::no_symlinks(&home)?;
    if o.sections
        .iter()
        .any(|s| !["developer", "ai", "mail", "backups"].contains(&s.as_str()))
    {
        return Err(ApiError::invalid("sections: developer, ai, mail, backups"));
    }
    let mut items = Vec::new();
    for (section, id, relative, consequence) in LOCATIONS {
        if !o.sections.is_empty() && !o.sections.iter().any(|s| s == section) {
            continue;
        }
        let path = home.join(relative);
        let availability = match fs::symlink_metadata(&path) {
            Ok(_) => {
                if crate::files::no_symlinks(&path).is_ok() {
                    "available"
                } else {
                    "excluded_symlink"
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "absent",
            Err(_) => "permission_required",
        };
        items.push(json!({"category":id,"section":section,"path":PathValue::from_path(&path),"availability":availability,"consequence":consequence,"automatic_eligible":false,"activity":"unknown","requires_activity_acknowledgment":true}));
    }
    Ok(
        json!({"items":items,"coverage":"known_user_locations","credentials_and_chat_history":"excluded","selection":"none_by_default"}),
    )
}
pub(crate) fn projects(o: &InspectOptions) -> Result<Value> {
    if o.roots.is_empty() {
        return Err(ApiError::invalid("Explicit project roots required"));
    }
    let names = [
        "node_modules",
        ".next",
        ".turbo",
        "target",
        ".build",
        ".venv",
        "venv",
        "__pycache__",
        "Pods",
        "vendor",
    ];
    let mut stack = Vec::new();
    let mut seen = HashSet::new();
    let mut count = 0;
    let mut items = Vec::new();
    let mut errors = Vec::new();
    let mut partial = false;
    let start = Instant::now();
    for root in &o.roots {
        crate::files::no_symlinks(root)?;
        let m = fs::symlink_metadata(root).map_err(ApiError::io)?;
        if !m.is_dir() {
            return Err(ApiError::invalid("Project roots must be directories"));
        }
        stack.push((root.clone(), m.dev(), true));
    }
    while let Some((p, dev, is_root)) = stack.pop() {
        if count >= o.max_entries || start.elapsed() > Duration::from_secs(10) {
            partial = true;
            break;
        }
        count += 1;
        let m = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                partial = true;
                errors.push(json!({"path":PathValue::from_path(&p),"error":e.to_string()}));
                continue;
            }
        };
        if !m.is_dir()
            || m.file_type().is_symlink()
            || m.dev() != dev
            || !seen.insert((m.dev(), m.ino()))
        {
            continue;
        }
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !is_root && (names.contains(&name) || name.starts_with("cmake-build-")) {
            items.push(json!({"path":PathValue::from_path(&p),"artifact":name,"project":PathValue::from_path(p.parent().unwrap()),"modified_unix":m.mtime(),"automatic_eligible":false,"activity":"unknown","consequence":"May contain local-only packages, environments or generated work. Close project tools and review before removal."}));
            if items.len() >= o.limit {
                partial = true;
                break;
            }
            continue;
        }
        if name == ".git" || name.ends_with(".app") {
            continue;
        }
        if crate::files::no_symlinks(&p).is_err() {
            partial = true;
            continue;
        }
        match fs::read_dir(&p) {
            Ok(rd) => {
                for e in rd {
                    if count + stack.len() >= o.max_entries {
                        partial = true;
                        break;
                    }
                    match e {
                        Ok(e) => stack.push((e.path(), dev, false)),
                        Err(e) => {
                            partial = true;
                            errors.push(json!({"error":e.to_string()}));
                        }
                    }
                }
            }
            Err(e) => {
                partial = true;
                errors.push(json!({"path":PathValue::from_path(&p),"error":e.to_string()}));
            }
        }
    }
    Ok(
        json!({"items":items,"visited":count,"errors":errors,"coverage":if partial{"partial"}else{"complete"},"selection":"none_by_default"}),
    )
}
pub(crate) fn orphans(o: &InspectOptions) -> Result<Value> {
    let home = o.home()?;
    let roots = if o.roots.is_empty() {
        vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            home.join("Applications"),
        ]
    } else {
        o.roots.clone()
    };
    let mut installed = HashSet::new();
    let mut stack = roots.clone();
    let mut visited = 0;
    let mut errors = Vec::new();
    let mut partial = false;
    let start = Instant::now();
    while let Some(p) = stack.pop() {
        if visited >= o.max_entries || start.elapsed() > Duration::from_secs(10) {
            partial = true;
            break;
        }
        visited += 1;
        match fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                partial = true;
                errors.push(json!({"path":PathValue::from_path(&p),"error":e.to_string()}));
                continue;
            }
            Ok(_) => {}
        }
        if let Err(e) = crate::files::no_symlinks(&p) {
            partial = true;
            errors.push(json!({"path":PathValue::from_path(&p),"error":e.message}));
            continue;
        }
        if p.extension().is_some_and(|s| s == "app") {
            match crate::files::plist(&p.join("Contents/Info.plist")) {
                Ok(v) => {
                    if let Some(id) = v["CFBundleIdentifier"].as_str() {
                        installed.insert(id.to_owned());
                    }
                }
                Err(e) => {
                    partial = true;
                    errors.push(json!({"path":PathValue::from_path(&p),"error":e.message}));
                }
            }
            continue;
        }
        if p.is_dir() {
            match fs::read_dir(&p) {
                Ok(rd) => {
                    for entry in rd {
                        if stack.len() + visited >= o.max_entries {
                            partial = true;
                            break;
                        }
                        match entry {
                            Ok(e) => {
                                if e.path().is_dir() {
                                    stack.push(e.path());
                                }
                            }
                            Err(e) => {
                                partial = true;
                                errors.push(
                                    json!({"path":PathValue::from_path(&p),"error":e.to_string()}),
                                );
                            }
                        }
                    }
                }
                Err(e) => {
                    partial = true;
                    errors.push(json!({"path":PathValue::from_path(&p),"error":e.to_string()}));
                }
            }
        }
    }
    let mut items = Vec::new();
    for (dir, suffix) in [
        ("Library/Caches", ""),
        ("Library/Preferences", ".plist"),
        ("Library/Application Support", ""),
        ("Library/Containers", ""),
    ] {
        let root = home.join(dir);
        match fs::symlink_metadata(&root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                partial = true;
                errors.push(json!({"path":PathValue::from_path(&root),"error":e.to_string()}));
                continue;
            }
            Ok(_) => {}
        }
        if crate::files::no_symlinks(&root).is_err() {
            partial = true;
            continue;
        }
        match fs::read_dir(&root) {
            Ok(rd) => {
                for e in rd {
                    if visited >= o.max_entries
                        || items.len() >= o.limit
                        || start.elapsed() > Duration::from_secs(15)
                    {
                        partial = true;
                        break;
                    }
                    visited += 1;
                    let e = match e {
                        Ok(e) => e,
                        Err(_) => {
                            partial = true;
                            continue;
                        }
                    };
                    let name = e.file_name().to_string_lossy().into_owned();
                    let Some(id) = name.strip_suffix(suffix) else {
                        continue;
                    };
                    if !crate::files::valid_id(id)
                        || !id.contains('.')
                        || id.starts_with("com.apple.")
                        || installed.contains(id)
                        || crate::files::no_symlinks(&e.path()).is_err()
                    {
                        continue;
                    }
                    items.push(json!({"path":PathValue::from_path(&e.path()),"bundle_id":id,"ownership":"unverified_candidate","automatic_eligible":false,"reason":"No matching bundle found in scanned application roots; app may exist elsewhere or use a different identifier"}));
                }
            }
            Err(e) => {
                partial = true;
                errors.push(json!({"path":PathValue::from_path(&root),"error":e.to_string()}));
            }
        }
    }
    Ok(
        json!({"items":items,"application_roots":roots,"installed_bundle_ids":installed.len(),"coverage":if partial{"partial"}else{"scoped_application_roots"},"errors":errors,"absence_of_owner":"not_proven","selection":"none_by_default"}),
    )
}
pub(crate) fn trash_volumes(o: &InspectOptions) -> Result<Value> {
    let home = o.home()?;
    let mut roots = vec![home.join(".Trash")];
    let mut errors = Vec::new();
    let mut partial = false;
    let mut visited = 0;
    let volumes = if o.roots.is_empty() {
        let mut volumes = Vec::new();
        match fs::read_dir("/Volumes") {
            Ok(rd) => {
                for entry in rd {
                    if volumes.len() >= 100 {
                        partial = true;
                        break;
                    }
                    match entry {
                        Ok(e) => volumes.push(e.path()),
                        Err(e) => errors.push(json!({"path":"/Volumes","error":e.to_string()})),
                    }
                }
            }
            Err(e) => errors.push(json!({"path":"/Volumes","error":e.to_string()})),
        }
        volumes
    } else {
        o.roots.clone()
    };
    for volume in volumes {
        roots.push(
            volume
                .join(".Trashes")
                .join(unsafe { libc::getuid() }.to_string()),
        );
    }
    let mut items = Vec::new();
    for root in roots {
        match fs::symlink_metadata(&root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                partial = true;
                errors.push(json!({"path":PathValue::from_path(&root),"error":e.to_string()}));
                continue;
            }
            Ok(_) => {}
        }
        if let Err(e) = crate::files::no_symlinks(&root) {
            errors.push(json!({"path":PathValue::from_path(&root),"error":e.message}));
            continue;
        }
        match fs::read_dir(&root) {
            Ok(rd) => {
                for e in rd {
                    if items.len() >= o.limit || visited >= o.max_entries {
                        partial = true;
                        break;
                    }
                    visited += 1;
                    match e {
                        Ok(e) => {
                            let p = e.path();
                            match fs::symlink_metadata(&p) {
                                Ok(m)
                                    if m.uid() == unsafe { libc::getuid() }
                                        && !m.file_type().is_symlink() =>
                                {
                                    items.push(json!({"path":PathValue::from_path(&p),"trash_root":PathValue::from_path(&root),"logical_bytes":if m.is_file(){Some(m.len())}else{None},"kind":if m.is_dir(){"directory"}else{"file"},"original_path":"unknown","automatic_eligible":false}));
                                }
                                Ok(_) => {}
                                Err(e) => errors.push(
                                    json!({"path":PathValue::from_path(&p),"error":e.to_string()}),
                                ),
                            }
                        }
                        Err(e) => errors.push(json!({"error":e.to_string()})),
                    }
                }
            }
            Err(e) => {
                errors.push(json!({"path":PathValue::from_path(&root),"error":e.to_string()}))
            }
        }
    }
    Ok(
        json!({"items":items,"coverage":if partial||!errors.is_empty(){"partial"}else{"accessible_user_trash_roots"},"errors":errors,"mail_trash":"not_included"}),
    )
}
