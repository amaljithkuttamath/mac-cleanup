use crate::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanMode {
    Trash,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanOptions {
    pub scan_id: String,
    pub candidate_ids: Vec<String>,
    #[serde(default = "trash")]
    pub mode: PlanMode,
}
fn trash() -> PlanMode {
    PlanMode::Trash
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Plan {
    pub id: String,
    pub api_version: u32,
    pub scan_id: String,
    pub created_at: String,
    pub expires_at: String,
    pub mode: PlanMode,
    pub root: PathValue,
    pub root_identity: FileIdentity,
    pub items: Vec<Candidate>,
    pub digest: String,
    pub executable: bool,
    pub limitations: Vec<String>,
}
impl Plan {
    pub fn create(scan: &Scan, options: PlanOptions) -> Result<Self> {
        if scan.summary.id != options.scan_id {
            return Err(ApiError::invalid("Scan mismatch"));
        }
        if !scan.summary.complete {
            return Err(ApiError::new(
                "INCOMPLETE_SCAN",
                "This milestone requires a complete scan before planning",
                2,
            ));
        }
        if options.candidate_ids.is_empty() {
            return Err(ApiError::invalid("Select at least one candidate"));
        }
        let mut seen = HashSet::new();
        let mut items = vec![];
        for id in options.candidate_ids {
            if !seen.insert(id.clone()) {
                return Err(ApiError::invalid("Duplicate candidate selection"));
            }
            items.push(
                scan.candidates
                    .iter()
                    .find(|c| c.id == id)
                    .ok_or_else(|| ApiError::invalid(format!("Unknown candidate: {id}")))?
                    .clone(),
            );
        }
        items.sort_by(|a, b| a.id.cmp(&b.id));
        let now = chrono::Utc::now();
        let mut plan = Self {
            id: new_id("p"),
            api_version: 1,
            scan_id: scan.summary.id.clone(),
            created_at: now.to_rfc3339(),
            expires_at: (now + chrono::Duration::minutes(30)).to_rfc3339(),
            mode: options.mode,
            root: scan.summary.root.clone(),
            root_identity: scan.summary.root_identity.clone(),
            items,
            digest: String::new(),
            executable: false,
            limitations: vec![
                "Preview only: native Trash executor and recovery journal are not implemented"
                    .into(),
                "Files are user-selected; no automatic cleanup classification has been performed"
                    .into(),
            ],
        };
        plan.digest = plan.compute_digest()?;
        Ok(plan)
    }
    pub fn compute_digest(&self) -> Result<String> {
        let mut p = self.clone();
        p.digest.clear();
        let bytes = serde_json::to_vec(&p).map_err(|e| ApiError::invalid(e.to_string()))?;
        Ok(format!(
            "sha256:{}",
            Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ))
    }
    pub fn check_integrity(&self) -> Result<()> {
        if self.api_version != 1 || self.digest != self.compute_digest()? {
            return Err(ApiError::new(
                "PLAN_CORRUPT",
                "Plan integrity check failed",
                5,
            ));
        }
        let expires = chrono::DateTime::parse_from_rfc3339(&self.expires_at)
            .map_err(|_| ApiError::new("PLAN_CORRUPT", "Invalid expiry", 5))?;
        if chrono::Utc::now() > expires {
            return Err(ApiError::new("PLAN_EXPIRED", "Create a fresh plan", 5));
        }
        Ok(())
    }
}
