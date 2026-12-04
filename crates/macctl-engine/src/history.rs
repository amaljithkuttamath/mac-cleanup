use crate::{Engine, wrap};
use macctl_core::*;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct List {
    #[serde(default = "limit")]
    limit: usize,
    cursor: Option<String>,
}
fn limit() -> usize {
    100
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Resource {
    kind: String,
    id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Prune {
    #[serde(default)]
    scan_ids: Vec<String>,
    #[serde(default)]
    resources: Vec<Resource>,
}
pub(crate) fn handle(engine: &Engine, method: &str, params: Value) -> Option<Result<Response>> {
    if !["scans.list", "history.prune"].contains(&method) {
        return None;
    }
    Some((|| {
        engine.ensure_state()?;
        let store = macctl_store::Store::open(&engine.state)?;
        match method {
            "scans.list" => {
                let p: List = decode(params)?;
                let (items, next) = store.list_scans(p.limit, p.cursor.as_deref())?;
                let mut response = wrap(json!({"items":items}));
                response.meta["next_cursor"] = json!(next);
                response.meta["freshness"] = json!("cached");
                Ok(response)
            }
            _ => {
                let p: Prune = decode(params)?;
                Ok(wrap(
                    store.prune_history(
                        &p.scan_ids,
                        &p.resources
                            .into_iter()
                            .map(|r| (r.kind, r.id))
                            .collect::<Vec<_>>(),
                    )?,
                ))
            }
        }
    })())
}
pub(crate) fn schema(method: &str) -> Option<Value> {
    match method {
        "scans.list" => Some(serde_json::to_value(schemars::schema_for!(List)).unwrap()),
        "history.prune" => Some(serde_json::to_value(schemars::schema_for!(Prune)).unwrap()),
        _ => None,
    }
}
pub(crate) fn methods() -> Vec<Value> {
    ["scans.list","history.prune"].iter().map(|m|json!({"method":m,"availability":"available","side_effect":if *m=="history.prune"{"local_state"}else{"inspect"},"network":false,"background":false})).collect()
}
