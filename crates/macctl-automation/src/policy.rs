use crate::{
    Runner, invoke,
    store::Store,
    types::{Policy, PolicyRun},
};
use macctl_core::{ApiError, PathValue, Result, decode};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};
pub(crate) fn validate(p: &Policy) -> Result<()> {
    if p.name.trim().is_empty()
        || p.roots.is_empty()
        || p.roots.len() > 32
        || p.categories.is_empty()
        || p.action_kinds.is_empty()
        || p.allowed_risks.is_empty()
        || p.max_items == 0
        || p.max_items > 100_000
        || p.max_bytes == 0
    {
        return Err(ApiError::invalid(
            "Policy requires name, bounded roots/categories/actions/risks and positive item/byte limits (at most 100000 items)",
        ));
    }
    for root in &p.roots {
        let path = Path::new(root);
        if !path.is_absolute()
            || path == Path::new("/")
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        {
            return Err(ApiError::invalid(
                "Policy roots must be explicit absolute directories, excluding /",
            ));
        }
        let canonical = std::fs::canonicalize(path).map_err(ApiError::io)?;
        if canonical != path || !canonical.is_dir() {
            return Err(ApiError::invalid(
                "Policy roots must be canonical directories without symlink aliases",
            ));
        }
    }
    if p.categories.iter().any(|v| v.is_empty() || v == "*")
        || p.allowed_risks
            .iter()
            .any(|v| !["low", "medium", "high"].contains(&v.as_str()))
        || p.action_kinds
            .iter()
            .any(|v| !["files.trash", "files.delete"].contains(&v.as_str()))
    {
        return Err(ApiError::invalid(
            "Policy category/risk/action allowlists must be explicit; supported actions: files.trash, files.delete",
        ));
    }
    if p.action_kinds.contains(&"files.delete".into()) && !p.allow_irreversible {
        return Err(ApiError::invalid(
            "files.delete requires allow_irreversible",
        ));
    }
    if p.modules.is_empty()
        || p.modules
            .iter()
            .any(|v| !["storage", "cleanup", "developer"].contains(&v.as_str()))
    {
        return Err(ApiError::invalid("Unsupported policy scan module"));
    }
    Ok(())
}
fn path(value: &Value) -> Option<PathBuf> {
    serde_json::from_value::<PathValue>(value.clone())
        .ok()?
        .to_path()
        .ok()
}
fn bounded(path: &Path, root: &Path) -> bool {
    path.is_absolute()
        && path != root
        && path.starts_with(root)
        && !path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
}
pub(crate) fn run(s: &Store, p: &PolicyRun, r: &dyn Runner) -> Result<Value> {
    let stored = s.get("policy", &p.id)?;
    let version = stored["version"]
        .as_u64()
        .ok_or_else(|| ApiError::invalid("Invalid policy version"))?;
    if p.version.is_some_and(|v| v != version) {
        return Err(crate::store::conflict());
    }
    let policy: Policy = decode(stored["policy"].clone())?;
    validate(&policy)?;
    let authority = json!({"id":p.id,"version":version});
    let mut remaining_items = policy.max_items;
    let mut remaining_bytes = policy.max_bytes;
    let mut runs = vec![];
    let mut skipped = vec![];
    let mut selected_paths = HashSet::new();
    let mut current_root = json!({});
    let outcome = (|| -> Result<Value> {
        for root in &policy.roots {
            current_root = json!({"root":root,"stage":"scan"});
            let (scan, _) = invoke(
                r,
                "scan",
                json!({"root":root,"modules":policy.modules,"max_entries":1_000_000,"budget_ms":60_000}),
            )?;
            current_root["scan_id"] = scan
                .get("id")
                .cloned()
                .unwrap_or_else(|| scan["summary"]["id"].clone());
            if scan["complete"]
                .as_bool()
                .or_else(|| scan["summary"]["complete"].as_bool())
                != Some(true)
            {
                return Err(ApiError::new(
                    "INCOMPLETE_SCAN",
                    "Policy will not act on an incomplete scan",
                    3,
                ));
            }
            let scan_id = scan["id"]
                .as_str()
                .or_else(|| scan["summary"]["id"].as_str())
                .ok_or_else(|| ApiError::invalid("Scan response omitted id"))?;
            current_root["stage"] = json!("candidates.list");
            let mut cursor: Option<String> = None;
            let mut cursors = HashSet::new();
            let mut selected = vec![];
            let mut paths = HashSet::new();
            let mut bytes = 0u64;
            let kind = if policy.action_kinds.contains(&"files.trash".into()) {
                "files.trash"
            } else {
                "files.delete"
            };
            for page in 0..1001 {
                if page == 1000 {
                    return Err(ApiError::invalid(
                        "Candidate pagination exceeded scan bound",
                    ));
                }
                let (items, meta) = invoke(
                    r,
                    "candidates.list",
                    json!({"scan_id":scan_id,"limit":1000,"cursor":cursor}),
                )?;
                let candidates = items["items"]
                    .as_array()
                    .or_else(|| items["candidates"].as_array())
                    .ok_or_else(|| ApiError::invalid("Candidate response omitted items"))?;
                for c in candidates {
                    let id = c["id"]
                        .as_str()
                        .ok_or_else(|| ApiError::invalid("Candidate omitted id"))?;
                    let target = path(&c["path"]);
                    let size = c["logical_bytes"]
                        .as_u64()
                        .map(|b| b.max(c["allocated_bytes"].as_u64().unwrap_or(0)));
                    let eligible = c["automatic_eligible"] == true
                        && c["in_use"] == "no"
                        && c["category"]
                            .as_str()
                            .is_some_and(|v| policy.categories.iter().any(|x| x == v))
                        && c["risk"]
                            .as_str()
                            .is_some_and(|v| policy.allowed_risks.iter().any(|x| x == v))
                        && c["supported_actions"]
                            .as_array()
                            .is_some_and(|a| a.iter().any(|x| x == kind))
                        && target.as_ref().is_some_and(|t| {
                            bounded(t, Path::new(root)) && !selected_paths.contains(t)
                        })
                        && size.is_some_and(|b| b <= remaining_bytes)
                        && remaining_items > 0;
                    if !eligible {
                        skipped
                            .push(json!({"candidate_id":id,"reason":"outside_policy_or_budget"}));
                        continue;
                    }
                    let target = target.expect("checked");
                    let size = size.expect("checked");
                    remaining_items -= 1;
                    remaining_bytes -= size;
                    bytes += size;
                    paths.insert(target.clone());
                    selected_paths.insert(target);
                    selected.push(id.to_string());
                }
                cursor = meta["next_cursor"]
                    .as_str()
                    .or_else(|| items["next_cursor"].as_str())
                    .map(str::to_owned);
                if let Some(c) = &cursor {
                    if !cursors.insert(c.clone()) {
                        return Err(ApiError::invalid("Repeated candidate cursor"));
                    }
                } else {
                    break;
                }
            }
            if selected.is_empty() {
                continue;
            }
            current_root["stage"] = json!("plan.create");
            let (plan, _) = invoke(
                r,
                "plan.create",
                json!({"scan_id":scan_id,"candidate_ids":selected,"mode":if kind=="files.trash"{"trash"}else{"delete"},"policy":authority}),
            )?;
            current_root["plan_id"] = plan["id"].clone();
            current_root["stage"] = json!("plan.verify");
            verify_plan(&plan, &policy, &paths, bytes, kind)?;
            // A concurrent policy revocation/version edit invalidates automatic acceptance.
            if s.get("policy", &p.id)?["version"] != stored["version"] {
                return Err(crate::store::conflict());
            }
            let id = plan["id"]
                .as_str()
                .ok_or_else(|| ApiError::invalid("Plan omitted id"))?;
            let digest = plan["digest"]
                .as_str()
                .ok_or_else(|| ApiError::invalid("Plan omitted digest"))?;
            current_root["stage"] = json!("plan.apply");
            let (operation, _) = invoke(
                r,
                "plan.apply",
                json!({"plan_id":id,"accept_digest":digest,"allow_irreversible":policy.allow_irreversible,"idempotency_key":format!("policy:{}:{}:{}",p.id,version,id),"policy":authority}),
            )?;
            runs.push(json!({"scan_id":scan_id,"plan_id":id,"operation_id":operation["id"],"operation":operation,"selected_items":paths.len(),"selected_bytes":bytes}));
        }
        Ok(
            json!({"policy":authority,"runs":runs,"skipped":skipped,"selected_items":policy.max_items-remaining_items,"selected_bytes":policy.max_bytes-remaining_bytes}),
        )
    })();
    outcome.map_err(|mut error| {
        if !error.details.is_object() {
            error.details = json!({"cause_details":error.details});
        }
        error.details["completed_runs"] = json!(runs);
        error.details["policy"] = authority;
        error.details["current_root"] = current_root.clone();
        if !current_root["plan_id"].is_null() {
            error.details["plan_id"] = current_root["plan_id"].clone();
        }
        if current_root["stage"] == "plan.apply" && !error.details["result"]["id"].is_null() {
            error.details["operation_id"] = error.details["result"]["id"].clone();
        }
        error.details["partial"] =
            json!(!runs.is_empty() || !error.details["operation_id"].is_null());
        error
    })
}
fn verify_plan(
    plan: &Value,
    p: &Policy,
    paths: &HashSet<PathBuf>,
    budget: u64,
    kind: &str,
) -> Result<()> {
    let actions = plan["actions"]
        .as_array()
        .ok_or_else(|| ApiError::invalid("Plan omitted frozen actions"))?;
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for a in actions {
        let target = path(&a["params"]["path"])
            .or_else(|| path(&a["path"]))
            .ok_or_else(|| ApiError::new("POLICY_VIOLATION", "Plan action omitted target", 5))?;
        total = total
            .checked_add(
                a["estimated_bytes"]
                    .as_u64()
                    .ok_or_else(|| ApiError::invalid("Action omitted estimated bytes"))?,
            )
            .ok_or_else(|| ApiError::invalid("Plan size overflow"))?;
        if a["kind"] != kind
            || !paths.contains(&target)
            || !seen.insert(target)
            || a["irreversible"]
                .as_bool()
                .is_none_or(|v| v && !p.allow_irreversible)
        {
            return Err(ApiError::new(
                "POLICY_VIOLATION",
                "Frozen plan exceeds selected action, scope, or risk authority",
                5,
            ));
        }
    }
    if seen != *paths || total > budget || actions.len() as u64 > p.max_items {
        return Err(ApiError::new(
            "POLICY_VIOLATION",
            "Frozen plan exceeds selected item/byte authority",
            5,
        ));
    }
    Ok(())
}
