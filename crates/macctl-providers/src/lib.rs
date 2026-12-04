//! Bounded, read-only discovery and explicitly planned platform operations.
mod actions;
mod catalog;
mod cleanup;
mod files;
mod platform;
mod tree;
mod updates;
pub use actions::{
    Providers, action_methods, action_schema, prepare, prepare_external, validate_file_guard,
};
use macctl_core::{ApiError, Result};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

pub const METHODS: &[&str] = &[
    "updates.available",
    "updates.stage",
    "startup.inventory",
    "disk.health",
    "security.definitions",
    "browser.resources",
    "storage.tree",
    "cleanup.specialized",
    "developer.projects",
    "apps.orphans",
    "trash.volumes",
    "system.health",
    "system.permissions",
    "cleanup.inspect",
    "cleanup.categories",
    "cleanup.candidates",
    "developer.inventory",
    "developer.candidates",
    "apps.list",
    "apps.inspect",
    "apps.leftovers",
    "updates.check",
    "updates.inspect",
    "duplicates.scan",
    "duplicates.groups",
    "startup.list",
    "startup.inspect",
    "performance.sample",
    "processes.list",
    "processes.inspect",
    "storage.volumes",
    "storage.large",
    "storage.old",
    "storage.cloud",
    "storage.snapshots",
    "privacy.inventory",
    "privacy.candidates",
    "security.posture",
    "security.scan",
    "security.findings",
    "maintenance.checks",
    "maintenance.tasks",
    "diagnostics.collect",
    "diagnostics.inspect",
];
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectOptions {
    pub home: Option<PathBuf>,
    #[serde(default)]
    pub roots: Vec<PathBuf>,
    pub path: Option<PathBuf>,
    pub id: Option<String>,
    pub scan_id: Option<String>,
    pub pid: Option<i32>,
    #[serde(default = "limit")]
    pub limit: usize,
    #[serde(default = "entries")]
    pub max_entries: usize,
    #[serde(default = "bytes")]
    pub max_bytes: u64,
    #[serde(default)]
    pub min_bytes: u64,
    #[serde(default = "days")]
    pub older_than_days: u64,
    pub browser: Option<String>,
    pub profile: Option<String>,
    pub data_type: Option<String>,
    #[serde(default)]
    pub sections: Vec<String>,
}
fn limit() -> usize {
    100
}
fn entries() -> usize {
    10_000
}
fn bytes() -> u64 {
    256 * 1024 * 1024
}
fn days() -> u64 {
    90
}
impl InspectOptions {
    fn home(&self) -> Result<PathBuf> {
        let p = self
            .home
            .clone()
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .ok_or_else(|| ApiError::invalid("home is required"))?;
        if !p.is_absolute() {
            return Err(ApiError::invalid("home must be absolute"));
        }
        Ok(p)
    }
    fn validate(&self) -> Result<()> {
        if self.limit == 0
            || self.limit > 1000
            || self.max_entries == 0
            || self.max_entries > 100_000
            || self.max_bytes > 4 * 1024 * 1024 * 1024
        {
            return Err(ApiError::invalid(
                "limit 1..1000; max_entries 1..100000; max_bytes at most 4 GiB",
            ));
        }
        if self
            .roots
            .iter()
            .chain(self.path.iter())
            .any(|p| !p.is_absolute())
        {
            return Err(ApiError::invalid("paths must be absolute"));
        }
        Ok(())
    }
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UpdateCheckOptions {
    path: PathBuf,
    #[serde(default)]
    online: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UpdateStageOptions {
    path: PathBuf,
    staging_directory: PathBuf,
    #[serde(default)]
    online: bool,
}
pub fn methods() -> Vec<Value> {
    METHODS.iter().map(|m|json!({"method":m,"availability":"available","provider":"macctl.providers","version":env!("CARGO_PKG_VERSION"),"side_effect":if *m == "updates.stage" { "staging_files" } else { "inspect" },"network":matches!(*m, "updates.available" | "updates.stage"),"background":false,"resource_availability":"reported_per_result"})).collect()
}
pub fn schema(method: &str) -> Option<Value> {
    if method == "updates.available" {
        return Some(serde_json::to_value(schemars::schema_for!(UpdateCheckOptions)).unwrap());
    }
    if method == "updates.stage" {
        return Some(serde_json::to_value(schemars::schema_for!(UpdateStageOptions)).unwrap());
    }
    if matches!(method, "privacy.inventory" | "privacy.candidates") {
        return Some(files::privacy_schema());
    }
    if method == "cleanup.inspect" {
        return Some(serde_json::to_value(schemars::schema_for!(cleanup::CleanupOptions)).unwrap());
    }
    if method == "storage.tree" {
        return Some(serde_json::to_value(schemars::schema_for!(tree::Options)).unwrap());
    }
    METHODS.contains(&method).then(|| {
        serde_json::to_value(schemars::schema_for!(InspectOptions)).expect("schema serializes")
    })
}
pub fn inspect(method: &str, params: Value, offline: bool) -> Option<Result<Value>> {
    inspect_cancellable(method, params, offline, &|_| false)
}
pub fn inspect_cancellable(
    method: &str,
    params: Value,
    offline: bool,
    cancel: &dyn Fn(usize) -> bool,
) -> Option<Result<Value>> {
    if method == "updates.available" {
        return Some((|| {
            let o: UpdateCheckOptions = macctl_core::decode(params)?;
            if !o.path.is_absolute() {
                return Err(ApiError::invalid("path must be absolute"));
            }
            updates::feed::check(&o.path, o.online && !offline)
        })());
    }
    if method == "updates.stage" {
        return Some((|| {
            let o: UpdateStageOptions = macctl_core::decode(params)?;
            if offline || !o.online {
                return Err(ApiError::unsupported(
                    "Update staging requires explicit online=true and an online session",
                ));
            }
            if !o.path.is_absolute() || !o.staging_directory.is_absolute() {
                return Err(ApiError::invalid("paths must be absolute"));
            }
            updates::feed::stage(&o.path, &o.staging_directory, true)
        })());
    }
    if matches!(method, "privacy.inventory" | "privacy.candidates") {
        return Some(files::privacy_inspect(params));
    }
    if method == "storage.tree" {
        return Some(tree::inspect(params, cancel));
    }
    if method == "cleanup.inspect" {
        return Some(cleanup::inspect(params, cancel));
    }
    if !METHODS.contains(&method) {
        return None;
    }
    Some((|| {
        let o: InspectOptions = macctl_core::decode(params)?;
        o.validate()?;
        match method {
            "cleanup.specialized" => catalog::specialized(&o),
            "developer.projects" => catalog::projects(&o),
            "apps.orphans" => catalog::orphans(&o),
            "trash.volumes" => catalog::trash_volumes(&o),
            "cleanup.categories" => Ok(files::categories()),
            "cleanup.candidates" | "developer.inventory" | "developer.candidates" => {
                files::inventory(&o, method.starts_with("developer"))
            }
            "apps.list" | "apps.inspect" | "apps.leftovers" => files::apps(&o, method),
            "duplicates.scan" | "duplicates.groups" => files::duplicates(&o),
            "storage.large" | "storage.old" => files::storage_files(&o, method),
            _ => platform::inspect(method, &o, offline),
        }
    })())
}
fn unavailable(reason: &str) -> Value {
    json!({"availability":"unsupported_capability","reason":reason})
}
fn dependency(name: &str) -> ApiError {
    ApiError::new(
        "DEPENDENCY_MISSING",
        format!("Required executable unavailable: {name}"),
        7,
    )
}
/// Narrow cache classification with current writer inactivity evidence; guards recheck at apply.
pub fn classify(path: &std::path::Path, home: &std::path::Path) -> Option<Value> {
    if path.starts_with(home.join("Downloads"))
        && path.extension().is_some_and(|s| s == "dmg" || s == "pkg")
    {
        return Some(
            json!({"category":"cleanup.installers","risk":"medium","regenerable":false,"disposable":false,"automatic_eligible":false,"in_use":"unknown","reason_codes":["INSTALLER_EXTENSION_REVIEW_REQUIRED"],"writer_names":[]}),
        );
    }
    let mappings: [(&str, &str, &[&str], bool); 10] = [
        (
            "Library/Caches/TemporaryItems",
            "cleanup.temporary",
            &[],
            false,
        ),
        (
            "Library/Developer/Xcode/DerivedData",
            "developer.xcode.derived-data",
            &["Xcode", "xcodebuild", "swift", "swiftc", "clang"],
            true,
        ),
        (
            "Library/Developer/Xcode/Archives",
            "developer.xcode.archives",
            &[],
            false,
        ),
        (
            "Library/Developer/CoreSimulator/Devices",
            "developer.simulator.devices",
            &[],
            false,
        ),
        (
            ".npm/_cacache",
            "developer.npm.cache",
            &["npm", "node", "npx"],
            true,
        ),
        (
            "Library/Caches/pip",
            "developer.pip.cache",
            &[
                "pip", "pip3", "python", "python3", "Python", "Python3", "uv",
            ],
            true,
        ),
        (
            ".cargo/registry/cache",
            "developer.cargo.cache",
            &["cargo", "rustc"],
            true,
        ),
        (".cargo/registry/src", "developer.cargo.sources", &[], false),
        ("Library/Caches", "cleanup.caches", &[], true),
        ("Library/Logs", "cleanup.logs", &[], false),
    ];
    mappings.iter().find(|(relative,_,_,_)|path.starts_with(home.join(relative))).map(|(_,category,names,disposable)|{
        let names:Vec<String>=names.iter().map(|s|s.to_string()).collect();
        let activity=if names.is_empty(){None}else{platform::running_cached(&names).ok()};
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid takes no arguments and does not change process state.
        let current_uid=unsafe{libc::getuid()};
        let safe=files::no_symlinks(path).is_ok()&&std::fs::symlink_metadata(path).is_ok_and(|m|m.uid()==current_uid);
        let eligible=*disposable&&safe&&activity==Some(false)&&["developer.npm.cache","developer.pip.cache","developer.cargo.cache"].contains(category);
        json!({"category":category,"risk":if *disposable{"low"}else{"high"},"regenerable":disposable,"disposable":disposable,"automatic_eligible":eligible,"in_use":match activity{Some(true)=>"true",Some(false)=>"false",None=>"unknown"},"reason_codes":if activity==Some(false){vec!["KNOWN_REGENERABLE_CACHE","KNOWN_WRITERS_NOT_RUNNING"]}else{vec!["ACTIVITY_NOT_VERIFIED"]},"writer_names":names,"provider_guard":{"process_names":names}})
    })
}
