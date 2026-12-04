use crate::*;
use macctl_core::{ActionBackend, ActionSpec, Intent, PathValue};
use serde::Deserialize;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
#[derive(Default)]
pub struct Providers {
    pub offline: bool,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    home: Option<PathBuf>,
    source: Option<PathBuf>,
    owner_bundle: Option<PathBuf>,
    #[serde(default)]
    components: Vec<String>,
    keeper: Option<PathBuf>,
    browser: Option<String>,
    profile: Option<String>,
    data_type: Option<String>,
    time_range: Option<String>,
    start_unix_ms: Option<i64>,
    end_unix_ms: Option<i64>,
    mode: Option<String>,
    #[serde(default)]
    acknowledge_activity_unknown: bool,
}
fn home(o: &Options) -> Result<PathBuf> {
    let p = o
        .home
        .clone()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| ApiError::invalid("home required"))?;
    crate::files::no_symlinks(&p)?;
    Ok(p)
}
fn intent(kind: &str, p: Option<&Path>, params: Value) -> Intent {
    Intent {
        kind: kind.into(),
        path: p.map(PathValue::from_path),
        destination: None,
        params,
    }
}
fn busy() -> ApiError {
    ApiError::new(
        "RESOURCE_BUSY",
        "Owning application or writer is active; quit it and create a fresh plan",
        6,
    )
}
fn stale() -> ApiError {
    ApiError::new(
        "PLAN_STALE",
        "Provider resource identity or precondition changed",
        5,
    )
}
fn guard(names: &[String]) -> Result<Value> {
    if crate::platform::running(names)? {
        return Err(busy());
    }
    Ok(json!({"process_names":names}))
}
fn uid() -> u32 {
    // SAFETY: getuid has no pointer arguments and does not mutate process state.
    unsafe { libc::getuid() }
}
pub fn prepare(kind: &str, target: &str, options: Value) -> Result<Vec<Intent>> {
    let allowed = option_keys(kind);
    if let Some(fields) = options.as_object()
        && let Some(key) = fields.keys().find(|k| !allowed.contains(&k.as_str()))
    {
        return Err(ApiError::invalid(format!(
            "option {key} is not supported by {kind}"
        )));
    }
    let o: Options = macctl_core::decode(options)?;
    match kind {
        "images.trash" => {
            let p = Path::new(target);
            let keeper = o
                .keeper
                .as_deref()
                .ok_or_else(|| ApiError::invalid("keeper absolute path required"))?;
            for image in [p, keeper] {
                if !image.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    [
                        "jpg", "jpeg", "png", "heic", "heif", "tiff", "tif", "webp", "bmp",
                    ]
                    .contains(&e.to_ascii_lowercase().as_str())
                }) {
                    return Err(ApiError::invalid("Supported image paths required"));
                }
            }
            let a = crate::files::fingerprint(p)?;
            let b = crate::files::fingerprint(keeper)?;
            if a["device"] == b["device"] && a["inode"] == b["inode"] {
                return Err(ApiError::invalid("keeper must be an independent file"));
            }
            let mut budget = 64 * 1024 * 1024;
            let hash = crate::files::digest(p, &mut budget)?;
            let keeper_hash = crate::files::digest(keeper, &mut budget)?;
            Ok(vec![intent(
                "files.trash",
                Some(p),
                json!({"provider_guard":{"keeper":PathValue::from_path(keeper),"keeper_identity":b,"keeper_sha256":keeper_hash,"target":PathValue::from_path(p),"target_identity":a,"sha256":hash,"review_consequence":"Images may differ in quality or content. The selected independent keeper is protected; visual similarity is not equivalence."}}),
            )])
        }
        "duplicates.trash" => {
            let p = Path::new(target);
            let keeper = o
                .keeper
                .as_deref()
                .ok_or_else(|| ApiError::invalid("keeper absolute path required"))?;
            crate::files::no_symlinks(p)?;
            crate::files::no_symlinks(keeper)?;
            let a = crate::files::fingerprint(p)?;
            let b = crate::files::fingerprint(keeper)?;
            if a["device"] == b["device"] && a["inode"] == b["inode"] {
                return Err(ApiError::invalid("keeper must be an independent file"));
            }
            let mut budget = 1024 * 1024 * 1024;
            let hash = crate::files::digest(p, &mut budget)?;
            if hash != crate::files::digest(keeper, &mut budget)?
                || !crate::files::equal(p, keeper, &mut budget)?
            {
                return Err(ApiError::invalid("selected files are not exact duplicates"));
            }
            Ok(vec![intent(
                "files.trash",
                Some(p),
                json!({"provider_guard":{"keeper":PathValue::from_path(keeper),"keeper_identity":b,"target":PathValue::from_path(p),"target_identity":a,"sha256":hash}}),
            )])
        }
        "cleanup.purge" => {
            let h = home(&o)?;
            let p = Path::new(target);
            crate::files::no_symlinks(p)?;
            let parent = p
                .parent()
                .ok_or_else(|| ApiError::invalid("Select a Trash entry"))?;
            let volume_trash = parent
                .strip_prefix("/Volumes")
                .ok()
                .is_some_and(|relative| {
                    let parts: Vec<_> = relative.components().collect();
                    parts.len() == 3
                        && parts[1].as_os_str() == ".Trashes"
                        && parts[2].as_os_str() == std::ffi::OsStr::new(&uid().to_string())
                });
            if (parent != h.join(".Trash") && !volume_trash)
                || !o.acknowledge_activity_unknown
                || fs::symlink_metadata(p).map_err(ApiError::io)?.uid() != uid()
            {
                return Err(ApiError::invalid(
                    "Select and acknowledge a current-user Trash entry",
                ));
            }
            Ok(vec![intent(
                "trash.purge",
                Some(p),
                json!({"acknowledge_activity_unknown":true}),
            )])
        }
        "cleanup.trash" | "cleanup.delete" | "developer.clean" => {
            let h = home(&o)?;
            let p = Path::new(target);
            crate::files::no_symlinks(p)?;
            if kind == "cleanup.trash" && o.acknowledge_activity_unknown {
                if o.mode.as_deref().is_some_and(|v| v != "trash") {
                    return Err(ApiError::invalid("Reviewed cleanup moves items to Trash"));
                }
                let group = crate::cleanup::reviewed_group(&h, p).ok_or_else(|| {
                    ApiError::invalid("Select an immediate item in a supported cleanup location")
                })?;
                if fs::symlink_metadata(p).map_err(ApiError::io)?.uid() != uid() {
                    return Err(ApiError::invalid(
                        "Only items owned by the current user can be moved",
                    ));
                }
                let mut names: Vec<String> = match group {
                    "mail" => vec!["Mail".into()],
                    "xcode" => vec![
                        "Xcode".into(),
                        "xcodebuild".into(),
                        "swiftc".into(),
                        "clang".into(),
                    ],
                    _ => Vec::new(),
                };
                if let Some(c) = crate::classify(p, &h)
                    && let Some(writers) = c["writer_names"].as_array()
                {
                    names.extend(writers.iter().filter_map(Value::as_str).map(str::to_owned));
                }
                let mut params = json!({"acknowledge_activity_unknown":true,"category":group});
                if !names.is_empty() {
                    params["provider_guard"] = guard(&names)?;
                }
                return Ok(vec![intent("files.trash", Some(p), params)]);
            }
            let classification = crate::classify(p, &h)
                .ok_or_else(|| ApiError::invalid("target is outside known cache locations"))?;
            if classification["disposable"] != true {
                return Err(ApiError::invalid(
                    "archives, simulator data, package sources and downloads need explicit file selection",
                ));
            }
            let names: Vec<String> = serde_json::from_value(classification["writer_names"].clone())
                .map_err(|_| ApiError::invalid("writer evidence missing"))?;
            if names.is_empty() {
                return Err(ApiError::new(
                    "USER_ACTION_REQUIRED",
                    "Owning writer cannot be identified; use explicit file selection after review",
                    4,
                ));
            }
            let g = guard(&names)?;
            let mode = o.mode.as_deref().unwrap_or("trash");
            if !["trash", "delete"].contains(&mode) {
                return Err(ApiError::invalid("mode must be trash or delete"));
            }
            let action = if kind == "cleanup.delete" || mode == "delete" {
                "files.delete"
            } else {
                "files.trash"
            };
            Ok(vec![intent(
                action,
                Some(p),
                json!({"provider_guard":g,"category":classification["category"]}),
            )])
        }
        "apps.uninstall" | "apps.reset" => {
            let h = home(&o)?;
            let p = Path::new(target);
            let app = crate::files::app(p, &h)?;
            if app["managed_installation"] == true {
                return Err(ApiError::new(
                    "UNSUPPORTED_CAPABILITY",
                    "Package-managed application requires its package manager removal adapter",
                    7,
                ));
            }
            let names = vec![p.to_string_lossy().into_owned()];
            let g = guard(&names)?;
            let mut intents = Vec::new();
            let allowed = ["bundle", "cache", "preferences", "support", "container"];
            if o.components.iter().any(|c| !allowed.contains(&c.as_str())) {
                return Err(ApiError::invalid(
                    "components: bundle, cache, preferences, support, container; shared groups/helpers excluded",
                ));
            }
            for c in app["components"]
                .as_array()
                .ok_or_else(|| ApiError::invalid("missing components"))?
            {
                let component = c["component"].as_str().unwrap_or("");
                let selected = if o.components.is_empty() {
                    if kind == "apps.uninstall" {
                        component == "bundle"
                    } else {
                        component == "cache"
                    }
                } else {
                    o.components.iter().any(|v| v == component)
                };
                if !selected {
                    continue;
                }
                if kind == "apps.reset" && component == "bundle" {
                    return Err(ApiError::invalid("reset cannot select bundle"));
                }
                let mut component_guard = g.clone();
                if component != "bundle" {
                    let id = app["bundle_id"]
                        .as_str()
                        .ok_or_else(|| ApiError::invalid("bundle id missing"))?;
                    ensure_no_installed_owner(id, &h, p, true)?;
                    component_guard["retained_owner_check"] = json!({"bundle_id":id,"home":PathValue::from_path(&h),"excluded":PathValue::from_path(p)});
                }
                let path: PathValue = macctl_core::decode(c["path"].clone())?;
                intents.push(intent(
                    "files.trash",
                    Some(&path.to_path()?),
                    json!({"provider_guard":component_guard,"app":app["bundle_id"],"component":component}),
                ));
            }
            if intents.is_empty() {
                return Err(ApiError::invalid("no selected existing components"));
            }
            Ok(intents)
        }
        "apps.remove-leftovers" => {
            if !crate::files::valid_id(target) {
                return Err(ApiError::invalid("target must be exact bundle identifier"));
            }
            let h = home(&o)?;
            let owner = o.owner_bundle.as_deref().ok_or_else(|| {
                ApiError::invalid(
                    "owner_bundle archived original .app required as ownership evidence",
                )
            })?;
            let info = crate::files::app(owner, &h)?;
            if info["bundle_id"] != target {
                return Err(ApiError::invalid(
                    "owner bundle identifier does not match target",
                ));
            }
            let names = vec![
                info["executable"]
                    .as_str()
                    .ok_or_else(|| ApiError::invalid("owner executable missing"))?
                    .to_string(),
            ];
            let mut g = guard(&names)?;
            ensure_no_installed_owner(target, &h, owner, false)?;
            g["leftover_owner"] = json!({"bundle_id":target,"home":PathValue::from_path(&h),"archive":PathValue::from_path(owner),"identity":crate::files::fingerprint(owner)?,"info_identity":crate::files::fingerprint(&owner.join("Contents/Info.plist"))?});
            let selected = if o.components.is_empty() {
                vec!["cache".to_string()]
            } else {
                o.components
            };
            if selected.iter().any(|c| c != "cache" && c != "preferences") {
                return Err(ApiError::invalid(
                    "exclusive leftovers support cache and preferences only; shared containers, support and helpers excluded",
                ));
            }
            let mut intents = Vec::new();
            for component in selected {
                let path = if component == "cache" {
                    h.join("Library/Caches").join(target)
                } else {
                    h.join("Library/Preferences")
                        .join(format!("{target}.plist"))
                };
                if !path.exists() {
                    continue;
                }
                crate::files::no_symlinks(&path)?;
                if fs::symlink_metadata(&path).map_err(ApiError::io)?.uid() != uid() {
                    return Err(ApiError::new(
                        "ACCESS_DENIED",
                        "Leftover must be owned by invoking user",
                        4,
                    ));
                }
                intents.push(intent(
                    "files.trash",
                    Some(&path),
                    json!({"provider_guard":g,"app":target,"component":component}),
                ));
            }
            if intents.is_empty() {
                return Err(ApiError::new(
                    "NOT_FOUND",
                    "No selected exclusive leftover component exists",
                    2,
                ));
            }
            Ok(intents)
        }
        "privacy.clear" => {
            if crate::files::privacy::range(
                o.time_range.as_deref(),
                o.start_unix_ms,
                o.end_unix_ms,
            )?
            .is_some()
            {
                return Err(ApiError::new(
                    "UNSUPPORTED_CAPABILITY",
                    "Date-range clearing requires a transactional browser-aware adapter; use privacy.inventory with the same range for read-only counts. Partial ranges never widen silently",
                    7,
                ));
            }
            let browser = o.browser.as_deref().unwrap_or(target);
            let profile = o
                .profile
                .as_deref()
                .ok_or_else(|| ApiError::invalid("profile required"))?;
            let kind = o
                .data_type
                .as_deref()
                .ok_or_else(|| ApiError::invalid("data_type required"))?;
            let (paths, names) = crate::files::privacy_paths(&home(&o)?, browser, profile, kind)?;
            let mut g = guard(&names)?;
            let mut present = Vec::new();
            let mut absent = Vec::new();
            for p in paths {
                match fs::symlink_metadata(&p) {
                    Ok(_) => {
                        crate::files::no_symlinks(&p)?;
                        present.push(p);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        absent.push(PathValue::from_path(&p))
                    }
                    Err(e) => return Err(ApiError::io(e)),
                }
            }
            // A new WAL/journal or alternate cookie store invalidates the frozen plan.
            // This guard also survives into Trash restore manifests.
            g["privacy_absent_paths"] = json!(absent);
            let mut intents = Vec::new();
            for p in present {
                intents.push(intent("files.trash",Some(&p),json!({"provider_guard":g,"privacy":{"browser":browser,"profile":profile,"data_type":kind,"time_range":"all","scope":"mapped_local_stores_only","sync_state":"unknown","sync_may_restore":true,"cloud_effects_verified":false,"sign_out":kind=="cookies","bookmarks":"excluded","trash_retains_recoverable_data":true,"timestamp_semantics":"all persisted entries in the selected local store; not a date-filtered operation"}})));
            }
            if intents.is_empty() {
                return Err(ApiError::new(
                    "NOT_FOUND",
                    "Selected privacy store does not exist",
                    2,
                ));
            }
            Ok(intents)
        }
        "processes.terminate" => {
            let pid = target
                .parse::<i32>()
                .map_err(|_| ApiError::invalid("target must be numeric pid"))?;
            if pid <= 1 || pid == std::process::id() as i32 {
                return Err(ApiError::invalid(
                    "cannot terminate pid 1, pid 0 or current process",
                ));
            }
            let identity = crate::platform::process_identity(pid)?;
            if identity["uid"] != uid() {
                return Err(ApiError::new(
                    "ACCESS_DENIED",
                    "Only invoking-user processes can be terminated",
                    4,
                ));
            }
            Ok(vec![intent(
                kind,
                None,
                json!({"pid":pid,"identity":identity,"signal":"TERM"}),
            )])
        }
        "startup.enable" | "startup.disable" => {
            let p = Path::new(target);
            startup_identity(p)?;
            Ok(vec![intent(kind, Some(p), json!({}))])
        }
        "startup.remove" => {
            let p = Path::new(target);
            let identity = startup_identity(p)?;
            let label = identity["label"]
                .as_str()
                .ok_or_else(|| ApiError::invalid("label missing"))?;
            let service = format!("gui/{}/{label}", uid());
            ensure_service_absent(&service)?;
            Ok(vec![intent(
                "files.trash",
                Some(p),
                json!({"provider_guard":{"startup_path":PathValue::from_path(p),"startup_identity":identity}}),
            )])
        }
        "maintenance.run" => {
            if target != "dns.flush" {
                return Err(ApiError::unsupported("maintenance task"));
            }
            Ok(vec![intent(kind, None, json!({"task":"dns.flush"}))])
        }
        "security.quarantine" => {
            let p = Path::new(target);
            crate::files::no_symlinks(p)?;
            let result =
                crate::inspect("security.scan", json!({"roots":[p],"max_entries":1}), true)
                    .ok_or_else(|| ApiError::unsupported("security.scan"))??;
            let found = result["findings"].as_array().is_some_and(|a| !a.is_empty());
            if !found {
                return Err(ApiError::new(
                    "NO_DETECTION",
                    "Quarantine requires an actual scanner detection for this exact file",
                    2,
                ));
            }
            let mut budget = 1024 * 1024 * 1024;
            let hash = crate::files::digest(p, &mut budget)?;
            Ok(vec![intent(
                "files.quarantine",
                Some(p),
                json!({"provider_guard":{"target":PathValue::from_path(p),"target_identity":crate::files::fingerprint(p)?,"sha256":hash},"scanner_evidence":result}),
            )])
        }
        "apps.update" => {
            let source = o
                .source
                .as_deref()
                .ok_or_else(|| ApiError::invalid("source absolute staged .app path required"))?;
            let expected = crate::updates::prepare(Path::new(target), source)?;
            Ok(vec![intent(
                kind,
                None,
                json!({"target":PathValue::from_path(Path::new(target)),"source":PathValue::from_path(source),"expected":expected}),
            )])
        }
        "cloud.evict" | "snapshots.delete" => Err(ApiError::new(
            "UNSUPPORTED_CAPABILITY",
            "No authorized native provider for this resource; never emulated using file deletion",
            7,
        )),
        _ => Err(ApiError::unsupported(kind)),
    }
}
fn startup_identity(p: &Path) -> Result<Value> {
    if !cfg!(target_os = "macos") {
        return Err(ApiError::unsupported("launchctl requires macOS"));
    }
    crate::files::no_symlinks(p)?;
    let h = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| ApiError::invalid("HOME missing"))?;
    if p.parent() != Some(h.join("Library/LaunchAgents").as_path())
        || p.extension().is_none_or(|s| s != "plist")
    {
        return Err(ApiError::invalid(
            "only direct user Library/LaunchAgents/*.plist targets can be controlled",
        ));
    }
    let m = fs::symlink_metadata(p).map_err(ApiError::io)?;
    if m.uid() != uid() || m.mode() & 0o022 != 0 {
        return Err(ApiError::new(
            "ACCESS_DENIED",
            "LaunchAgent must be user-owned and not group/world writable",
            4,
        ));
    }
    let plist = crate::files::plist(p)?;
    let label = plist["Label"]
        .as_str()
        .filter(|s| crate::files::valid_id(s))
        .ok_or_else(|| ApiError::invalid("valid LaunchAgent label required"))?;
    let mut budget = 1024 * 1024;
    Ok(
        json!({"file":crate::files::fingerprint(p)?,"sha256":crate::files::digest(p,&mut budget)?,"label":label,"uid":uid(),"disabled":service_disabled(label)?}),
    )
}
pub fn prepare_external(i: &Intent) -> Result<ActionSpec> {
    let mut params = i.params.clone();
    let expected = match i.kind.as_str() {
        "apps.update" => {
            let target: PathValue = macctl_core::decode(params["target"].clone())?;
            let source: PathValue = macctl_core::decode(params["source"].clone())?;
            let expected = crate::updates::prepare(&target.to_path()?, &source.to_path()?)?;
            if expected != params["expected"] {
                return Err(stale());
            }
            params
                .as_object_mut()
                .ok_or_else(|| ApiError::invalid("invalid update params"))?
                .remove("expected");
            expected
        }
        "processes.terminate" => {
            let pid = params["pid"]
                .as_i64()
                .ok_or_else(|| ApiError::invalid("pid missing"))? as i32;
            let expected = crate::platform::process_identity(pid)?;
            if expected != params["identity"] {
                return Err(stale());
            }
            expected
        }
        "startup.enable" | "startup.disable" => {
            let path = i
                .path
                .as_ref()
                .ok_or_else(|| ApiError::invalid("path missing"))?;
            let expected = startup_identity(&path.to_path()?)?;
            params = json!({"path":path});
            expected
        }
        "maintenance.run" => {
            if params["task"] != "dns.flush" {
                return Err(ApiError::unsupported("maintenance task"));
            }
            json!({"task":"dns.flush","uid":uid()})
        }
        _ => return Err(ApiError::unsupported(&i.kind)),
    };
    Ok(ActionSpec {
        id: macctl_core::new_id("act"),
        kind: i.kind.clone(),
        params,
        expected,
        irreversible: i.kind != "apps.update",
        estimated_bytes: 0,
    })
}
pub fn validate_file_guard(action: &ActionSpec) -> Result<()> {
    let Some(g) = action.params.get("provider_guard") else {
        return Ok(());
    };
    if !g.is_object() {
        return Err(ApiError::invalid("invalid provider guard"));
    }
    if let Some(names) = g.get("process_names") {
        let names: Vec<String> = macctl_core::decode(names.clone())?;
        if crate::platform::running(&names)? {
            return Err(busy());
        }
    }
    if let Some(paths) = g.get("privacy_absent_paths") {
        let paths: Vec<PathValue> = macctl_core::decode(paths.clone())?;
        for path in paths {
            match fs::symlink_metadata(path.to_path()?) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(ApiError::io(e)),
                Ok(_) => return Err(stale()),
            }
        }
    }
    if let Some(owner) = g.get("retained_owner_check") {
        let h: PathValue = macctl_core::decode(owner["home"].clone())?;
        let excluded: PathValue = macctl_core::decode(owner["excluded"].clone())?;
        ensure_no_installed_owner(
            owner["bundle_id"]
                .as_str()
                .ok_or_else(|| ApiError::invalid("bundle id missing"))?,
            &h.to_path()?,
            &excluded.to_path()?,
            true,
        )?;
    }
    if let Some(owner) = g.get("leftover_owner") {
        let h: PathValue = macctl_core::decode(owner["home"].clone())?;
        let archive: PathValue = macctl_core::decode(owner["archive"].clone())?;
        let archive = archive.to_path()?;
        if crate::files::fingerprint(&archive)? != owner["identity"]
            || crate::files::fingerprint(&archive.join("Contents/Info.plist"))?
                != owner["info_identity"]
        {
            return Err(stale());
        }
        ensure_no_installed_owner(
            owner["bundle_id"]
                .as_str()
                .ok_or_else(|| ApiError::invalid("owner bundle id missing"))?,
            &h.to_path()?,
            &archive,
            false,
        )?;
    }
    if let Some(path) = g.get("target") {
        let path: PathValue = macctl_core::decode(path.clone())?;
        let p = path.to_path()?;
        if crate::files::fingerprint(&p)? != g["target_identity"] {
            return Err(stale());
        }
        let mut budget = 1024 * 1024 * 1024;
        let hash = crate::files::digest(&p, &mut budget)?;
        if hash != g["sha256"] {
            return Err(stale());
        }
        if let Some(keeper) = g.get("keeper") {
            let keeper: PathValue = macctl_core::decode(keeper.clone())?;
            let k = keeper.to_path()?;
            let keeper_hash = crate::files::digest(&k, &mut budget)?;
            if crate::files::fingerprint(&k)? != g["keeper_identity"] {
                return Err(stale());
            }
            if let Some(expected) = g["keeper_sha256"].as_str() {
                if keeper_hash != expected {
                    return Err(stale());
                }
            } else if keeper_hash != hash || !crate::files::equal(&p, &k, &mut budget)? {
                return Err(stale());
            }
        }
    }
    if let Some(path) = g.get("startup_path") {
        let path: PathValue = macctl_core::decode(path.clone())?;
        let current = startup_identity(&path.to_path()?)?;
        if current != g["startup_identity"] {
            return Err(stale());
        }
        let service = format!(
            "gui/{}/{}",
            uid(),
            current["label"]
                .as_str()
                .ok_or_else(|| ApiError::invalid("label missing"))?
        );
        ensure_service_absent(&service)?;
    }
    Ok(())
}
impl ActionBackend for Providers {
    fn validate(&self, a: &ActionSpec) -> Result<()> {
        validate_file_guard(a)?;
        match a.kind.as_str() {
            "apps.update" => crate::updates::validate(a)?,
            "processes.terminate" => {
                let pid = a.params["pid"]
                    .as_i64()
                    .ok_or_else(|| ApiError::invalid("pid missing"))?
                    as i32;
                if pid <= 1
                    || pid == std::process::id() as i32
                    || crate::platform::process_identity(pid)? != a.expected
                    || a.expected["uid"] != uid()
                {
                    return Err(stale());
                }
            }
            "startup.enable" | "startup.disable" => {
                let p: PathValue = macctl_core::decode(a.params["path"].clone())?;
                if startup_identity(&p.to_path()?)? != a.expected {
                    return Err(stale());
                }
            }
            "maintenance.run" => {
                if a.params["task"] != "dns.flush" || a.expected["uid"] != uid() {
                    return Err(stale());
                }
            }
            kind if kind.starts_with("files.") => {}
            _ => return Err(ApiError::unsupported(&a.kind)),
        }
        Ok(())
    }
    fn execute(&self, a: &ActionSpec) -> Result<Value> {
        self.validate(a)?;
        match a.kind.as_str() {
            "apps.update" => crate::updates::execute(a),
            "processes.terminate" => {
                let pid = a.params["pid"]
                    .as_i64()
                    .ok_or_else(|| ApiError::invalid("pid missing"))?
                    as i32;
                // SAFETY: pid is positive, current-user ownership and start identity were just checked; SIGTERM is a constant.
                if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
                    return Err(ApiError::io(std::io::Error::last_os_error()));
                }
                Ok(
                    json!({"pid":pid,"signal":"TERM","signal_delivered":true,"exit_verified":false,"force_escalation":false}),
                )
            }
            "startup.enable" | "startup.disable" => {
                let op = if a.kind == "startup.enable" {
                    "enable"
                } else {
                    "disable"
                };
                let service = format!(
                    "gui/{}/{}",
                    uid(),
                    a.expected["label"]
                        .as_str()
                        .ok_or_else(|| ApiError::invalid("label missing"))?
                );
                crate::platform::run("/bin/launchctl", &[op.into(), service.clone()], 5)?;
                let disabled = service_disabled(
                    a.expected["label"]
                        .as_str()
                        .ok_or_else(|| ApiError::invalid("label missing"))?,
                )?;
                if disabled != (op == "disable") {
                    return Err(ApiError::new(
                        "POSTCONDITION_FAILED",
                        "launchctl disabled override did not match requested value",
                        8,
                    ));
                }
                Ok(
                    json!({"service":service,"disabled":disabled,"running_state":"unchanged","persistence":"launchctl_override","verified":true}),
                )
            }
            "maintenance.run" => {
                crate::platform::run("/usr/bin/dscacheutil", &["-flushcache".into()], 10)?;
                Ok(
                    json!({"task":"dns.flush","command_completed":true,"cache_contents_verified":false}),
                )
            }
            _ => Err(ApiError::unsupported(&a.kind)),
        }
    }
    fn reconcile(&self, a: &ActionSpec, receipt: Option<&Value>) -> Result<Value> {
        match a.kind.as_str() {
            "apps.update" => crate::updates::reconcile(a),
            "startup.enable" | "startup.disable" => {
                let disabled = service_disabled(
                    a.expected["label"]
                        .as_str()
                        .ok_or_else(|| ApiError::invalid("label missing"))?,
                )?;
                Ok(
                    json!({"state":if disabled==(a.kind=="startup.disable"){"completed"}else{"reconciliation_required"},"disabled":disabled,"automatic_replay":false}),
                )
            }
            "processes.terminate" => {
                let pid = a.params["pid"]
                    .as_i64()
                    .ok_or_else(|| ApiError::invalid("pid missing"))?
                    as i32;
                match crate::platform::process_identity(pid) {
                    Ok(now) if now == a.expected => Ok(
                        json!({"state":"reconciliation_required","reason":"original process still present; no signal replay"}),
                    ),
                    Ok(_) => Ok(
                        json!({"state":"completed","reason":"original process identity no longer present"}),
                    ),
                    Err(e) if e.code == "NOT_FOUND" => {
                        Ok(json!({"state":"completed","reason":"process exited"}))
                    }
                    Err(e) => Err(e),
                }
            }
            _ => Ok(
                json!({"state":if receipt.is_some(){"completed"}else{"reconciliation_required"},"receipt":receipt,"automatic_replay":false}),
            ),
        }
    }
}
fn ensure_no_installed_owner(
    id: &str,
    home: &Path,
    archive: &Path,
    allow_installed: bool,
) -> Result<()> {
    let roots = [
        PathBuf::from("/Applications"),
        home.join("Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if !allow_installed && roots.iter().any(|r| archive.starts_with(r)) {
        return Err(ApiError::invalid(
            "owner_bundle must be an archived original outside active application roots",
        ));
    }
    let mut stack = roots.to_vec();
    let mut visited = 0;
    let started = std::time::Instant::now();
    while let Some(p) = stack.pop() {
        if allow_installed && p == archive {
            continue;
        }
        if started.elapsed() > std::time::Duration::from_secs(30) {
            return Err(ApiError::new(
                "BUDGET_EXCEEDED",
                "Application ownership inventory exceeded 30 seconds",
                3,
            ));
        }
        visited += 1;
        if visited > 10_000 {
            return Err(ApiError::new(
                "BUDGET_EXCEEDED",
                "Cannot establish owner absence within application inventory budget",
                3,
            ));
        }
        match fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(ApiError::io(e)),
            Ok(m) if m.file_type().is_symlink() => {
                let resolved = fs::canonicalize(&p).map_err(ApiError::io)?;
                if p.extension().is_some_and(|s| s == "app") {
                    let v = crate::files::plist(&resolved.join("Contents/Info.plist"))?;
                    if v["CFBundleIdentifier"] == id {
                        return Err(ApiError::new(
                            "OWNER_PRESENT",
                            "A matching linked app still owns this data",
                            6,
                        ));
                    }
                    continue;
                }
                return Err(ApiError::new(
                    "OWNERSHIP_UNCERTAIN",
                    "Application inventory contains directory symlinks; owner absence cannot be proven",
                    4,
                ));
            }
            Ok(m) if !m.is_dir() => continue,
            Ok(_) => {}
        }
        if p.extension().is_some_and(|s| s == "app") {
            let v = crate::files::plist(&p.join("Contents/Info.plist"))?;
            if v["CFBundleIdentifier"] == id {
                return Err(ApiError::new(
                    "OWNER_PRESENT",
                    "A matching installed application still owns this data",
                    6,
                ));
            }
            continue;
        }
        for entry in fs::read_dir(&p).map_err(ApiError::io)? {
            let entry = entry.map_err(ApiError::io)?;
            stack.push(entry.path());
            if stack.len() + visited > 10_000 {
                return Err(ApiError::new(
                    "BUDGET_EXCEEDED",
                    "Application inventory exceeds bound",
                    3,
                ));
            }
        }
    }
    Ok(())
}
fn option_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "duplicates.trash" | "images.trash" => &["keeper"],
        "cleanup.purge" => &["home", "acknowledge_activity_unknown"],
        "cleanup.trash" => &["home", "mode", "acknowledge_activity_unknown"],
        "cleanup.delete" | "developer.clean" => &["home", "mode"],
        "apps.uninstall" | "apps.reset" => &["home", "components"],
        "apps.remove-leftovers" => &["home", "components", "owner_bundle"],
        "apps.update" => &["source"],
        "privacy.clear" => &[
            "home",
            "browser",
            "profile",
            "data_type",
            "time_range",
            "start_unix_ms",
            "end_unix_ms",
        ],
        _ => &[],
    }
}
pub fn action_methods() -> Vec<Value> {
    [
    "cleanup.trash","cleanup.purge","cleanup.delete","developer.clean","apps.uninstall","apps.reset","apps.remove-leftovers","apps.update","duplicates.trash","images.trash","startup.enable","startup.disable","startup.remove","processes.terminate","privacy.clear","security.quarantine","maintenance.run",
].iter().map(|kind|json!({"action":kind,"availability":"available","side_effect":"target_mutation","plan_required":true,"network":false,"resource_availability":"validated_during_planning","provider":"macctl.providers"})).chain(["cloud.evict","snapshots.delete"].iter().map(|kind|json!({"action":kind,"availability":"unsupported_capability","reason":"No authorized native adapter","plan_required":true}))).collect()
}
pub fn action_schema(kind: &str) -> Option<Value> {
    if !action_methods().iter().any(|a| a["action"] == kind) {
        return None;
    }
    let mut properties = serde_json::Map::new();
    for key in option_keys(kind) {
        properties.insert((*key).into(),match *key {
            "acknowledge_activity_unknown" => json!({"type":"boolean","default":false}),
        "components"=>json!({"type":"array","items":{"type":"string","enum":["bundle","cache","preferences","support","container"]}}),
        "source"|"keeper"|"home"|"owner_bundle"=>json!({"type":"string","pattern":"^/"}),
        "mode"=>json!({"type":"string","enum":["trash","delete"]}),
        "browser"=>json!({"type":"string","enum":["chrome","firefox","safari"]}),
        "data_type"=>json!({"type":"string","enum":["cache","history","cookies"]}),
        "time_range"=>json!({"type":"string","enum":["all","range"],"description":"Only all can execute. Range requests are rejected without widening and can be inspected using privacy.inventory."}),
        "start_unix_ms"|"end_unix_ms"=>json!({"type":"integer","minimum":0,"maximum":253402300799999_i64,"description":"UTC Unix milliseconds; start inclusive and end exclusive. Range inspection only."}),
        _=>json!({"type":"string"}),
    });
    }
    let required = match kind {
        "duplicates.trash" | "images.trash" => vec!["keeper"],
        "apps.update" => vec!["source"],
        "apps.remove-leftovers" => vec!["owner_bundle"],
        "privacy.clear" => vec!["profile", "data_type"],
        _ => vec![],
    };
    Some(
        json!({"type":"object","additionalProperties":false,"properties":{"target":{"type":"string"},"options":{"type":"object","additionalProperties":false,"properties":properties,"required":required}},"required":["target","options"]}),
    )
}
fn ensure_service_absent(service: &str) -> Result<()> {
    let (code, _out, err) =
        crate::platform::command("/bin/launchctl", &["print".into(), service.into()], 5)?;
    if code == 0 {
        return Err(busy());
    }
    if code == 113 && err.contains("Could not find service") {
        return Ok(());
    }
    Err(ApiError::new(
        "SERVICE_STATE_UNKNOWN",
        format!("launchctl could not establish service absence (exit {code})"),
        4,
    ))
}
fn service_disabled(label: &str) -> Result<bool> {
    let domain = format!("gui/{}", uid());
    let out = crate::platform::run("/bin/launchctl", &["print-disabled".into(), domain], 5)?;
    let prefix = format!("\"{label}\" => ");
    for line in out.lines() {
        if let Some(value) = line.trim().strip_prefix(&prefix) {
            return match value.trim_end_matches(',').trim() {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(ApiError::new(
                    "PROVIDER_FAILED",
                    "Unrecognized launchctl disabled state",
                    8,
                )),
            };
        }
    }
    Ok(false)
}
