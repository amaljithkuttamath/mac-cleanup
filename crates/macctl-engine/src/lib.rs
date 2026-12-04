//! Application-facing maintenance service. CLI, GUI, and adapters share this entry point.
mod care;
mod history;
mod integrations;
mod legacy;
mod planning;
mod scanning;
use macctl_automation::Runner;
use macctl_core::*;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

/// Cloneable cooperative cancellation shared by application clients and active requests.
#[derive(Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);
impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
type EventSink = Arc<dyn Fn(&Value) + Send + Sync>;
#[derive(Clone)]
pub struct Engine {
    state: PathBuf,
    offline: bool,
    worker_protocol: bool,
    storage_job: Option<String>,
    cancel_file: Option<PathBuf>,
    events: Option<EventSink>,
    cancellation: CancellationToken,
    deadline: Option<Instant>,
}
impl Engine {
    pub fn new(state: impl Into<PathBuf>) -> Self {
        Self {
            state: normalize_parent(state.into()),
            offline: false,
            worker_protocol: false,
            storage_job: None,
            cancel_file: None,
            events: None,
            cancellation: CancellationToken::default(),
            deadline: None,
        }
    }
    /// Enable only when current_exe implements macctl CLI worker arguments.
    pub fn with_worker_protocol(mut self, enabled: bool) -> Self {
        self.worker_protocol = enabled;
        self
    }
    pub fn with_cancellation(mut self, token: CancellationToken) -> Self {
        self.cancellation = token;
        self
    }
    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }
    fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
            || self.deadline.is_some_and(|d| Instant::now() >= d)
            || self.cancel_file.as_ref().is_some_and(|p| p.exists())
    }
    pub fn offline(mut self, value: bool) -> Self {
        self.offline = value;
        self
    }
    pub fn with_event_sink(mut self, sink: impl Fn(&Value) + Send + Sync + 'static) -> Self {
        self.events = Some(Arc::new(sink));
        self
    }
    fn emit(&self, event: Value) {
        if let Some(sink) = &self.events {
            sink(&event);
        }
    }
    pub fn state_dir(&self) -> &Path {
        &self.state
    }
    pub fn execute(&self, request: Request) -> Response {
        let started = Instant::now();
        let request_id = request.request_id.clone();
        let method = request.method.clone();
        self.emit(json!({"type":"request.started","method":method,"request_id":request_id}));
        let mut response = match self.execute_inner(request) {
            Ok(r) => r,
            Err(e) => Response::failure(e),
        };
        self.emit(json!({"type":"request.finished","method":method,"status":response.status}));
        response.request_id = request_id;
        response.meta["duration_ms"] =
            json!(started.elapsed().as_millis().min(u64::MAX as u128) as u64);
        response
    }
    fn execute_inner(&self, request: Request) -> Result<Response> {
        if unsafe { libc::geteuid() } == 0 || unsafe { libc::getuid() } == 0 {
            return Err(ApiError::new(
                "ROOT_NOT_SUPPORTED",
                "Run macctl as your ordinary user; privileged execution is not supported",
                4,
            ));
        }
        if request.api_version != 1 {
            return Err(ApiError::new(
                "UNSUPPORTED_API_VERSION",
                "Only API version 1 is available",
                7,
            ));
        }
        if self.is_cancelled() {
            return Err(ApiError::new("CANCELLED", "Cancellation requested", 130));
        }
        let method = request.method.as_str();
        let backend = Backend {
            provider: macctl_providers::Providers {
                offline: self.offline,
            },
            cancel_file: self.cancel_file.clone(),
            events: self.events.clone(),
            cancellation: self.cancellation.clone(),
            deadline: self.deadline,
        };
        match method {
            "integrations.status" => return integrations::status(self, request.params).map(wrap),
            "integrations.configure" => {
                return integrations::configure(self, request.params).map(wrap);
            }
            "care.inspect" => return care::inspect(self, request.params).map(wrap),
            "version" => {
                let _: Empty = decode(request.params)?;
                return Ok(Response::success(
                    json!({"version":env!("CARGO_PKG_VERSION"),"api_version":1,"engine":"macctl-engine"}),
                ));
            }
            "capabilities" => {
                let _: Empty = decode(request.params)?;
                return Ok(Response::success(self.capabilities()));
            }
            "schema" => {
                let p: SchemaParams = decode(request.params)?;
                return Ok(Response::success(self.schema(&p.method)?));
            }
            "scan" | "storage.usage" => return self.scan_request(request),
            "plan.create" => return planning::create(self, request.params),
            "plan.inspect" | "plan.validate" => {
                let p: IdParams = decode(request.params)?;
                self.ensure_state()?;
                let e = macctl_executor::Executor::open(&self.state)?;
                let result = if method == "plan.inspect" {
                    e.inspect_plan(&p.id)
                } else {
                    e.validate_plan(&p.id, &backend)
                };
                match result {
                    Ok(v) => return Ok(wrap(v)),
                    Err(error) if error.code == "NOT_FOUND" => {
                        return legacy::dispatch(
                            Request {
                                api_version: 1,
                                request_id: None,
                                method: method.into(),
                                params: json!({"id":p.id}),
                            },
                            &self.state,
                        );
                    }
                    Err(e) => return Err(e),
                }
            }
            "plan.apply" => {
                self.ensure_state()?;
                let params = planning::authorize_policy_apply(self, request.params)?;
                return Ok(wrap(
                    macctl_executor::Executor::open(&self.state)?.apply(params, &backend)?,
                ));
            }
            "duplicates.groups" | "security.findings" | "diagnostics.inspect" => {
                let p: SavedLookup = decode(request.params)?;
                if p.id.is_some() == p.scan_id.is_some() {
                    return Err(ApiError::invalid("Provide exactly one of id or scan_id"));
                }
                let id = p.id.or(p.scan_id).unwrap();
                let kind = match method {
                    "duplicates.groups" => "duplicates",
                    "security.findings" => "security",
                    _ => "diagnostics",
                };
                self.ensure_state()?;
                let value = macctl_store::Store::open(&self.state)?
                    .resource(kind, &id)?
                    .ok_or_else(|| ApiError::new("NOT_FOUND", "Saved result not found", 2))?;
                let mut r = wrap(value);
                r.meta["freshness"] = json!("cached");
                return Ok(r);
            }
            _ => {}
        }
        if let Some(result) = history::handle(self, method, request.params.clone()) {
            return result;
        }
        if macctl_executor::methods()
            .iter()
            .any(|v| v["method"] == method)
        {
            self.ensure_state()?;
            if let Some(v) =
                macctl_executor::handle(method, request.params.clone(), &self.state, &backend)
            {
                let data = v?;
                if method == "operations.retry-plan" {
                    planning::bind_retry(self, &request.params, &data)?;
                }
                return Ok(wrap(data));
            }
        }
        if macctl_automation::methods()
            .iter()
            .any(|v| v["method"] == method)
        {
            self.ensure_state()?;
            if let Some(v) =
                macctl_automation::handle(method, request.params.clone(), &self.state, self)
            {
                return v.map(wrap);
            }
        }
        if let Some(result) = macctl_native_storage::inspect(
            method,
            normalize_provider_params(request.params.clone()),
        ) {
            return result.map(wrap);
        }
        let last_report = std::cell::Cell::new(Instant::now());
        if let Some(result) = macctl_providers::inspect_cancellable(
            method,
            normalize_provider_params(request.params.clone()),
            self.offline,
            &|visited| {
                if let Some(id) = &self.storage_job
                    && last_report.get().elapsed().as_secs() >= 1
                {
                    last_report.set(Instant::now());
                    // Progress is advisory; losing a progress update must not lose the measurement.
                    let _ = macctl_automation::report_storage_progress(&self.state, id, visited);
                }
                self.is_cancelled()
            },
        ) {
            return self.record_provider_result(method, result?);
        }
        legacy::dispatch(request, &self.state)
    }
    fn ensure_state(&self) -> Result<()> {
        macctl_store::Store::open(&self.state).map(|_| ())
    }
    pub fn capabilities(&self) -> Value {
        let mut methods:Vec<Value>=AVAILABLE_METHODS.iter().map(|m|json!({"method":m,"availability":"available","side_effect":if ["scan","plan.create"].contains(m){"local_state"}else{"inspect"},"background":false})).collect();
        methods.push(json!({"method":"plan.apply","availability":"available","side_effect":"target_mutation","requires":"accepted plan digest and idempotency key"}));
        methods.push(json!({"method":"care.inspect","availability":"available","side_effect":"inspect_and_local_scan_records","network":false,"background":true}));
        methods.extend([json!({"method":"integrations.status","availability":"available","side_effect":"inspect","network":false}),json!({"method":"integrations.configure","availability":"available","side_effect":"local_state","network":false})]);
        methods.extend(history::methods());
        methods.extend(macctl_executor::methods());
        methods.extend(macctl_native_storage::methods());
        methods.extend(
            macctl_providers::methods()
                .into_iter()
                .filter(|m| m["method"] != "storage.cloud" && m["method"] != "storage.snapshots"),
        );
        methods.extend(macctl_automation::methods());
        for descriptor in &mut methods {
            if [
                "scan",
                "storage.usage",
                "storage.tree",
                "cleanup.inspect",
                "duplicates.scan",
                "security.scan",
                "diagnostics.collect",
                "updates.check",
                "performance.sample",
                "plan.apply",
                "policies.run",
            ]
            .contains(&descriptor["method"].as_str().unwrap_or(""))
            {
                descriptor["background"] = json!(true);
            }
        }
        methods.sort_by(|a, b| a["method"].as_str().cmp(&b["method"].as_str()));
        methods.dedup_by(|a, b| a["method"] == b["method"]);
        json!({"api_versions":[1],"methods":methods,"engine":"macctl-engine","offline":self.offline,"provider_availability":"Resources report OS permission and dependency limitations at discovery/execution","actions":self.action_methods(),"limits":{"max_request_bytes":1_048_576,"max_page_size":1000,"max_entries":1_000_000}})
    }
    pub fn schema(&self, method: &str) -> Result<Value> {
        let mut value = self.schema_inner(method)?;
        let resources = macctl_executor::resource_schemas();
        for key in ["plan", "operation", "action"] {
            value["resources"][key] = resources[key].clone();
        }
        value["response_envelope"] = serde_json::to_value(schemars::schema_for!(Response)).unwrap();
        let capabilities = self.capabilities();
        if let Some(descriptor) = capabilities["methods"]
            .as_array()
            .and_then(|m| m.iter().find(|m| m["method"] == method))
        {
            value["descriptor"] = descriptor.clone();
        }
        Ok(value)
    }
    fn schema_inner(&self, method: &str) -> Result<Value> {
        if method == "integrations.configure" {
            return Ok(
                json!({"method":method,"api_version":1,"input":schemars::schema_for!(integrations::Configure)}),
            );
        }
        if method == "integrations.status" {
            return Ok(
                json!({"method":method,"api_version":1,"input":schemars::schema_for!(Empty)}),
            );
        }
        if method == "care.inspect" {
            return Ok(
                json!({"method":method,"api_version":1,"input":schemars::schema_for!(care::Options)}),
            );
        }
        if let Some(input) = planning::file_schema(method.strip_prefix("action.").unwrap_or(method))
            .or_else(|| {
                macctl_native_storage::action_schema(
                    method.strip_prefix("action.").unwrap_or(method),
                )
            })
            .or_else(|| {
                macctl_providers::action_schema(method.strip_prefix("action.").unwrap_or(method))
            })
        {
            return Ok(
                json!({"method":method,"invoke_through":"plan.create","api_version":1,"input":input}),
            );
        }
        if method == "plan.create" {
            return Ok(
                json!({"method":method,"api_version":1,"input":schemars::schema_for!(planning::CreatePlan),"response_envelope":schemars::schema_for!(Response)}),
            );
        }
        if method == "scan" || method == "storage.usage" {
            return Ok(
                json!({"method":method,"api_version":1,"input":schemars::schema_for!(scanning::ScanRequest),"response_envelope":schemars::schema_for!(Response)}),
            );
        }
        if [
            "duplicates.groups",
            "security.findings",
            "diagnostics.inspect",
        ]
        .contains(&method)
        {
            return Ok(
                json!({"method":method,"api_version":1,"input":schemars::schema_for!(SavedLookup),"constraints":["exactly one of id or scan_id required"]}),
            );
        }
        if method == "plan.apply" {
            let mut input = macctl_executor::schema(method).unwrap();
            input["properties"]["policy"] =
                serde_json::to_value(schemars::schema_for!(planning::PolicyRef)).unwrap();
            return Ok(
                json!({"method":method,"api_version":1,"input":input,"response_envelope":schemars::schema_for!(Response)}),
            );
        }
        let custom = history::schema(method)
            .or_else(|| macctl_native_storage::schema(method))
            .or_else(|| macctl_executor::schema(method))
            .or_else(|| macctl_providers::schema(method))
            .or_else(|| macctl_automation::schema(method));
        if let Some(value) = custom {
            if value.get("input").is_some() {
                return Ok(value);
            }
            return Ok(
                json!({"method":method,"api_version":1,"input":value,"response_envelope":schemars::schema_for!(Response)}),
            );
        }
        macctl_core::schema(method)
    }
}
impl Runner for Engine {
    fn supports_worker_protocol(&self) -> bool {
        self.worker_protocol
    }
    fn is_offline(&self) -> bool {
        self.offline
    }
    fn run_job(&self, request: Request, cancel_file: &Path, offline: bool) -> Response {
        let mut e = self.clone();
        e.offline = self.offline || offline;
        e.cancel_file = Some(cancel_file.into());
        if request.method == "plan.apply"
            && request.params["skip_unavailable_cleanup"] == true
            && let Some(id) = cancel_file.file_name().and_then(|v| v.to_str())
        {
            let writer = macctl_automation::CleanupProgressWriter::open(&e.state, id).ok();
            let previous = e.events.clone();
            e = e.with_event_sink(move |event| {
                if event["type"] == "cleanup.progress"
                    && let Some(writer) = &writer
                {
                    writer.report(event);
                }
                if let Some(sink) = &previous {
                    sink(event);
                }
            });
        }
        if matches!(request.method.as_str(), "storage.tree" | "cleanup.inspect") {
            e.storage_job = cancel_file
                .file_name()
                .and_then(|id| id.to_str())
                .map(str::to_owned);
            if self.worker_protocol {
                // A directory open can wait on macOS even when cancellation is requested.
                // The single-request CLI worker records Stop and exits with its read thread.
                let observer = e.clone();
                let (sender, result) = std::sync::mpsc::sync_channel(1);
                std::thread::spawn(move || {
                    let _ = sender.send(e.execute(request));
                });
                return wait_for_storage_result(result, || observer.is_cancelled());
            }
        }
        e.execute(request)
    }
    fn run(&self, request: Request) -> Response {
        self.execute(request)
    }
    fn run_cancellable(&self, request: Request, cancel_file: &Path) -> Response {
        let mut engine = self.clone();
        engine.cancel_file = Some(cancel_file.into());
        engine.execute(request)
    }
}
fn wait_for_storage_result(
    result: std::sync::mpsc::Receiver<Response>,
    cancelled: impl Fn() -> bool,
) -> Response {
    loop {
        match result.recv_timeout(std::time::Duration::from_millis(200)) {
            Ok(response) => return response,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Response::failure(ApiError::new(
                    "WORKER_INTERRUPTED",
                    "Folder measurement ended without a result",
                    8,
                ));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if cancelled() => {
                return Response::failure(ApiError::new(
                    "CANCELLED",
                    "Folder measurement stopped",
                    130,
                ));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
}
struct Backend {
    provider: macctl_providers::Providers,
    cancel_file: Option<PathBuf>,
    events: Option<EventSink>,
    cancellation: CancellationToken,
    deadline: Option<Instant>,
}
impl ActionBackend for Backend {
    fn on_event(&self, event: &Value) {
        if let Some(sink) = &self.events {
            sink(event);
        }
    }
    fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
            || self.deadline.is_some_and(|d| Instant::now() >= d)
            || self.cancel_file.as_ref().is_some_and(|p| p.exists())
    }
    fn validate(&self, a: &ActionSpec) -> Result<()> {
        if native_kind(&a.kind) {
            if self.provider.offline && a.kind == "cloud.evict" {
                return Err(ApiError::new(
                    "OFFLINE_RESTRICTED",
                    "iCloud coordination is unavailable in offline mode",
                    7,
                ));
            }
            macctl_native_storage::NativeStorage.validate(a)
        } else {
            self.provider.validate(a)
        }
    }
    fn execute(&self, a: &ActionSpec) -> Result<Value> {
        if native_kind(&a.kind) {
            self.validate(a)?;
            macctl_native_storage::NativeStorage.execute(a)
        } else {
            self.provider.execute(a)
        }
    }
    fn reconcile(&self, a: &ActionSpec, r: Option<&Value>) -> Result<Value> {
        if native_kind(&a.kind) {
            macctl_native_storage::NativeStorage.reconcile(a, r)
        } else {
            self.provider.reconcile(a, r)
        }
    }
}
fn wrap(data: Value) -> Response {
    let mut response = Response::success(data);
    let state = response
        .data
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("");
    let partial = matches!(
        state,
        "partial" | "failed" | "cancelled" | "reconciliation_required"
    ) || response.data["coverage"] == "partial"
        || response.data["issues"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
        || response.data["truncated"] == true
        || response.data["complete"] == false
        || response.data["errors"]
            .as_array()
            .is_some_and(|e| !e.is_empty());
    if partial {
        response.status = "partial".into();
        response.meta["coverage"] = json!("partial");
    }
    response
}

/// Resolve pre-existing parent aliases (e.g. macOS /var) without resolving the final entry.
fn normalize_parent(path: PathBuf) -> PathBuf {
    let absolute = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|c| c.join(&path))
            .unwrap_or(path)
    };
    if absolute
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return absolute;
    }
    let normalized: PathBuf = absolute.components().collect();
    for (alias, real) in [
        ("/tmp", "/private/tmp"),
        ("/var", "/private/var"),
        ("/etc", "/private/etc"),
    ] {
        if let Ok(rest) = normalized.strip_prefix(alias)
            && !rest.as_os_str().is_empty()
            && std::fs::canonicalize(alias).ok().as_deref() == Some(Path::new(real))
        {
            return Path::new(real).join(rest);
        }
    }
    normalized
}

fn normalize_provider_params(mut params: Value) -> Value {
    for key in ["home", "path", "source", "keeper", "owner_bundle"] {
        if let Some(s) = params[key].as_str() {
            params[key] = json!(normalize_parent(PathBuf::from(s)));
        }
    }
    if let Some(roots) = params.get_mut("roots").and_then(Value::as_array_mut) {
        for root in roots {
            if let Some(s) = root.as_str() {
                *root = json!(normalize_parent(PathBuf::from(s)));
            }
        }
    }
    params
}
impl Engine {
    fn record_provider_result(&self, method: &str, mut data: Value) -> Result<Response> {
        let kind = match method {
            "duplicates.scan" => Some("duplicates"),
            "security.scan" => Some("security"),
            "diagnostics.collect" => Some("diagnostics"),
            _ => None,
        };
        if let Some(kind) = kind {
            self.ensure_state()?;
            let id = new_id(kind);
            data["id"] = json!(id);
            data["observed_at"] = json!(now());
            macctl_store::Store::open(&self.state)?.save_resource(kind, &id, &data)?;
        }
        Ok(wrap(data))
    }
}

fn native_kind(kind: &str) -> bool {
    matches!(kind, "cloud.evict" | "snapshots.delete")
}
impl Engine {
    fn action_methods(&self) -> Vec<Value> {
        let mut actions = macctl_providers::action_methods();
        actions.retain(|v| !native_kind(v["action"].as_str().unwrap_or("")));
        actions.extend(macctl_native_storage::action_methods());
        for kind in [
            "files.trash",
            "files.delete",
            "files.restore",
            "files.quarantine",
            "trash.purge",
        ] {
            actions.push(json!({"action":kind,"provider":"macctl.executor","availability":"available","side_effect":"target_mutation","plan_required":true,"network":false,"irreversible":matches!(kind,"files.delete"|"trash.purge")}));
        }
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_storage_job_can_finish_while_the_filesystem_is_still_waiting() {
        let (_outstanding_read, result) = std::sync::mpsc::channel();
        let response = wait_for_storage_result(result, || true);
        assert_eq!(response.error.unwrap().code, "CANCELLED");
    }
    #[test]
    fn cancelled_app_request_never_creates_state() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("state");
        let token = CancellationToken::default();
        token.cancel();
        let response = Engine::new(&state)
            .with_cancellation(token)
            .execute(Request {
                api_version: 1,
                request_id: None,
                method: "scan".into(),
                params: json!({"root":temp.path()}),
            });
        assert_eq!(response.error.unwrap().code, "CANCELLED");
        assert!(!state.exists());
    }
    #[test]
    fn app_event_sink_receives_correlated_lifecycle() {
        let temp = tempfile::tempdir().unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let out = seen.clone();
        let engine = Engine::new(temp.path().join("state"))
            .with_event_sink(move |e| out.lock().unwrap().push(e.clone()));
        let response = engine.execute(Request {
            api_version: 1,
            request_id: Some("app".into()),
            method: "version".into(),
            params: json!({}),
        });
        assert_eq!(response.status, "ok");
        let events = seen.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["request_id"], "app");
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;
    #[test]
    fn embedded_host_does_not_spawn_itself_as_cli() {
        let t = tempfile::tempdir().unwrap();
        let r = Engine::new(t.path().join("state")).execute(Request {
            api_version: 1,
            request_id: None,
            method: "jobs.start".into(),
            params: json!({"request":{"api_version":1,"method":"scan","params":{"root":t.path()}}}),
        });
        assert_eq!(r.error.unwrap().code, "WORKER_HOST_REQUIRED");
    }
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct SavedLookup {
    id: Option<String>,
    scan_id: Option<String>,
}
