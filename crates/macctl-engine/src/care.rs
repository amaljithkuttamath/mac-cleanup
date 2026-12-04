use crate::Engine;
use macctl_core::*;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Options {
    #[serde(default = "modules")]
    modules: Vec<String>,
    pub home: Option<String>,
    #[serde(default)]
    cleanup_details: bool,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default = "budget")]
    budget_ms: u64,
    #[serde(default = "entries")]
    max_entries: usize,
}
fn modules() -> Vec<String> {
    ["cleanup", "performance", "protection", "updates"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}
fn budget() -> u64 {
    5000
}
fn entries() -> usize {
    25_000
}
pub(crate) fn inspect(engine: &Engine, params: Value) -> Result<Value> {
    let o: Options = decode(params)?;
    if o.modules.is_empty()
        || o.modules.len() > 6
        || o.modules.iter().any(|m| {
            ![
                "cleanup",
                "performance",
                "protection",
                "updates",
                "duplicates",
                "malware",
            ]
            .contains(&m.as_str())
        })
    {
        return Err(ApiError::invalid(
            "Choose cleanup, performance, protection, updates, duplicates or malware",
        ));
    }
    if o.budget_ms == 0 || o.budget_ms > 30_000 || o.max_entries == 0 || o.max_entries > 100_000 {
        return Err(ApiError::invalid(
            "budget_ms 1..30000; max_entries 1..100000",
        ));
    }
    if o.modules
        .iter()
        .any(|m| m == "duplicates" || m == "malware")
        && o.roots.is_empty()
    {
        return Err(ApiError::invalid(
            "Duplicates and malware require explicit roots",
        ));
    }
    let mut results = Vec::new();
    let mut had_errors = false;
    for name in &o.modules {
        if engine.is_cancelled() {
            results.push(json!({"id":name,"status":"cancelled","data":null}));
            had_errors = true;
            break;
        }
        engine.emit(json!({"type":"care.progress","module":name,"completed":results.len(),"total":o.modules.len()}));
        let (method, mut params) = match name.as_str() {
            "cleanup" if o.cleanup_details => ("cleanup.inspect", json!({})),
            "cleanup" => (
                "scan",
                json!({"modules":["cleanup","developer"],"budget_ms":o.budget_ms,"max_entries":o.max_entries}),
            ),
            "performance" => ("performance.monitors", json!({"include_details":true})),
            "protection" => ("security.posture", json!({})),
            "updates" => ("updates.check", json!({})),
            "duplicates" => (
                "duplicates.scan",
                json!({"roots":o.roots,"max_entries":o.max_entries,"max_bytes":268435456}),
            ),
            "malware" => (
                "security.scan",
                json!({"roots":o.roots,"max_entries":o.max_entries}),
            ),
            _ => unreachable!(),
        };
        if name == "cleanup"
            && let Some(home) = &o.home
        {
            params["home"] = json!(home);
        }
        let response = engine.execute(Request {
            api_version: 1,
            request_id: None,
            method: method.into(),
            params,
        });
        let encoded =
            serde_json::to_value(response).map_err(|e| ApiError::invalid(e.to_string()))?;
        let status = encoded["status"].as_str().unwrap_or("error");
        had_errors |= status != "ok";
        results.push(json!({"id":name,"method":method,"status":status,"data":encoded["data"],"error":encoded["error"],"warnings":encoded["warnings"],"meta":encoded["meta"]}));
    }
    Ok(
        json!({"modules":results,"coverage":if had_errors{"partial"}else{"module_results"},"changes_applied":false,"security_scope":"OS posture is not a malware verdict; malware scanning is a separate explicit-root module","review_required":true}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn care_requires_explicit_content_scope_and_valid_modules() {
        let d = tempfile::tempdir().unwrap();
        let e = Engine::new(d.path());
        assert!(inspect(&e, json!({"modules":["malware"]})).is_err());
        assert!(inspect(&e, json!({"modules":["unknown"]})).is_err());
        assert!(inspect(&e, json!({"modules":["cleanup"],"budget_ms":0})).is_err());
    }
    #[test]
    fn care_preserves_errors_without_applying_changes() {
        let d = tempfile::tempdir().unwrap();
        let e = Engine::new(d.path());
        let v = inspect(
            &e,
            json!({"modules":["duplicates"],"roots":["/nonexistent/macctl-test"]}),
        )
        .unwrap();
        assert_eq!(v["changes_applied"], false);
        assert!(
            v["modules"][0]["data"]["errors"]
                .as_array()
                .is_some_and(|e| !e.is_empty())
                || !v["modules"][0]["error"].is_null()
        );
        assert_ne!(v["modules"][0]["status"], "ok");
    }
}
