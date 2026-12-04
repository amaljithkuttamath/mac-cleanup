use crate::{Engine, wrap};
use macctl_core::*;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf, time::Instant};
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScanRequest {
    pub root: Option<String>,
    pub home: Option<String>,
    #[serde(default = "budget")]
    pub budget_ms: u64,
    #[serde(default = "entries")]
    pub max_entries: usize,
    #[serde(default = "modules")]
    pub modules: Vec<String>,
}
fn budget() -> u64 {
    10_000
}
fn entries() -> usize {
    100_000
}
fn modules() -> Vec<String> {
    vec!["storage".into()]
}
impl Engine {
    pub(crate) fn scan_request(&self, request: Request) -> Result<Response> {
        let mut opts: ScanRequest = decode(request.params)?;
        if opts.modules.iter().any(|m| m == "all") {
            opts.modules = vec!["cleanup".into(), "developer".into()];
            if opts.root.is_some() {
                opts.modules.insert(0, "storage".into());
            }
        }
        if opts.modules.is_empty()
            || opts
                .modules
                .iter()
                .any(|m| !["storage", "cleanup", "developer"].contains(&m.as_str()))
        {
            return Err(ApiError::unsupported("Requested scan module"));
        }
        if opts.max_entries == 0 || opts.max_entries > 1_000_000 || opts.budget_ms > 3_600_000 {
            return Err(ApiError::invalid("Invalid scan limits"));
        }
        let mut store = if request.method == "scan" {
            Some(macctl_store::Store::open(&self.state)?)
        } else {
            None
        };
        let mut scan = if opts.modules.iter().any(|m| m == "storage") {
            let root = opts
                .root
                .as_ref()
                .ok_or_else(|| ApiError::invalid("storage scan requires an explicit root"))?;
            macctl_macos::scan_controlled(
                ScanOptions {
                    root: root.clone(),
                    budget_ms: opts.budget_ms,
                    max_entries: opts.max_entries,
                    modules: vec!["storage".into()],
                },
                &|| self.is_cancelled(),
                &|s| {
                    self.emit(json!({"type":"scan.progress","scan_id":s.id,"visited_entries":s.visited_entries,"logical_bytes":s.logical_bytes}))
                },
            )?
        } else {
            targeted(&opts, self)?
        };
        let home = opts
            .home
            .as_ref()
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .and_then(|p| std::fs::canonicalize(p).ok());
        for candidate in &mut scan.candidates {
            candidate.supported_actions = vec!["files.trash".into(), "files.delete".into()];
            candidate.preview_actions.clear();
            if opts.modules.iter().any(|m| m != "storage")
                && let Some(home) = &home
                && let Some(value) = macctl_providers::classify(&candidate.path.to_path()?, home)
            {
                if let Some(c) = value["category"].as_str() {
                    candidate.category = c.into();
                }
                if let Some(r) = value["risk"].as_str() {
                    candidate.risk = r.into();
                }
                candidate.provider = "cleanup.known_paths".into();
                candidate.automatic_eligible = value["automatic_eligible"] == true;
                candidate.in_use = if value["in_use"] == "no"
                    || value["in_use"] == false
                    || value["in_use"] == "false"
                {
                    "no"
                } else if value["in_use"] == "yes"
                    || value["in_use"] == true
                    || value["in_use"] == "true"
                {
                    "yes"
                } else {
                    "unknown"
                }
                .into();
                if let Some(codes) = value["reason_codes"].as_array() {
                    candidate.reason_codes = codes
                        .iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect();
                }
                if !value["provider_guard"].is_null() {
                    candidate.provider_guard = Some(value["provider_guard"].clone());
                }
            }
        }
        if let Some(store) = &mut store {
            store.save_scan(&scan)?;
        }
        let mut response = wrap(to_value(&scan.summary)?);
        response.meta["observed_at"] = json!(scan.summary.observed_at);
        response.warnings = scan
            .summary
            .issues
            .iter()
            .map(|i| json!({"code":i.code,"path":i.path}))
            .collect();
        Ok(response)
    }
}
fn targeted(opts: &ScanRequest, engine: &Engine) -> Result<Scan> {
    let home = opts
        .home
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| ApiError::invalid("home is required"))?;
    let home = std::fs::canonicalize(home).map_err(ApiError::io)?;
    let scope = opts
        .root
        .as_ref()
        .map(std::fs::canonicalize)
        .transpose()
        .map_err(ApiError::io)?
        .unwrap_or(home.clone());
    let start = Instant::now();
    let mut roots = vec![];
    let mut issues = vec![];
    for module in &opts.modules {
        let method = if module == "developer" {
            "developer.candidates"
        } else {
            "cleanup.candidates"
        };
        let inventory = macctl_providers::inspect(method, json!({"home":home}), engine.offline)
            .ok_or_else(|| ApiError::unsupported(method))??;
        if let Some(items) = inventory["items"].as_array() {
            for item in items {
                if item["availability"] != "available"
                    || matches!(
                        item["category"].as_str(),
                        Some("cleanup.downloads" | "cleanup.installers")
                    )
                {
                    continue;
                }
                let path: PathValue = decode(item["path"].clone())?;
                let path = path.to_path()?;
                if path.starts_with(&scope) && path.is_dir() {
                    roots.push(path);
                } else if scope.starts_with(&path) && path.is_dir() {
                    roots.push(scope.clone());
                }
            }
        }
    }
    roots.sort_by(|a, b| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then_with(|| a.cmp(b))
    });
    roots.dedup();
    let mut selected_roots: Vec<PathBuf> = vec![];
    for path in roots {
        if !selected_roots.iter().any(|p| path.starts_with(p)) {
            selected_roots.push(path);
        }
    }
    let id = new_id("s");
    let mut result = Scan {
        summary: ScanSummary {
            id: id.clone(),
            root: PathValue::from_path(&scope),
            root_identity: macctl_macos::identity(&scope)?,
            observed_at: now(),
            finished_at: now(),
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
        },
        candidates: vec![],
    };
    let mut identities = HashSet::new();
    for root in selected_roots {
        if start.elapsed().as_millis() >= opts.budget_ms as u128
            || result.summary.visited_entries >= opts.max_entries as u64
        {
            issues.push(ScanIssue {
                code: "BUDGET_EXHAUSTED".into(),
                path: Some(PathValue::from_path(&root)),
            });
            break;
        }
        let root_text = root
            .to_str()
            .ok_or_else(|| ApiError::invalid("Provider root must be UTF-8"))?;
        let scanned = macctl_macos::scan_controlled(
            ScanOptions {
                root: root_text.into(),
                budget_ms: opts
                    .budget_ms
                    .saturating_sub(start.elapsed().as_millis() as u64),
                max_entries: opts
                    .max_entries
                    .saturating_sub(result.summary.visited_entries as usize),
                modules: vec!["storage".into()],
            },
            &|| engine.is_cancelled(),
            &|s| {
                engine.emit(json!({"type":"scan.progress","scan_id":id,"visited_entries":s.visited_entries}))
            },
        );
        match scanned {
            Ok(scan) => {
                result.summary.visited_entries += scan.summary.visited_entries;
                result.summary.excluded_symlinks += scan.summary.excluded_symlinks;
                result.summary.excluded_mounts += scan.summary.excluded_mounts;
                result.summary.duplicate_links += scan.summary.duplicate_links;
                issues.extend(scan.summary.issues);
                for mut candidate in scan.candidates {
                    if identities.insert((candidate.identity.device, candidate.identity.inode)) {
                        candidate.scan_id = id.clone();
                        result.summary.logical_bytes = result
                            .summary
                            .logical_bytes
                            .saturating_add(candidate.logical_bytes);
                        result.summary.allocated_bytes = result
                            .summary
                            .allocated_bytes
                            .saturating_add(candidate.allocated_bytes);
                        result.candidates.push(candidate);
                    } else {
                        result.summary.duplicate_links += 1;
                    }
                }
            }
            Err(e) => issues.push(ScanIssue {
                code: e.code,
                path: Some(PathValue::from_path(&root)),
            }),
        }
    }
    result.summary.file_count = result.candidates.len() as u64;
    result.summary.complete = issues.is_empty();
    result.summary.omitted_issues = issues.len().saturating_sub(100) as u64;
    result.summary.issues = issues.into_iter().take(100).collect();
    result.summary.finished_at = now();
    result.candidates.sort_by(|a, b| {
        b.logical_bytes
            .cmp(&a.logical_bytes)
            .then_with(|| a.path.display.cmp(&b.path.display))
    });
    Ok(result)
}
