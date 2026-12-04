use clap::Args;
use macctl_core::{ApiError, Result};
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf};
/// Domain commands accept convenient flags or a complete typed JSON parameter object.
#[derive(Args)]
pub struct DomainArgs {
    pub command: String,
    pub target: Option<String>,
    #[arg(long)]
    pub params: Option<String>,
    #[arg(long, conflicts_with = "params")]
    pub request: Option<PathBuf>,
    #[arg(long)]
    pub home: Option<String>,
    #[arg(long)]
    pub volume: Option<String>,
    #[arg(long)]
    pub root: Option<String>,
    #[arg(long)]
    pub path: Option<String>,
    #[arg(long)]
    pub id: Option<String>,
    #[arg(long)]
    pub pid: Option<i32>,
    #[arg(long)]
    pub scan: Option<String>,
    #[arg(long)]
    pub limit: Option<u64>,
    #[arg(long)]
    pub cursor: Option<String>,
    #[arg(long)]
    pub min_bytes: Option<u64>,
    #[arg(long)]
    pub max_bytes: Option<u64>,
    #[arg(long)]
    pub max_entries: Option<u64>,
    #[arg(long)]
    pub older_than_days: Option<u64>,
    #[arg(long)]
    pub browser: Option<String>,
    #[arg(long)]
    pub profile: Option<String>,
    #[arg(long)]
    pub data_type: Option<String>,
    #[arg(long)]
    pub version: Option<u64>,
    #[arg(long)]
    pub after: Option<u64>,
}
impl DomainArgs {
    pub fn request(&self, domain: &str) -> Result<(String, Value)> {
        let mut params = if let Some(path) = &self.request {
            let mut bytes = vec![];
            std::fs::File::open(path)
                .map_err(ApiError::io)?
                .take(1_048_577)
                .read_to_end(&mut bytes)
                .map_err(ApiError::io)?;
            if bytes.len() > 1_048_576 {
                return Err(ApiError::invalid("Parameters exceed 1 MiB"));
            }
            serde_json::from_slice(&bytes).map_err(|e| ApiError::invalid(e.to_string()))?
        } else if let Some(text) = &self.params {
            serde_json::from_str(text).map_err(|e| ApiError::invalid(e.to_string()))?
        } else {
            json!({})
        };
        let object = params
            .as_object_mut()
            .ok_or_else(|| ApiError::invalid("Parameters must be a JSON object"))?;
        let mut insert = |key: &str, value: Value| -> Result<()> {
            if object.insert(key.into(), value).is_some() {
                return Err(ApiError::invalid(format!(
                    "Parameter {key} was provided twice"
                )));
            }
            Ok(())
        };
        if let Some(v) = &self.volume {
            insert("volume", json!(v))?;
        }
        if let Some(v) = &self.home {
            insert("home", json!(v))?;
        }
        if let Some(v) = &self.path {
            insert("path", json!(v))?;
        }
        if let Some(v) = &self.id {
            insert("id", json!(v))?;
        }
        if let Some(v) = self.pid {
            insert("pid", json!(v))?;
        }
        if let Some(v) = &self.scan {
            insert("scan_id", json!(v))?;
        }
        if let Some(v) = &self.root {
            insert("roots", json!([v]))?;
        }
        if let Some(v) = self.limit {
            insert("limit", json!(v))?;
        }
        if let Some(v) = &self.cursor {
            insert("cursor", json!(v))?;
        }
        if let Some(v) = self.min_bytes {
            insert("min_bytes", json!(v))?;
        }
        if let Some(v) = self.max_bytes {
            insert("max_bytes", json!(v))?;
        }
        if let Some(v) = self.max_entries {
            insert("max_entries", json!(v))?;
        }
        if let Some(v) = self.older_than_days {
            insert("older_than_days", json!(v))?;
        }
        if let Some(v) = &self.browser {
            insert("browser", json!(v))?;
        }
        if let Some(v) = &self.profile {
            insert("profile", json!(v))?;
        }
        if let Some(v) = &self.data_type {
            insert("data_type", json!(v))?;
        }
        if let Some(v) = self.version {
            insert("version", json!(v))?;
        }
        if let Some(v) = self.after {
            insert("after", json!(v))?;
        }
        let mut method = format!("{domain}.{}", self.command);
        if method == "security.restore" {
            let id = self
                .target
                .as_ref()
                .or(self.id.as_ref())
                .ok_or_else(|| ApiError::invalid("Provide the quarantine operation ID"))?;
            if params
                .as_object()
                .is_some_and(|p| p.keys().any(|k| k != "id"))
            {
                return Err(ApiError::invalid("Restore accepts only an operation ID"));
            }
            return Ok(("operations.undo-plan".into(), json!({"id":id})));
        }
        let planned = matches!(
            method.as_str(),
            "cleanup.trash"
                | "cleanup.purge"
                | "cleanup.delete"
                | "developer.clean"
                | "apps.uninstall"
                | "apps.reset"
                | "apps.remove-leftovers"
                | "apps.update"
                | "startup.enable"
                | "startup.disable"
                | "startup.remove"
                | "processes.terminate"
                | "maintenance.run"
                | "privacy.clear"
                | "duplicates.trash"
                | "security.quarantine"
                | "security.restore"
                | "cloud.evict"
                | "snapshots.delete"
        );
        if planned {
            let target = self
                .target
                .clone()
                .or(self.path.clone())
                .or(self.id.clone())
                .or(self.pid.map(|p| p.to_string()))
                .ok_or_else(|| ApiError::invalid("Provide the target as a positional argument"))?;
            // Selector convenience flags identify the target and are not duplicated in action options.
            if let Some(map) = params.as_object_mut() {
                map.remove("path");
                map.remove("id");
                map.remove("pid");
            }
            return Ok((
                "plan.create".into(),
                json!({"action":method,"target":target,"options":params}),
            ));
        }
        if domain == "trash" && ["restore", "purge"].contains(&self.command.as_str()) {
            method.push_str("-plan");
        }
        if let Some(target) = &self.target {
            if ["trash.restore-plan", "trash.purge-plan"].contains(&method.as_str()) {
                if params
                    .as_object_mut()
                    .unwrap()
                    .insert("ids".into(), json!([target]))
                    .is_some()
                {
                    return Err(ApiError::invalid("Target provided twice"));
                }
                return Ok((method, params));
            }
            let key = if ["apps.inspect", "startup.inspect"].contains(&method.as_str()) {
                "path"
            } else if method == "processes.inspect" {
                "pid"
            } else {
                "id"
            };
            let value = if key == "pid" {
                json!(
                    target
                        .parse::<i32>()
                        .map_err(|_| ApiError::invalid("pid must be numeric"))?
                )
            } else {
                json!(target)
            };
            if params
                .as_object_mut()
                .unwrap()
                .insert(key.into(), value)
                .is_some()
            {
                return Err(ApiError::invalid("Target provided twice"));
            }
        }
        Ok((method, params))
    }
}
