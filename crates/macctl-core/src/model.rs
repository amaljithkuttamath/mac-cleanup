use crate::{ApiError, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PathValue {
    pub display: String,
    pub bytes_base64: Option<String>,
}
impl PathValue {
    pub fn from_path(path: &Path) -> Self {
        Self {
            display: path.to_string_lossy().into_owned(),
            bytes_base64: path
                .to_str()
                .is_none()
                .then(|| STANDARD.encode(path.as_os_str().as_bytes())),
        }
    }
    pub fn to_path(&self) -> Result<PathBuf> {
        match &self.bytes_base64 {
            Some(b) => Ok(PathBuf::from(std::ffi::OsString::from_vec(
                STANDARD
                    .decode(b)
                    .map_err(|_| ApiError::invalid("Invalid path bytes"))?,
            ))),
            None => Ok(PathBuf::from(&self.display)),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct FileIdentity {
    pub device: u64,
    pub inode: u64,
    pub size: u64,
    pub modified_sec: i64,
    pub modified_nsec: i64,
    pub changed_sec: i64,
    pub changed_nsec: i64,
    pub mode: u32,
    pub uid: u32,
    pub links: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Candidate {
    pub id: String,
    pub scan_id: String,
    pub provider: String,
    pub category: String,
    pub path: PathValue,
    pub identity: FileIdentity,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub reclaimable_estimate_bytes: Option<u64>,
    pub risk: String,
    pub automatic_eligible: bool,
    pub in_use: String,
    pub reason_codes: Vec<String>,
    pub supported_actions: Vec<String>,
    pub preview_actions: Vec<String>,
    #[serde(default)]
    pub provider_guard: Option<serde_json::Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScanSummary {
    pub id: String,
    pub root: PathValue,
    pub root_identity: FileIdentity,
    pub observed_at: String,
    pub finished_at: String,
    pub complete: bool,
    pub file_count: u64,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub visited_entries: u64,
    pub excluded_symlinks: u64,
    pub excluded_mounts: u64,
    pub duplicate_links: u64,
    pub issues: Vec<ScanIssue>,
    pub omitted_issues: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScanIssue {
    pub code: String,
    pub path: Option<PathValue>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scan {
    pub summary: ScanSummary,
    pub candidates: Vec<Candidate>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScanOptions {
    pub root: String,
    #[serde(default = "budget")]
    pub budget_ms: u64,
    #[serde(default = "entries")]
    pub max_entries: usize,
    #[serde(default = "modules")]
    pub modules: Vec<String>,
}
fn budget() -> u64 {
    10_000
}
fn entries() -> usize {
    100_000
}
fn modules() -> Vec<String> {
    vec!["storage".into()]
}
impl ScanOptions {
    pub fn validate(&self) -> Result<()> {
        if self.max_entries == 0 || self.max_entries > 1_000_000 {
            return Err(ApiError::invalid("max_entries must be 1..=1000000"));
        }
        if self.budget_ms > 3_600_000 {
            return Err(ApiError::invalid("budget_ms must be at most 3600000"));
        }
        if self.modules.is_empty() || self.modules.iter().any(|m| m != "storage") {
            return Err(ApiError::unsupported("scan modules other than storage"));
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    scan_id: String,
    offset: usize,
}
pub fn page(
    scan: &Scan,
    limit: usize,
    cursor: Option<&str>,
) -> Result<(Vec<Candidate>, Option<String>)> {
    if !(1..=1000).contains(&limit) {
        return Err(ApiError::invalid("limit must be 1..=1000"));
    }
    let offset = if let Some(c) = cursor {
        let bytes = STANDARD
            .decode(c)
            .map_err(|_| ApiError::invalid("Invalid cursor"))?;
        let c: Cursor =
            serde_json::from_slice(&bytes).map_err(|_| ApiError::invalid("Invalid cursor"))?;
        if c.scan_id != scan.summary.id {
            return Err(ApiError::invalid("Cursor belongs to another scan"));
        }
        c.offset
    } else {
        0
    };
    if offset > scan.candidates.len() {
        return Err(ApiError::invalid("Cursor offset out of range"));
    }
    let end = offset.saturating_add(limit).min(scan.candidates.len());
    let next = if end < scan.candidates.len() {
        Some(
            STANDARD.encode(
                serde_json::to_vec(&Cursor {
                    scan_id: scan.summary.id.clone(),
                    offset: end,
                })
                .map_err(|e| ApiError::invalid(e.to_string()))?,
            ),
        )
    } else {
        None
    };
    Ok((scan.candidates[offset..end].to_vec(), next))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arbitrary_path_bytes_round_trip_without_loss() {
        let original = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', b'x', 255]));
        let value = PathValue::from_path(&original);
        assert_eq!(value.bytes_base64.as_deref(), Some("L3j/"));
        let serialized = serde_json::to_string(&value).unwrap();
        let decoded: PathValue = serde_json::from_str(&serialized).unwrap();
        assert_eq!(decoded.to_path().unwrap(), original);
    }
}
