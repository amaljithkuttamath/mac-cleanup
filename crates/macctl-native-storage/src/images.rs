use macctl_core::{ApiError, PathValue, Result};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::{Duration, Instant},
};
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Options {
    roots: Vec<PathBuf>,
    #[serde(default = "entries")]
    max_entries: usize,
    #[serde(default = "images")]
    max_images: usize,
    #[serde(default = "threshold")]
    threshold: f64,
}
fn entries() -> usize {
    10_000
}
fn images() -> usize {
    100
}
fn threshold() -> f64 {
    0.4
}
pub(crate) fn inspect(params: Value) -> Result<Value> {
    let o: Options = macctl_core::decode(params)?;
    if o.roots.is_empty()
        || o.roots.len() > 32
        || o.max_entries == 0
        || o.max_entries > 100_000
        || o.max_images == 0
        || o.max_images > 200
        || !(0.0..=1.0).contains(&o.threshold)
    {
        return Err(ApiError::invalid(
            "roots 1..32; max_entries 1..100000; max_images 1..200; threshold 0..1",
        ));
    }
    let mut stack = Vec::new();
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    let mut errors = Vec::new();
    let mut count = 0;
    let mut partial = false;
    let start = Instant::now();
    for root in o.roots {
        crate::native::no_symlinks(&root)?;
        let m = fs::symlink_metadata(&root).map_err(ApiError::io)?;
        stack.push((root, m.dev()));
    }
    while let Some((p, device)) = stack.pop() {
        if count >= o.max_entries
            || paths.len() >= o.max_images
            || start.elapsed() > Duration::from_secs(10)
        {
            partial = true;
            break;
        }
        count += 1;
        let m = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                errors.push(json!({"path":PathValue::from_path(&p),"reason":e.to_string()}));
                continue;
            }
        };
        if m.file_type().is_symlink() || m.dev() != device || !seen.insert((m.dev(), m.ino())) {
            continue;
        }
        if crate::native::no_symlinks(&p).is_err() {
            continue;
        }
        if m.is_dir() {
            match fs::read_dir(&p) {
                Ok(rd) => {
                    for e in rd {
                        if count + stack.len() >= o.max_entries {
                            partial = true;
                            break;
                        }
                        match e {
                            Ok(e) => stack.push((e.path(), device)),
                            Err(e) => errors.push(json!({"reason":e.to_string()})),
                        }
                    }
                }
                Err(e) => {
                    errors.push(json!({"path":PathValue::from_path(&p),"reason":e.to_string()}))
                }
            };
        } else if m.is_file()
            && p.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                [
                    "jpg", "jpeg", "png", "heic", "heif", "tiff", "tif", "webp", "bmp",
                ]
                .contains(&s.to_ascii_lowercase().as_str())
            })
        {
            if let Some(path) = p.to_str() {
                paths.push(path.to_string());
            } else {
                errors.push(json!({"path":PathValue::from_path(&p),"reason":"Native image decoder requires UTF-8 path"}));
            }
        }
    }
    paths.sort();
    let mut result = crate::native::images(&json!({"paths":paths,"threshold":o.threshold}))?;
    if let Some(issues) = result["errors"].as_array_mut() {
        issues.extend(errors);
    }
    if partial || !result["errors"].as_array().is_some_and(|v| v.is_empty()) {
        result["coverage"] = json!("partial");
    }
    result["visited_entries"] = json!(count);
    result["discovery_truncated"] = json!(partial);
    Ok(result)
}
