//! Inspect only the immediate children of named maintenance locations. Sizes are
//! observed allocated file bytes; no discovery result authorizes a mutation.
use crate::*;
use std::{collections::BTreeMap, fs, os::unix::fs::MetadataExt, path::Path};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CleanupOptions {
    home: Option<PathBuf>,
    #[serde(default = "yes")]
    include_shared: bool,
    #[serde(default = "yes")]
    include_external_trash: bool,
}
fn yes() -> bool {
    true
}
struct Location {
    group: &'static str,
    label: &'static str,
    path: PathBuf,
    reviewable: bool,
}
const USER: &[(&str, &str, &str)] = &[
    ("system", "User caches", "Library/Caches"),
    ("system", "User logs", "Library/Logs"),
    ("xcode", "Build data", "Library/Developer/Xcode/DerivedData"),
    (
        "xcode",
        "Device support",
        "Library/Developer/Xcode/iOS DeviceSupport",
    ),
    (
        "xcode",
        "Documentation cache",
        "Library/Developer/Xcode/DocumentationCache",
    ),
    (
        "mail",
        "Mail downloads",
        "Library/Containers/com.apple.mail/Data/Library/Mail Downloads",
    ),
    ("mail", "Mail downloads", "Library/Mail Downloads"),
    (
        "backups",
        "Local device backups",
        "Library/Application Support/MobileSync/Backup",
    ),
    ("trash", "Home Trash", ".Trash"),
];
fn user_locations(home: &Path) -> Vec<Location> {
    USER.iter()
        .map(|&(group, label, rel)| Location {
            group,
            label,
            path: home.join(rel),
            reviewable: true,
        })
        .collect()
}
pub(crate) fn reviewed_group(home: &Path, path: &Path) -> Option<&'static str> {
    let parent = path.parent()?;
    user_locations(home)
        .into_iter()
        .find(|l| l.path == parent && l.group != "trash")
        .map(|l| l.group)
}
#[derive(Default)]
struct Group {
    items: Vec<Value>,
    bytes: u64,
    omitted: u64,
    issues: usize,
    notes: Vec<Value>,
}
impl Group {
    fn issue(&mut self, path: &Path, error: impl std::fmt::Display) {
        self.issues += 1;
        if self.notes.len() < 16 {
            self.notes.push(
                json!({"path":macctl_core::PathValue::from_path(path),"message":error.to_string()}),
            );
        }
    }
}
pub(crate) fn inspect(params: Value, control: &dyn Fn(usize) -> bool) -> Result<Value> {
    let o: CleanupOptions = macctl_core::decode(params)?;
    let home = o
        .home
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| ApiError::invalid("home required"))?;
    if !home.is_absolute() {
        return Err(ApiError::invalid("home must be absolute"));
    }
    crate::files::no_symlinks(&home)?;
    let mut groups: BTreeMap<_, Group> = ["system", "mail", "trash", "xcode", "backups"]
        .into_iter()
        .map(|g| (g, Group::default()))
        .collect();
    let mut locations = user_locations(&home);
    if o.include_shared {
        for (label, path) in [
            ("Shared caches", "/Library/Caches"),
            ("Shared logs", "/Library/Logs"),
        ] {
            locations.push(Location {
                group: "system",
                label,
                path: path.into(),
                reviewable: false,
            });
        }
    }
    if o.include_external_trash {
        let volumes = Path::new("/Volumes");
        match fs::read_dir(volumes) {
            Ok(list) => {
                for entry in list {
                    match entry {
                        Ok(entry) => {
                            let p = entry.path();
                            match fs::symlink_metadata(&p) {
                                Ok(m) if m.is_dir() => locations.push(Location {
                                    group: "trash",
                                    label: "Volume Trash",
                                    path: p
                                        .join(".Trashes")
                                        .join(unsafe { libc::getuid() }.to_string()),
                                    reviewable: true,
                                }),
                                Ok(_) => (),
                                Err(e) => groups.get_mut("trash").unwrap().issue(&p, e),
                            }
                        }
                        Err(e) => groups.get_mut("trash").unwrap().issue(volumes, e),
                    }
                }
            }
            Err(e) => groups.get_mut("trash").unwrap().issue(volumes, e),
        }
    }
    let mut visited = 0usize;
    for loc in locations {
        if control(visited) {
            return Err(ApiError::new("CANCELLED", "Cleanup scan stopped", 130));
        }
        let group = groups.get_mut(loc.group).expect("known cleanup group");
        match fs::symlink_metadata(&loc.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                group.issue(&loc.path, e);
                continue;
            }
            Ok(meta) if !meta.is_dir() => {
                group.issue(&loc.path, "Location is not a directory");
                continue;
            }
            Ok(_) => (),
        }
        let scan =
            match super::tree::inspect(json!({"path":loc.path,"mode":"full","limit":1000}), &|n| {
                control(visited + n)
            }) {
                Ok(v) => v,
                Err(e) if e.code == "CANCELLED" => return Err(e),
                Err(e) => {
                    group.issue(&loc.path, e.message);
                    continue;
                }
            };
        visited += scan["visited_entries"].as_u64().unwrap_or(0) as usize;
        group.bytes += scan["allocated_bytes"].as_u64().unwrap_or(0);
        group.omitted += scan["omitted_children"].as_u64().unwrap_or(0);
        group.issues += scan["error_count"].as_u64().unwrap_or(0) as usize;
        for e in scan["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .take(16usize.saturating_sub(group.notes.len()))
        {
            group
                .notes
                .push(json!({"path":e["path"],"message":e["error"]}));
        }
        for row in scan["items"].as_array().into_iter().flatten() {
            if !matches!(row["kind"].as_str(), Some("directory" | "file")) {
                continue;
            }
            if loc.group == "trash" && row["name"] == ".DS_Store" {
                group.bytes = group
                    .bytes
                    .saturating_sub(row["allocated_bytes"].as_u64().unwrap_or(0));
                continue;
            }
            let path = row["path"]["display"].as_str().map(Path::new);
            let enabled = loc.reviewable
                && row["coverage"] == "complete"
                && row["path"]["bytes_base64"].is_null()
                && path.is_some_and(|p| {
                    fs::symlink_metadata(p).is_ok_and(|m| m.uid() == unsafe { libc::getuid() })
                });
            let mut item = row.clone();
            item["location"] = json!(loc.label);
            item["action"] = if enabled {
                json!(if loc.group == "trash" {
                    "cleanup.purge"
                } else {
                    "cleanup.trash"
                })
            } else {
                Value::Null
            };
            group.items.push(item);
        }
    }
    let mut total = 0;
    let mut issues = 0;
    let mut reviewable_bytes = 0u64;
    let mut sections = Vec::with_capacity(groups.len());
    for (id, mut group) in groups {
        group
            .items
            .sort_by_key(|item| std::cmp::Reverse(item["allocated_bytes"].as_u64().unwrap_or(0)));
        let selectable: u64 = group
            .items
            .iter()
            .filter(|item| !item["action"].is_null())
            .filter_map(|item| item["allocated_bytes"].as_u64())
            .sum();
        total += group.bytes;
        issues += group.issues;
        reviewable_bytes += selectable;
        sections.push(json!({
            "id": id,
            "allocated_bytes": group.bytes,
            "reviewable_bytes": selectable,
            "items": group.items,
            "error_count": group.issues,
            "issues": group.notes,
            "omitted_children": group.omitted,
            "coverage": if group.issues == 0 { "complete" } else { "partial" },
        }));
    }
    Ok(json!({
        "groups": sections,
        "measured_bytes": total,
        "reviewable_bytes": reviewable_bytes,
        "visited_entries": visited,
        "error_count": issues,
        "coverage": if issues == 0 { "complete" } else { "partial" },
        "selection": "none_by_default",
    }))
}
