use crate::{native, stale};
use macctl_core::{ActionSpec, ApiError, PathValue, Result, decode, new_id};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    path: PathValue,
}
pub(crate) fn eligible(status: &Value) -> Result<()> {
    if status["ubiquitous"] != true {
        return Err(ApiError::new(
            "UNSUPPORTED_RESOURCE",
            "Only Foundation-verified iCloud ubiquitous resources support eviction; other cloud providers are unavailable",
            7,
        ));
    }
    for name in ["regular_file", "uploaded"] {
        if status[name] != true {
            return Err(ApiError::new(
                "CLOUD_STATE_UNSAFE",
                format!("Required iCloud state {name} is not verified true"),
                6,
            ));
        }
    }
    for name in ["uploading", "downloading", "conflicts"] {
        if status[name] != false {
            return Err(ApiError::new(
                "CLOUD_STATE_UNSAFE",
                format!("iCloud state {name} is active or unknown"),
                6,
            ));
        }
    }
    if status["download_status"] != "current"
        || !status["upload_error"].is_null()
        || !status["download_error"].is_null()
        || status["volume_uuid"].as_str().is_none_or(str::is_empty)
    {
        return Err(ApiError::new(
            "CLOUD_STATE_UNSAFE",
            "Eviction requires current fully uploaded data, stable cloud identity, and no sync errors",
            6,
        ));
    }
    Ok(())
}
fn item(path: &Path) -> Value {
    let observed = (|| {
        let id = native::identity(path)?;
        let status = native::status(path)?;
        let eligibility = eligible(&status);
        Ok::<_, ApiError>(
            json!({"path":PathValue::from_path(path),"identity":id,"cloud":status,"evict_availability":if eligibility.is_ok(){"available"}else{"unavailable"},"reason":eligibility.err(),"automatic_eligible":false,"in_use":"unknown"}),
        )
    })();
    observed.unwrap_or_else(|error|json!({"path":PathValue::from_path(path),"evict_availability":"unavailable","error":error}))
}
pub(crate) fn inspect(path: Option<&str>, limit: usize) -> Result<Value> {
    let root = path
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| {
                PathBuf::from(home).join("Library/Mobile Documents/com~apple~CloudDocs")
            })
        })
        .ok_or_else(|| ApiError::invalid("path required when HOME is unavailable"))?;
    native::no_symlinks(&root)?;
    let metadata = fs::symlink_metadata(&root).map_err(ApiError::io)?;
    let mut paths = vec![];
    let mut issues = vec![];
    let mut truncated = false;
    if metadata.is_dir() {
        for entry in fs::read_dir(&root).map_err(ApiError::io)? {
            if paths.len() + issues.len() >= limit {
                truncated = true;
                break;
            }
            match entry {
                Ok(e) => paths.push(e.path()),
                Err(error) => issues.push(json!({"error":ApiError::io(error)})),
            }
        }
    } else {
        paths.push(root.clone());
    }
    paths.sort();
    let items = paths.iter().map(|path| item(path)).collect::<Vec<_>>();
    let unavailable = items.iter().any(|v| v.get("error").is_some());
    Ok(
        json!({"root":PathValue::from_path(&root),"provider":"apple.icloud.foundation","scope":if metadata.is_dir(){"direct_children_only"}else{"single_resource"},"items":items,"issues":issues,"coverage":if truncated||unavailable||!issues.is_empty(){"partial"}else{"complete"},"truncated":truncated,"content_downloaded_by_scan":false,"other_cloud_providers":"unavailable","deadline_support":"Foundation metadata calls are synchronous and not forcibly interruptible","observed_at":macctl_core::now()}),
    )
}
pub(crate) fn prepare(path: &Path) -> Result<ActionSpec> {
    let identity = native::identity(path)?;
    let status = native::status(path)?;
    eligible(&status)?;
    if native::identity(path)? != identity {
        return Err(stale("File changed while preparing iCloud eviction"));
    }
    Ok(ActionSpec {
        id: new_id("a"),
        kind: "cloud.evict".into(),
        params: json!({"path":PathValue::from_path(path)}),
        expected: json!({"identity":identity,"cloud":status,"boot_session":native::boot_session()?,"provider":"apple.icloud.foundation","in_use":"unknown","automatic_eligible":false,"native_phase":"synchronous_noninterruptible","deadline_support":"action_boundary_only"}),
        irreversible: false,
        estimated_bytes: identity.size,
    })
}
fn parts(a: &ActionSpec) -> Result<(PathBuf, native::Identity, Value)> {
    let p: Params = decode(a.params.clone())?;
    let identity: native::Identity = decode(a.expected["identity"].clone())?;
    if a.expected["provider"] != "apple.icloud.foundation" || a.irreversible {
        return Err(ApiError::invalid("Malformed iCloud eviction action"));
    }
    Ok((p.path.to_path()?, identity, a.expected["cloud"].clone()))
}
pub(crate) fn validate_observation(
    expected: &native::Identity,
    planned: &Value,
    current: &native::Identity,
    status: &Value,
) -> Result<()> {
    if expected != current || planned["volume_uuid"] != status["volume_uuid"] {
        return Err(stale("iCloud file/resource identity changed"));
    }
    eligible(status)
}
pub(crate) fn validate(a: &ActionSpec) -> Result<()> {
    let (path, expected, planned) = parts(a)?;
    if a.expected["boot_session"] != native::boot_session()? {
        return Err(stale("Boot session changed since iCloud planning"));
    }
    let current = native::identity(&path).map_err(|error| {
        if error.code == "ACCESS_DENIED" {
            error
        } else {
            stale("iCloud local file is missing or changed")
        }
    })?;
    validate_observation(&expected, &planned, &current, &native::status(&path)?)
}
pub(crate) fn execute(a: &ActionSpec) -> Result<Value> {
    validate(a)?;
    let (path, expected, _) = parts(a)?;
    native::evict(&path, &expected)?;
    let outcome = reconcile(a, None)?;
    if outcome["state"] != "completed" {
        let mut error = ApiError::new(
            "VERIFICATION_PENDING",
            "iCloud accepted eviction but remote-only postcondition is not yet verified; reconcile without replay",
            6,
        );
        error.details = outcome;
        return Err(error);
    }
    Ok(
        json!({"state":"completed","path":PathValue::from_path(&path),"provider":"apple.icloud.foundation","postcondition":"uploaded_remote_only","reclaimable_bytes":null,"logical_bytes_evicted":null,"verified_at":macctl_core::now(),"recovery":"Re-download through the owning iCloud application or Finder; executor has no automatic inverse"}),
    )
}
pub(crate) fn reconcile(a: &ActionSpec, _receipt: Option<&Value>) -> Result<Value> {
    let (path, expected, planned) = parts(a)?;
    if a.expected["boot_session"] != native::boot_session()? {
        return Ok(
            json!({"state":"uncertain","reason":"Boot session changed; cloud identity cannot be established"}),
        );
    }
    native::no_symlinks(
        path.parent()
            .ok_or_else(|| ApiError::invalid("Missing parent"))?,
    )?;
    let status = match native::status(&path) {
        Ok(v) => v,
        Err(error) => {
            return Ok(
                json!({"state":"uncertain","reason":"Native cloud metadata unavailable; missing local data alone is not proof of successful eviction","error":error}),
            );
        }
    };
    let same_cloud = status["volume_uuid"] == planned["volume_uuid"]
        && native::identity(&path)
            .is_ok_and(|current| native::same_evicted_identity(&expected, &current));
    if same_cloud
        && status["ubiquitous"] == true
        && status["uploaded"] == true
        && status["download_status"] == "not_downloaded"
        && status["uploading"] == false
        && status["downloading"] == false
        && status["conflicts"] == false
        && status["upload_error"].is_null()
        && status["download_error"].is_null()
    {
        Ok(
            json!({"state":"completed","receipt":{"state":"completed","path":PathValue::from_path(&path),"cloud":status,"attribution":"postcondition_only","logical_bytes_evicted":null,"reclaimable_bytes":null}}),
        )
    } else {
        Ok(
            json!({"state":"uncertain","cloud":status,"reason":"Eviction may be pending, resource may have changed or rehydrated; never replay automatically"}),
        )
    }
}
