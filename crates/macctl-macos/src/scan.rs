use macctl_core::*;
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

fn from_metadata(m: &fs::Metadata) -> FileIdentity {
    FileIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        modified_sec: m.mtime(),
        modified_nsec: m.mtime_nsec(),
        changed_sec: m.ctime(),
        changed_nsec: m.ctime_nsec(),
        mode: m.mode(),
        uid: m.uid(),
        links: m.nlink(),
    }
}
pub fn identity(path: &Path) -> Result<FileIdentity> {
    Ok(from_metadata(
        &fs::symlink_metadata(path).map_err(ApiError::io)?,
    ))
}
fn issue(summary: &mut ScanSummary, code: &str, path: Option<&Path>) {
    summary.complete = false;
    if summary.issues.len() < 100 {
        summary.issues.push(ScanIssue {
            code: code.into(),
            path: path.map(PathValue::from_path),
        });
    } else {
        summary.omitted_issues += 1;
    }
}
fn checked_root(root: &str) -> Result<PathBuf> {
    // Remove trailing separators and dot components without resolving symlinks.
    let normalized: PathBuf = Path::new(root).components().collect();
    let path = normalized.as_path();
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ApiError::new(
            "INVALID_SCOPE",
            "Root must not contain parent traversal",
            2,
        ));
    }
    let m = fs::symlink_metadata(path).map_err(ApiError::io)?;
    if m.file_type().is_symlink() || !m.is_dir() {
        return Err(ApiError::new(
            "INVALID_SCOPE",
            "Root must be a directory, not a symlink",
            2,
        ));
    }
    fs::canonicalize(path).map_err(ApiError::io)
}
pub fn scan(options: ScanOptions) -> Result<Scan> {
    scan_controlled(options, &|| false, &|_| {})
}
/// Cooperative cancellation and bounded metadata progress for app/worker hosts.
pub fn scan_controlled(
    options: ScanOptions,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(&ScanSummary),
) -> Result<Scan> {
    options.validate()?;
    let started = Instant::now();
    let budget = Duration::from_millis(options.budget_ms);
    let root = checked_root(&options.root)?;
    let root_identity = identity(&root)?;
    let dev = root_identity.device;
    let id = new_id("s");
    let timestamp = now();
    let mut summary = ScanSummary {
        id: id.clone(),
        root: PathValue::from_path(&root),
        root_identity,
        observed_at: timestamp.clone(),
        finished_at: timestamp,
        complete: true,
        file_count: 0,
        logical_bytes: 0,
        allocated_bytes: 0,
        visited_entries: 0,
        excluded_symlinks: 0,
        excluded_mounts: 0,
        duplicate_links: 0,
        issues: vec![],
        omitted_issues: 0,
    };
    let mut candidates = vec![];
    let mut seen = HashSet::new();
    let mut stack = vec![(fs::read_dir(&root).map_err(ApiError::io)?, 0usize)];
    progress(&summary);
    while !stack.is_empty() {
        if cancelled() {
            issue(&mut summary, "CANCELLED", None);
            break;
        }
        if summary.visited_entries > 0 && summary.visited_entries.is_multiple_of(256) {
            progress(&summary);
        }
        if started.elapsed() >= budget {
            issue(&mut summary, "BUDGET_EXHAUSTED", None);
            break;
        }
        let (entries, depth) = stack.last_mut().expect("stack checked nonempty");
        let depth = *depth;
        let Some(entry) = entries.next() else {
            stack.pop();
            continue;
        };
        if summary.visited_entries >= options.max_entries as u64 {
            issue(&mut summary, "ENTRY_LIMIT", None);
            break;
        }
        summary.visited_entries += 1;
        let entry = match entry {
            Ok(e) => e,
            Err(_) => {
                issue(&mut summary, "READ_DIRECTORY_FAILED", None);
                continue;
            }
        };
        let path = entry.path();
        let m = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                issue(&mut summary, "METADATA_UNAVAILABLE", Some(&path));
                continue;
            }
        };
        if m.file_type().is_symlink() {
            summary.excluded_symlinks += 1;
            continue;
        }
        if m.dev() != dev {
            summary.excluded_mounts += 1;
            continue;
        }
        if m.is_dir() {
            if depth >= 256 {
                issue(&mut summary, "DEPTH_LIMIT", Some(&path));
                continue;
            }
            // Best-effort read-only traversal. Mutation will require descriptor-relative operations.
            if fs::canonicalize(&path).ok().as_ref() != Some(&path) {
                issue(&mut summary, "PATH_CHANGED", Some(&path));
                continue;
            }
            match fs::read_dir(&path) {
                Ok(entries) => stack.push((entries, depth + 1)),
                Err(_) => issue(&mut summary, "ACCESS_UNAVAILABLE", Some(&path)),
            };
        } else if m.is_file() {
            if !seen.insert((m.dev(), m.ino())) {
                summary.duplicate_links += 1;
                continue;
            }
            let logical = m.len();
            let allocated = m.blocks().saturating_mul(512);
            summary.file_count += 1;
            summary.logical_bytes = summary.logical_bytes.saturating_add(logical);
            summary.allocated_bytes = summary.allocated_bytes.saturating_add(allocated);
            candidates.push(Candidate {
                id: new_id("c"),
                scan_id: id.clone(),
                provider: "storage.files".into(),
                category: "storage.file".into(),
                path: PathValue::from_path(&path),
                identity: from_metadata(&m),
                logical_bytes: logical,
                allocated_bytes: allocated,
                reclaimable_estimate_bytes: None,
                risk: "review".into(),
                automatic_eligible: false,
                in_use: "unknown".into(),
                reason_codes: vec![
                    "USER_SELECTION_REQUIRED".into(),
                    "ACTIVITY_NOT_VERIFIED".into(),
                ],
                supported_actions: vec![],
                preview_actions: vec!["files.trash".into()],
                provider_guard: None,
            });
        }
    }
    summary.finished_at = now();
    candidates.sort_by(|a, b| {
        b.logical_bytes
            .cmp(&a.logical_bytes)
            .then_with(|| a.path.display.cmp(&b.path.display))
            .then_with(|| a.path.bytes_base64.cmp(&b.path.bytes_base64))
    });
    Ok(Scan {
        summary,
        candidates,
    })
}
pub fn validate_plan(plan: &Plan) -> Result<serde_json::Value> {
    plan.check_integrity()?;
    let root = plan.root.to_path()?;
    let stale = || {
        ApiError::new(
            "PLAN_STALE",
            "Selected resources or their root changed; create a fresh plan",
            5,
        )
    };
    if fs::canonicalize(&root).ok().as_ref() != Some(&root)
        || identity(&root).ok().as_ref() != Some(&plan.root_identity)
    {
        return Err(stale());
    }
    let mut changed = vec![];
    for item in &plan.items {
        let path = item.path.to_path()?;
        if !path.starts_with(&root)
            || fs::canonicalize(&path).ok().as_ref() != Some(&path)
            || identity(&path).ok().as_ref() != Some(&item.identity)
        {
            changed.push(item.id.clone());
        }
    }
    if !changed.is_empty() {
        let mut e = stale();
        e.details = serde_json::json!({"plan_id":plan.id,"item_ids":changed});
        return Err(e);
    }
    Ok(
        serde_json::json!({"plan_id":plan.id,"valid":true,"executable":false,"validated_at":now(),"note":"Advisory metadata validation; apply is not implemented"}),
    )
}
