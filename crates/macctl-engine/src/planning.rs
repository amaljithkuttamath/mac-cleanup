use crate::{Backend, Engine, wrap};
use macctl_core::*;
use macctl_store::Store;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyRef {
    pub id: String,
    pub version: u64,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionRequest {
    pub action: String,
    pub target: String,
    #[serde(default = "object")]
    pub options: Value,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreatePlan {
    /// For a reviewed cleanup batch, return the available subset and explain each omission.
    #[serde(default)]
    pub available_cleanup_only: bool,
    pub scan_id: Option<String>,
    #[serde(default)]
    pub candidate_ids: Vec<String>,
    pub mode: Option<String>,
    pub action: Option<String>,
    pub target: Option<String>,
    #[serde(default = "object")]
    pub options: Value,
    #[serde(default)]
    pub actions: Vec<ActionRequest>,
    pub policy: Option<PolicyRef>,
}
fn object() -> Value {
    json!({})
}
fn file_kind(kind: &str) -> bool {
    matches!(
        kind,
        "files.trash" | "files.delete" | "files.restore" | "files.quarantine" | "trash.purge"
    )
}
fn prepare_intents(engine: &Engine, intents: Vec<Intent>) -> Result<Vec<ActionSpec>> {
    intents
        .into_iter()
        .map(|mut i| {
            if i.kind == "files.quarantine" && i.destination.is_none() {
                let destination =
                    macctl_executor::Executor::open(&engine.state)?.quarantine_destination()?;
                i.destination = Some(PathValue::from_path(&destination));
            }
            if file_kind(&i.kind) {
                macctl_executor::prepare_file(&i)
            } else if crate::native_kind(&i.kind) {
                macctl_native_storage::prepare_external(&i)
            } else {
                macctl_providers::prepare_external(&i)
            }
        })
        .collect()
}
fn prepare_request(engine: &Engine, request: ActionRequest) -> Result<Vec<ActionSpec>> {
    if file_kind(&request.action) {
        let manual: ManualFileOptions = decode(request.options)?;
        if manual.destination.is_some() && request.action != "files.restore" {
            return Err(ApiError::invalid(
                "Only files.restore accepts destination; quarantine uses private managed storage",
            ));
        }
        let mut params = to_value(manual)?;
        if !params.is_object() {
            return Err(ApiError::invalid("Action options must be an object"));
        }
        let destination = params
            .as_object_mut()
            .and_then(|p| p.remove("destination"))
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_str()
                    .map(PathBuf::from)
                    .ok_or_else(|| ApiError::invalid("destination must be a path string"))
            })
            .transpose()?;
        let path = PathBuf::from(request.target);
        let absolute = crate::normalize_parent(if path.is_absolute() {
            path
        } else {
            std::env::current_dir().map_err(ApiError::io)?.join(path)
        });
        return prepare_intents(
            engine,
            vec![Intent {
                kind: request.action,
                path: Some(PathValue::from_path(&absolute)),
                destination: destination.as_deref().map(PathValue::from_path),
                params,
            }],
        );
    }
    if crate::native_kind(&request.action) {
        if request.action == "cloud.evict" && engine.offline {
            return Err(ApiError::new(
                "OFFLINE_RESTRICTED",
                "iCloud coordination is unavailable in offline mode",
                7,
            ));
        }
        let target = if PathBuf::from(&request.target).is_absolute() {
            crate::normalize_parent(PathBuf::from(&request.target))
                .to_string_lossy()
                .into_owned()
        } else {
            request.target
        };
        return prepare_intents(
            engine,
            vec![macctl_native_storage::prepare(
                &request.action,
                &target,
                request.options,
            )?],
        );
    }
    prepare_intents(
        engine,
        macctl_providers::prepare(
            &request.action,
            &if PathBuf::from(&request.target).is_absolute() {
                crate::normalize_parent(PathBuf::from(&request.target))
                    .to_string_lossy()
                    .into_owned()
            } else {
                request.target.clone()
            },
            crate::normalize_provider_params(request.options),
        )?,
    )
}
pub fn create(engine: &Engine, params: Value) -> Result<Response> {
    let p: CreatePlan = decode(params)?;
    let mut skipped = Vec::new();
    let open = if p.available_cleanup_only {
        if p.scan_id.is_some()
            || p.action.is_some()
            || p.actions.is_empty()
            || !p
                .actions
                .iter()
                .all(|r| matches!(r.action.as_str(), "cleanup.trash" | "cleanup.purge"))
        {
            return Err(ApiError::invalid(
                "Available cleanup requires a batch of reviewed cleanup actions",
            ));
        }
        Some(macctl_executor::open_cleanup_paths()?)
    } else {
        None
    };
    engine.ensure_state()?;
    let store = Store::open(&engine.state)?;
    let executor = macctl_executor::Executor::open(&engine.state)?;
    let mut selected = vec![];
    let mut actions = if let Some(scan_id) = p.scan_id {
        if p.action.is_some()
            || p.target.is_some()
            || !p.actions.is_empty()
            || p.options != json!({})
        {
            return Err(ApiError::invalid(
                "Use scan selection or action requests, not both",
            ));
        }
        let scan = store.load_scan(&scan_id)?;
        if !scan.summary.complete {
            return Err(ApiError::new(
                "INCOMPLETE_SCAN",
                "A complete scan is required before planning",
                2,
            ));
        }
        if p.candidate_ids.is_empty() {
            return Err(ApiError::invalid("Select at least one candidate"));
        }
        let kind = match p.mode.as_deref().unwrap_or("trash") {
            "trash" => "files.trash",
            "delete" => "files.delete",
            _ => return Err(ApiError::invalid("mode must be trash or delete")),
        };
        let mut ids = std::collections::HashSet::new();
        let mut intents = vec![];
        for id in p.candidate_ids {
            if !ids.insert(id.clone()) {
                return Err(ApiError::invalid("Duplicate candidate selection"));
            }
            let candidate = scan
                .candidates
                .iter()
                .find(|c| c.id == id)
                .ok_or_else(|| ApiError::invalid(format!("Unknown candidate: {id}")))?
                .clone();
            let path = candidate.path.to_path()?;
            if macctl_macos::identity(&path)? != candidate.identity {
                return Err(ApiError::new(
                    "PLAN_STALE",
                    "Candidate changed since scan",
                    5,
                ));
            }
            let mut opts = json!({});
            if let Some(guard) = &candidate.provider_guard {
                opts["provider_guard"] = guard.clone();
            }
            intents.push(Intent {
                kind: kind.into(),
                path: Some(candidate.path.clone()),
                destination: None,
                params: opts,
            });
            selected.push(candidate);
        }
        if let Some(policy) = &p.policy {
            verify_policy(engine, policy, &selected, kind)?;
        }
        prepare_intents(engine, intents)?
    } else {
        if p.policy.is_some() || !p.candidate_ids.is_empty() || p.mode.is_some() {
            return Err(ApiError::invalid(
                "Policy and candidate selection require a scan",
            ));
        }
        let requests = if let Some(action) = p.action {
            if !p.actions.is_empty() {
                return Err(ApiError::invalid("Use action or actions"));
            }
            vec![ActionRequest {
                action,
                target: p
                    .target
                    .ok_or_else(|| ApiError::invalid("target is required"))?,
                options: p.options,
            }]
        } else {
            if p.target.is_some() || p.options != json!({}) {
                return Err(ApiError::invalid("target/options require action"));
            }
            p.actions
        };
        if requests.is_empty() {
            return Err(ApiError::invalid(
                "Provide scan selection or typed action requests",
            ));
        }
        let mut actions = vec![];
        for request in requests {
            if let Some(open) = &open {
                let path = request.target.clone();
                if open.contains(&crate::normalize_parent(PathBuf::from(&path))) {
                    skipped.push(json!({"path":path,"reason":"In use by an open process"}));
                    continue;
                }
                let prepared = prepare_request(engine, request).and_then(|mut prepared| {
                    for action in &mut prepared {
                        executor.prepare_cleanup_destination(action)?;
                        action.expected["check_open_files"] = json!(true);
                    }
                    Ok(prepared)
                });
                match prepared {
                    Ok(prepared) => actions.extend(prepared),
                    Err(e) => skipped.push(json!({"path":path,"reason":e.message})),
                }
            } else {
                actions.extend(prepare_request(engine, request)?);
            }
        }
        actions
    };
    if let Some(reference) = &p.policy {
        verify_frozen(engine, reference, &actions)?;
        for a in &mut actions {
            a.expected["policy_ref"] = to_value(reference)?;
        }
    }
    let backend = Backend {
        provider: macctl_providers::Providers {
            offline: engine.offline,
        },
        cancel_file: engine.cancel_file.clone(),
        events: engine.events.clone(),
        cancellation: engine.cancellation.clone(),
        deadline: engine.deadline,
    };
    if p.available_cleanup_only && !actions.is_empty() {
        let active = macctl_executor::open_cleanup_paths()?;
        let mut ready = Vec::with_capacity(actions.len());
        for action in actions {
            match executor.validate_cleanup_item(&action, &backend, &active) {
                Ok(()) => ready.push(action),
                Err(error) if macctl_executor::cleanup_item_unavailable(&error) => {
                    skipped.push(
                        json!({"path":action.params["path"]["display"],"reason":error.message}),
                    );
                }
                Err(error) => return Err(error),
            }
        }
        actions = ready;
    }
    if p.available_cleanup_only && actions.is_empty() {
        return Ok(wrap(json!({"actions":[],"skipped":skipped})));
    }
    let mut plan = executor.create_plan(actions)?;
    let id = plan["id"]
        .as_str()
        .ok_or_else(|| ApiError::new("INTERNAL_ERROR", "Plan ID absent", 1))?;
    if !p.available_cleanup_only {
        executor.validate_plan(id, &backend)?;
    }
    if let Some(policy) = p.policy {
        store.save_resource(
            "policy_binding",
            id,
            &json!({"policy":policy,"candidates":selected,"kind":plan["actions"][0]["kind"]}),
        )?;
    }
    if p.available_cleanup_only {
        // The full manifests stay in the digest-bound store. The sheet only needs review metadata.
        for action in plan["actions"].as_array_mut().unwrap() {
            action.as_object_mut().unwrap().remove("expected");
        }
        plan["skipped"] = json!(skipped);
    }
    Ok(wrap(plan))
}
fn verify_policy(
    engine: &Engine,
    reference: &PolicyRef,
    items: &[Candidate],
    kind: &str,
) -> Result<()> {
    let r = engine.execute(Request {
        api_version: 1,
        request_id: None,
        method: "policies.inspect".into(),
        params: json!({"id":reference.id}),
    });
    if let Some(e) = r.error {
        return Err(e);
    }
    if r.data["version"] != reference.version {
        return Err(ApiError::new("POLICY_CHANGED", "Policy version changed", 6));
    }
    let policy = &r.data["policy"];
    let strings = |key: &str| -> Vec<&str> {
        policy[key]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    };
    if !strings("action_kinds").contains(&kind) {
        return Err(ApiError::new(
            "POLICY_DENIED",
            "Action kind not permitted",
            4,
        ));
    }
    if kind == "files.delete" && policy["allow_irreversible"] != true {
        return Err(ApiError::new(
            "POLICY_DENIED",
            "Irreversible action not permitted",
            4,
        ));
    }
    let roots: Vec<PathBuf> = strings("roots").iter().map(PathBuf::from).collect();
    let cats = strings("categories");
    let risks = strings("allowed_risks");
    let bytes = items
        .iter()
        .try_fold(0u64, |sum, c| sum.checked_add(c.logical_bytes))
        .ok_or_else(|| ApiError::invalid("Byte total overflow"))?;
    if items.len() as u64 > policy["max_items"].as_u64().unwrap_or(0)
        || bytes > policy["max_bytes"].as_u64().unwrap_or(0)
    {
        return Err(ApiError::new(
            "POLICY_DENIED",
            "Selection exceeds policy limits",
            4,
        ));
    }
    for item in items {
        let path = item.path.to_path()?;
        if !item.automatic_eligible
            || item.in_use != "no"
            || !cats.contains(&item.category.as_str())
            || !risks.contains(&item.risk.as_str())
            || !roots.iter().any(|r| path.starts_with(r))
            || !item.supported_actions.iter().any(|a| a == kind)
        {
            return Err(ApiError::new(
                "POLICY_DENIED",
                "Candidate does not meet policy constraints",
                4,
            ));
        }
    }
    Ok(())
}
pub fn authorize_policy_apply(engine: &Engine, mut params: Value) -> Result<Value> {
    let object = params
        .as_object_mut()
        .ok_or_else(|| ApiError::invalid("apply params must be an object"))?;
    let supplied = object
        .remove("policy")
        .map(decode::<PolicyRef>)
        .transpose()?;
    let id = object
        .get("plan_id")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::invalid("plan_id required"))?;
    let binding = Store::open(&engine.state)?.resource("policy_binding", id)?;
    if let Some(binding) = binding {
        let reference: PolicyRef = decode(binding["policy"].clone())?;
        if supplied
            .as_ref()
            .is_some_and(|s| s.id != reference.id || s.version != reference.version)
        {
            return Err(ApiError::new(
                "POLICY_DENIED",
                "Policy does not match plan",
                4,
            ));
        }
        let candidates: Vec<Candidate> = decode(binding["candidates"].clone())?;
        verify_policy(
            engine,
            &reference,
            &candidates,
            binding["kind"].as_str().unwrap_or(""),
        )?;
        let plan = macctl_executor::Executor::open(&engine.state)?.inspect_plan(id)?;
        let actions: Vec<ActionSpec> = decode(plan["actions"].clone())?;
        verify_frozen(engine, &reference, &actions)?;
        if actions
            .iter()
            .any(|a| a.expected["policy_ref"] != to_value(&reference).unwrap_or(Value::Null))
        {
            return Err(ApiError::new(
                "POLICY_DENIED",
                "Digest-bound policy reference mismatch",
                4,
            ));
        }
    } else {
        if supplied.is_some() {
            return Err(ApiError::new(
                "POLICY_DENIED",
                "Plan is not bound to a policy",
                4,
            ));
        }
        let plan = macctl_executor::Executor::open(&engine.state)?.inspect_plan(id)?;
        if plan["actions"].as_array().is_some_and(|actions| {
            actions
                .iter()
                .any(|a| !a["expected"]["policy_ref"].is_null())
        }) {
            return Err(ApiError::new(
                "POLICY_DENIED",
                "Policy-bound plan is missing its authority record",
                4,
            ));
        }
    }
    Ok(params)
}

fn verify_frozen(engine: &Engine, reference: &PolicyRef, actions: &[ActionSpec]) -> Result<()> {
    let response = engine.execute(Request {
        api_version: 1,
        request_id: None,
        method: "policies.inspect".into(),
        params: json!({"id":reference.id}),
    });
    if let Some(error) = response.error {
        return Err(error);
    }
    if response.data["version"] != reference.version {
        return Err(ApiError::new("POLICY_CHANGED", "Policy version changed", 6));
    }
    frozen_bounds(&response.data["policy"], actions)
}
fn frozen_bounds(policy: &Value, actions: &[ActionSpec]) -> Result<()> {
    let total = actions
        .iter()
        .try_fold(0u64, |n, a| n.checked_add(a.estimated_bytes))
        .ok_or_else(|| ApiError::new("POLICY_DENIED", "Frozen byte total overflow", 4))?;
    let roots: Vec<PathBuf> = policy["roots"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    if actions.len() as u64 > policy["max_items"].as_u64().unwrap_or(0)
        || total > policy["max_bytes"].as_u64().unwrap_or(0)
    {
        return Err(ApiError::new(
            "POLICY_DENIED",
            "Frozen plan exceeds policy limits",
            4,
        ));
    }
    for action in actions {
        let path: PathValue = decode(action.params["path"].clone())?;
        if !roots
            .iter()
            .any(|r| path.to_path().is_ok_and(|p| p.starts_with(r)))
            || !policy["action_kinds"]
                .as_array()
                .is_some_and(|k| k.iter().any(|k| k == &action.kind))
            || (action.irreversible && policy["allow_irreversible"] != true)
        {
            return Err(ApiError::new(
                "POLICY_DENIED",
                "Frozen action exceeds policy scope",
                4,
            ));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_bytes_cannot_exceed_policy_even_if_cached_estimate_did() {
        let policy = json!({"roots":["/fixture"],"max_items":2,"max_bytes":5,"action_kinds":["files.trash"]});
        let a = ActionSpec {
            id: "a".into(),
            kind: "files.trash".into(),
            params: json!({"path":{"display":"/fixture/file","bytes_base64":null}}),
            expected: json!({}),
            irreversible: false,
            estimated_bytes: 6,
        };
        assert_eq!(
            frozen_bounds(&policy, &[a]).unwrap_err().code,
            "POLICY_DENIED"
        );
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ManualFileOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<String>,
    #[serde(default)]
    acknowledge_activity_unknown: bool,
}
pub(crate) fn file_schema(kind: &str) -> Option<Value> {
    if !file_kind(kind) {
        return None;
    }
    Some(
        json!({"type":"object","additionalProperties":false,"required":["target"],"properties":{"target":{"type":"string"},"options":schemars::schema_for!(ManualFileOptions)}}),
    )
}

pub(crate) fn bind_retry(engine: &Engine, params: &Value, plan: &Value) -> Result<()> {
    let response = engine.execute(Request {
        api_version: 1,
        request_id: None,
        method: "operations.inspect".into(),
        params: params.clone(),
    });
    if let Some(error) = response.error {
        return Err(error);
    }
    let source = response.data["plan_id"]
        .as_str()
        .ok_or_else(|| ApiError::invalid("Original plan ID missing"))?;
    let store = Store::open(&engine.state)?;
    if let Some(binding) = store.resource("policy_binding", source)? {
        let id = plan["id"]
            .as_str()
            .ok_or_else(|| ApiError::invalid("Retry plan ID missing"))?;
        store.save_resource("policy_binding", id, &binding)?;
    }
    Ok(())
}

#[cfg(test)]
mod policy_recovery_tests {
    use super::*;
    #[test]
    fn policy_reference_cannot_apply_without_authority_record() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("file");
        std::fs::write(&file, b"keep").unwrap();
        let engine = Engine::new(t.path().join("state"));
        engine.ensure_state().unwrap();
        let canonical = std::fs::canonicalize(&file).unwrap();
        let mut action = macctl_executor::prepare_file(&Intent {
            kind: "files.delete".into(),
            path: Some(PathValue::from_path(&canonical)),
            destination: None,
            params: json!({}),
        })
        .unwrap();
        action.expected["policy_ref"] = json!({"id":"pol_missing","version":1});
        let plan = macctl_executor::Executor::open(engine.state_dir())
            .unwrap()
            .create_plan(vec![action])
            .unwrap();
        let result = authorize_policy_apply(
            &engine,
            json!({"plan_id":plan["id"],"accept_digest":plan["digest"],"idempotency_key":"retry","allow_irreversible":true}),
        );
        assert_eq!(result.unwrap_err().code, "POLICY_DENIED");
        assert!(file.exists());
    }
}
