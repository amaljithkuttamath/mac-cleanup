use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub name: String,
    pub roots: Vec<String>,
    pub categories: Vec<String>,
    pub action_kinds: Vec<String>,
    pub max_items: u64,
    pub max_bytes: u64,
    pub allowed_risks: Vec<String>,
    #[serde(default)]
    pub allow_irreversible: bool,
    #[serde(default = "modules")]
    pub modules: Vec<String>,
}
fn modules() -> Vec<String> {
    vec!["cleanup".into(), "developer".into()]
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub name: String,
    pub policy_id: String,
    pub policy_version: u64,
    #[serde(default)]
    pub interval_seconds: Option<u64>,
    #[serde(default)]
    pub daily_at: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "timezone")]
    pub timezone: String,
}
fn yes() -> bool {
    true
}
fn timezone() -> String {
    "UTC".into()
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyCreate {
    pub policy: Policy,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyUpdate {
    pub id: String,
    pub version: u64,
    pub policy: Policy,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleCreate {
    pub schedule: Schedule,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleUpdate {
    pub id: String,
    pub version: u64,
    pub schedule: Schedule,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Versioned {
    pub id: String,
    pub version: u64,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobStart {
    pub request: macctl_core::Request,
    #[serde(default = "yes")]
    pub detach: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Events {
    pub id: String,
    #[serde(default)]
    pub after: u64,
    #[serde(default = "limit")]
    pub limit: u64,
}
fn limit() -> u64 {
    100
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Install {
    #[serde(default = "tick")]
    pub interval_seconds: u64,
}
fn tick() -> u64 {
    60
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyRun {
    pub id: String,
    #[serde(default)]
    pub version: Option<u64>,
}
