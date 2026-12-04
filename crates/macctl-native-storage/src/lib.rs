//! Native, exact-resource iCloud eviction and APFS snapshot operations.
mod cloud;
mod command;
mod images;
mod monitors;
mod native;
mod snapshots;
use macctl_core::{ActionBackend, ActionSpec, ApiError, Intent, PathValue, Result, decode};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
fn stale(message: &str) -> ApiError {
    ApiError::new("PLAN_STALE", message, 5)
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CloudOptions {
    path: Option<String>,
    #[serde(default = "limit")]
    limit: usize,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SnapshotOptions {
    #[serde(default = "root")]
    volume: String,
    #[serde(default = "limit")]
    limit: usize,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DeleteOptions {
    volume: String,
}
fn limit() -> usize {
    100
}
fn root() -> String {
    "/".into()
}
fn check_limit(limit: usize) -> Result<()> {
    if !(1..=1000).contains(&limit) {
        return Err(ApiError::invalid("limit must be 1..=1000"));
    }
    Ok(())
}
pub fn inspect(method: &str, params: Value) -> Option<Result<Value>> {
    match method {
        "performance.monitors" => Some(monitors::inspect(params)),
        "images.similar" => Some(images::inspect(params)),
        "storage.cloud" => Some((|| {
            let p: CloudOptions = decode(params)?;
            check_limit(p.limit)?;
            cloud::inspect(p.path.as_deref(), p.limit)
        })()),
        "storage.snapshots" => Some((|| {
            let p: SnapshotOptions = decode(params)?;
            check_limit(p.limit)?;
            snapshots::inspect(&p.volume, p.limit)
        })()),
        _ => None,
    }
}
pub fn prepare(kind: &str, target: &str, options: Value) -> Result<Intent> {
    match kind {
        "cloud.evict" => {
            let _: macctl_core::Empty = decode(options)?;
            if !Path::new(target).is_absolute() {
                return Err(ApiError::invalid(
                    "cloud.evict target must be an absolute file path",
                ));
            }
            Ok(Intent {
                kind: kind.into(),
                path: Some(PathValue::from_path(Path::new(target))),
                destination: None,
                params: json!({}),
            })
        }
        "snapshots.delete" => {
            let p: DeleteOptions = decode(options)?;
            snapshots::volume_argument(&p.volume)?;
            Ok(Intent {
                kind: kind.into(),
                path: None,
                destination: None,
                params: json!({"volume":p.volume,"uuid":snapshots::uuid(target)?}),
            })
        }
        _ => Err(ApiError::unsupported(kind)),
    }
}
pub fn prepare_external(intent: &Intent) -> Result<ActionSpec> {
    if intent.destination.is_some() {
        return Err(ApiError::invalid(
            "Native storage intents do not accept destination",
        ));
    }
    match intent.kind.as_str() {
        "cloud.evict" => {
            let _: macctl_core::Empty = decode(intent.params.clone())?;
            cloud::prepare(
                &intent
                    .path
                    .as_ref()
                    .ok_or_else(|| ApiError::invalid("Cloud file path required"))?
                    .to_path()?,
            )
        }
        "snapshots.delete" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct P {
                volume: String,
                uuid: String,
            }
            if intent.path.is_some() {
                return Err(ApiError::invalid(
                    "Snapshot actions use volume and UUID, not file paths",
                ));
            }
            let p: P = decode(intent.params.clone())?;
            snapshots::prepare(&p.volume, &p.uuid)
        }
        _ => Err(ApiError::unsupported(&intent.kind)),
    }
}
#[derive(Default)]
pub struct NativeStorage;
impl ActionBackend for NativeStorage {
    fn validate(&self, a: &ActionSpec) -> Result<()> {
        match a.kind.as_str() {
            "cloud.evict" => cloud::validate(a),
            "snapshots.delete" => snapshots::validate(a),
            _ => Err(ApiError::unsupported(&a.kind)),
        }
    }
    fn execute(&self, a: &ActionSpec) -> Result<Value> {
        match a.kind.as_str() {
            "cloud.evict" => cloud::execute(a),
            "snapshots.delete" => snapshots::execute(a),
            _ => Err(ApiError::unsupported(&a.kind)),
        }
    }
    fn reconcile(&self, a: &ActionSpec, r: Option<&Value>) -> Result<Value> {
        match a.kind.as_str() {
            "cloud.evict" => cloud::reconcile(a, r),
            "snapshots.delete" => snapshots::reconcile(a, r),
            _ => Err(ApiError::unsupported(&a.kind)),
        }
    }
}
pub fn methods() -> Vec<Value> {
    ["storage.cloud","storage.snapshots","performance.monitors","images.similar"].iter().map(|method|json!({"method":method,"provider":"macctl.native-storage","availability":if cfg!(target_os="macos"){"available"}else{"unsupported_os"},"side_effect":"inspect","network":false,"background":false,"resource_availability":"reported_per_resource","deadline_support":if *method=="storage.cloud"{"synchronous native metadata; no forcible timeout"}else{"bounded diskutil subprocesses"}})).collect()
}
pub fn action_methods() -> Vec<Value> {
    ["cloud.evict","snapshots.delete"].iter().map(|kind|json!({"action":kind,"provider":"macctl.native-storage","availability":if cfg!(target_os="macos"){"available"}else{"unsupported_os"},"side_effect":"target_mutation","plan_required":true,"network":*kind=="cloud.evict","irreversible":*kind=="snapshots.delete","automatic_eligible":false,"deadline_support":if *kind=="cloud.evict"{"native call is noninterruptible; cancellation at action boundaries"}else{"bounded child process; timed-out filesystem effect may require reconciliation"},"resource_availability":"validated_during_planning","required_access":if *kind=="snapshots.delete"{"disk_ownership_verified_by_macos; no elevation"}else{"fully_uploaded_current_user_iCloud_file"}})).collect()
}
pub fn schema(method: &str) -> Option<Value> {
    match method {
        "images.similar" => {
            Some(serde_json::to_value(schemars::schema_for!(images::Options)).unwrap())
        }
        "performance.monitors" => {
            Some(serde_json::to_value(schemars::schema_for!(monitors::Options)).unwrap())
        }
        "storage.cloud" => Some(serde_json::to_value(schemars::schema_for!(CloudOptions)).unwrap()),
        "storage.snapshots" => {
            Some(serde_json::to_value(schemars::schema_for!(SnapshotOptions)).unwrap())
        }
        _ => None,
    }
}
pub fn action_schema(kind: &str) -> Option<Value> {
    let options = match kind {
        "cloud.evict" => json!({"type":"object","additionalProperties":false,"properties":{}}),
        "snapshots.delete" => serde_json::to_value(schemars::schema_for!(DeleteOptions)).unwrap(),
        _ => return None,
    };
    Some(
        json!({"type":"object","additionalProperties":false,"required":["target","options"],"properties":{"target":{"type":"string","description":if kind=="cloud.evict"{"Absolute file path"}else{"Exact snapshot UUID"}},"options":options}}),
    )
}
#[cfg(test)]
mod tests;
