use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub details: Value,
    pub suggested_actions: Vec<Value>,
    #[serde(skip)]
    pub exit_code: i32,
}
impl ApiError {
    pub fn new(code: &str, message: impl Into<String>, exit_code: i32) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
            details: json!({}),
            suggested_actions: vec![],
            exit_code,
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("INVALID_INPUT", message, 2)
    }
    pub fn unsupported(method: &str) -> Self {
        Self::new(
            "UNSUPPORTED_CAPABILITY",
            format!("{method} is not implemented in this milestone"),
            7,
        )
    }
    pub fn io(error: std::io::Error) -> Self {
        let permission = error.kind() == std::io::ErrorKind::PermissionDenied;
        Self::new(
            if permission {
                "ACCESS_DENIED"
            } else {
                "IO_ERROR"
            },
            error.to_string(),
            if permission { 4 } else { 8 },
        )
    }
}
impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ApiError {}
pub type Result<T> = std::result::Result<T, ApiError>;

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub api_version: u32,
    #[serde(default)]
    pub request_id: Option<String>,
    pub method: String,
    #[serde(default = "empty_object")]
    pub params: Value,
}
fn empty_object() -> Value {
    json!({})
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct Response {
    pub api_version: u32,
    pub request_id: Option<String>,
    pub status: String,
    pub data: Value,
    pub meta: Value,
    pub warnings: Vec<Value>,
    pub error: Option<ApiError>,
}
impl Response {
    pub fn success(data: Value) -> Self {
        Self {
            api_version: 1,
            request_id: None,
            status: "ok".into(),
            data,
            meta: json!({"observed_at":crate::now(),"duration_ms":0,"freshness":"fresh","coverage":"complete","next_cursor":null}),
            warnings: vec![],
            error: None,
        }
    }
    pub fn failure(error: ApiError) -> Self {
        let mut r = Self::success(Value::Null);
        r.status = "error".into();
        r.meta["coverage"] = json!("none");
        r.error = Some(error);
        r
    }
    pub fn exit_code(&self) -> i32 {
        self.error
            .as_ref()
            .map_or(if self.status == "partial" { 3 } else { 0 }, |e| {
                e.exit_code
            })
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Empty {}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdParams {
    pub id: String,
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SchemaParams {
    pub method: String,
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OverviewOptions {
    #[serde(default = "max_age")]
    pub max_age_ms: u64,
}
fn max_age() -> u64 {
    60_000
}
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListOptions {
    pub scan_id: String,
    pub category: Option<String>,
    pub risk: Option<String>,
    pub min_bytes: Option<u64>,
    pub automatic_eligible: Option<bool>,
    #[serde(default = "list_limit")]
    pub limit: usize,
    #[serde(default)]
    pub cursor: Option<String>,
}
fn list_limit() -> usize {
    100
}

pub fn decode<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
    serde_json::from_value(params).map_err(|e| ApiError::invalid(e.to_string()))
}
pub fn to_value<T: Serialize>(value: T) -> Result<Value> {
    serde_json::to_value(value).map_err(|e| ApiError::new("SERIALIZATION_ERROR", e.to_string(), 1))
}

pub const AVAILABLE_METHODS: &[&str] = &[
    "version",
    "capabilities",
    "schema",
    "system.info",
    "overview",
    "storage.usage",
    "scan",
    "scans.inspect",
    "candidates.list",
    "candidates.inspect",
    "plan.create",
    "plan.inspect",
    "plan.validate",
];
pub const PLANNED_METHODS: &[&str] = &[
    "plan.apply",
    "storage.volumes",
    "cleanup.candidates",
    "developer.inventory",
    "apps.list",
    "apps.uninstall",
    "updates.check",
    "duplicates.scan",
    "trash.list",
    "startup.list",
    "performance.sample",
    "processes.list",
    "maintenance.checks",
    "privacy.inventory",
    "security.posture",
    "security.scan",
    "diagnostics.collect",
    "policies.run",
    "schedules.list",
    "operations.inspect",
    "jobs.inspect",
];
pub fn capabilities() -> Value {
    let methods:Vec<Value>=AVAILABLE_METHODS.iter().map(|m|json!({"method":m,"availability":"available","side_effect":if ["scan","plan.create"].contains(m){"local_state"}else{"inspect"},"background":false,"network":false,"required_access":"current_user"}))
        .chain(PLANNED_METHODS.iter().map(|m|json!({"method":m,"availability":"not_implemented","reason":"Not delivered in the foundation milestone"}))).collect();
    json!({"api_versions":[1],"methods":methods,"providers":[{"id":"storage.files","version":"0.1.0","availability":"available","mode":"metadata_only","mutation":false}],"limits":{"max_entries":1_000_000,"max_page_size":1000,"max_request_bytes":1_048_576},"preview_plans_only":true})
}
pub fn schema(method: &str) -> Result<Value> {
    use schemars::schema_for;
    let input = match method {
        "version" | "capabilities" | "system.info" => schema_for!(Empty),
        "schema" => schema_for!(SchemaParams),
        "overview" => schema_for!(OverviewOptions),
        "scan" | "storage.usage" => schema_for!(crate::ScanOptions),
        "scans.inspect" | "candidates.inspect" | "plan.inspect" | "plan.validate" => {
            schema_for!(IdParams)
        }
        "candidates.list" => schema_for!(ListOptions),
        "plan.create" => schema_for!(crate::PlanOptions),
        _ => return Err(ApiError::unsupported(method)),
    };
    Ok(
        json!({"method":method,"api_version":1,"input":input,"response_envelope":schema_for!(Response),"resources":{"scan":schema_for!(crate::ScanSummary),"candidate":schema_for!(crate::Candidate),"plan":schema_for!(crate::Plan)},"note":"params use input schema; data shape is described by resources where applicable"}),
    )
}
