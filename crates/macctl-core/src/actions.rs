//! Shared provider-to-executor contract, independent of the CLI and UI.
use crate::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub kind: String,
    pub path: Option<crate::PathValue>,
    pub destination: Option<crate::PathValue>,
    #[serde(default)]
    pub params: Value,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionSpec {
    pub id: String,
    pub kind: String,
    pub params: Value,
    pub expected: Value,
    pub irreversible: bool,
    pub estimated_bytes: u64,
}
pub trait ActionBackend {
    fn on_event(&self, _event: &Value) {}
    fn is_cancelled(&self) -> bool {
        false
    }
    fn validate(&self, action: &ActionSpec) -> Result<()>;
    fn execute(&self, action: &ActionSpec) -> Result<Value>;
    fn reconcile(&self, action: &ActionSpec, receipt: Option<&Value>) -> Result<Value>;
}
