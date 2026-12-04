//! Read-only observations from supported system commands. No privileged retry or mutations.
//! Sources: Apple Platform Deployment, manage-login-items-background-tasks-mac-depdca572563;
//! local diskutil(8); https://docs.clamav.net/manual/Usage/SignatureManagement.html.
use super::{InspectOptions, command};
use crate::{ApiError, Result};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn observation_error(error: ApiError) -> Value {
    json!({"availability": match error.code.as_str() {
        "DEPENDENCY_MISSING" => "dependency_missing",
        "PERMISSION_REQUIRED" => "permission_required",
        "BUDGET_EXCEEDED" => "budget_exceeded",
        _ => "unavailable"
    }, "coverage":"unavailable", "error": error})
}
fn checked_output(result: Result<(i32, String, String)>) -> Result<String> {
    let (code, out, err) = result?;
    let evidence = format!("{out}\n{err}");
    let lower = evidence.to_ascii_lowercase();
    // Some macOS diagnostics report authorization failure with a successful exit.
    if [
        "authorization failed",
        "not authorized",
        "permission denied",
        "operation not permitted",
        "must be run as root",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        return Err(ApiError::new(
            "PERMISSION_REQUIRED",
            evidence.chars().take(1200).collect::<String>(),
            4,
        ));
    }
    if code != 0 {
        return Err(ApiError::new(
            "PROVIDER_FAILED",
            format!(
                "exit {code}: {}",
                evidence.chars().take(1200).collect::<String>()
            ),
            8,
        ));
    }
    if out.trim().is_empty() {
        return Err(ApiError::new(
            "PROVIDER_FAILED",
            "Command returned no observation",
            8,
        ));
    }
    Ok(out)
}
fn read(exe: &str, args: &[&str], seconds: u64) -> Result<String> {
    checked_output(command(
        exe,
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        seconds,
    ))
}

pub(super) fn startup_inventory(o: &InspectOptions) -> Value {
    // dumpbtm may invoke Authorization Services and display a credential dialog.
    // Never launch it from a normal user session; an already-privileged caller
    // may inspect without this provider requesting escalation.
    let observation = if unsafe { libc::geteuid() } != 0 {
        Err(ApiError::new(
            "PERMISSION_REQUIRED",
            "macOS Background Task Management diagnostics require an already-authorized administrator context. Open Login Items & Extensions in System Settings; macctl will not request credentials.",
            4,
        ))
    } else {
        read("/usr/bin/sfltool", &["dumpbtm"], 8)
    };
    let mut result = match observation {
        Ok(raw) => parse_background_items(&raw, o.limit),
        Err(e) => observation_error(e),
    };
    result["source"] = json!("sfltool dumpbtm");
    result["scope"] = json!(
        "Background Task Management records visible to the current process; UID is reported per item"
    );
    result["control"] = json!({"availability":"user_action_required", "location":"System Settings > General > Login Items & Extensions", "reason":"Arbitrary application registrations are managed by macOS and their owning apps"});
    result["privileged_retry"] = json!(false);
    result["observed_at"] = json!(macctl_core::now());
    result["running_state"] = json!("not_inferred_from_registration");
    result
}
fn parse_background_items(raw: &str, limit: usize) -> Value {
    let mut items = Vec::<Value>::new();
    let mut item = serde_json::Map::new();
    let mut uid = None;
    let mut section_count = 0;
    let mut unknown = 0;
    for line in raw.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("Records for UID ") {
            if !item.is_empty() {
                items.push(Value::Object(std::mem::take(&mut item)));
            }
            uid = rest.trim_end_matches(':').trim().parse::<i64>().ok();
            section_count += 1;
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key == "UUID" {
            if !item.is_empty() {
                items.push(Value::Object(std::mem::take(&mut item)));
            }
            item.insert("uuid".into(), json!(value));
            item.insert("uid".into(), json!(uid));
        } else if !item.is_empty() {
            let field = match key {
                "Name" => "name",
                "Developer Name" => "developer_name",
                "Team Identifier" => "team_identifier",
                "Type" => "type",
                "Disposition" => "disposition",
                "Identifier" => "identifier",
                "URL" => "url",
                "Executable Path" => "executable_path",
                "Generation" => "generation",
                "Parent Identifier" => "parent_identifier",
                "Embedded Item Identifiers" => "embedded_item_identifiers",
                _ => {
                    if !key.starts_with('#') && !key.chars().all(|c| c.is_ascii_digit()) {
                        unknown += 1;
                    }
                    continue;
                }
            };
            item.insert(field.into(), json!(value));
        }
    }
    if !item.is_empty() {
        items.push(Value::Object(item));
    }
    let count = items.len();
    items.truncate(limit);
    json!({"availability":if section_count > 0 || count > 0 {"available"} else {"unavailable"}, "items":items,
        "observed_records":count, "truncated":count > limit, "unrecognized_fields":unknown,
        "coverage":if count > limit || unknown > 0 {"partial"} else if count == 0 {"no_parseable_records"} else {"reported_records"},
        "format":"macOS diagnostic text; fields may vary by OS version", "complete_system_inventory":false})
}

fn disk_ids(raw: &str) -> Vec<String> {
    raw.lines()
        .filter_map(|line| {
            let token = line.split_whitespace().next()?;
            let suffix = token.strip_prefix("/dev/disk")?;
            if suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            Some(format!("disk{suffix}"))
        })
        .collect()
}
fn parse_disk_info(raw: &str) -> Value {
    let fields: std::collections::BTreeMap<_, _> = raw
        .lines()
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim(), v.trim())))
        .collect();
    let smart = fields
        .get("SMART Status")
        .or_else(|| fields.get("S.M.A.R.T. Status"))
        .copied();
    let smart_state = match smart.map(str::to_ascii_lowercase).as_deref() {
        Some("verified") => "verified",
        Some("failing") => "failing",
        Some("not supported") | Some("unsupported") => "not_supported",
        _ => "unknown",
    };
    json!({"availability":if fields.contains_key("Device Identifier") {"available"} else {"unavailable"},
        "device_identifier":fields.get("Device Identifier"), "device_node":fields.get("Device Node"),
        "whole":fields.get("Whole"), "part_of_whole":fields.get("Part of Whole"),
        "media_name":fields.get("Device / Media Name"), "protocol":fields.get("Protocol"),
        "disk_size":fields.get("Disk Size"), "solid_state":fields.get("Solid State"),
        "internal":fields.get("Internal"), "device_location":fields.get("Device Location"),
        "read_only_media":fields.get("Media Read-Only").or_else(|| fields.get("Read-Only Media")),
        "smart":{"state":smart_state,"reported_value":smart,"source":"diskutil info"},
        "health_verdict":"not_inferred", "filesystem_verification":"not_performed"})
}
pub(super) fn disk_health(o: &InspectOptions) -> Result<Value> {
    let mut errors = Vec::new();
    let targets = if let Some(path) = &o.path {
        vec![
            path.to_str()
                .ok_or_else(|| ApiError::invalid("disk path must be UTF-8"))?
                .to_string(),
        ]
    } else {
        match read("/usr/sbin/diskutil", &["list", "physical"], 5) {
            Ok(raw) => disk_ids(&raw),
            Err(e) => {
                let error = observation_error(e);
                return Ok(
                    json!({"availability":error["availability"],"discovery":error,"items":[],"scope":"physical_disks","coverage":"unavailable"}),
                );
            }
        }
    };
    let mut items = Vec::new();
    let started = Instant::now();
    let cap = o.limit.min(16);
    for target in targets.iter().take(cap) {
        if started.elapsed() > Duration::from_secs(20) {
            errors.push(json!({"code":"BUDGET_EXCEEDED"}));
            break;
        }
        match read("/usr/sbin/diskutil", &["info", target], 3) {
            Ok(raw) => {
                let mut item = parse_disk_info(&raw);
                item["target"] = json!(target);
                items.push(item);
            }
            Err(e) => errors.push(json!({"target":target,"observation":observation_error(e)})),
        }
    }
    let partial = !errors.is_empty()
        || items.len() < targets.len()
        || items.iter().any(|v| v["availability"] != "available");
    Ok(
        json!({"availability":if items.is_empty(){"unavailable"}else{"available"},"items":items,"errors":errors,
        "scope":if o.path.is_some(){"selected_path_or_device"}else{"physical_disks"},"observed_targets":targets.len(),
        "coverage":if partial{"partial"}else if targets.is_empty(){"no_parseable_devices"}else{"reported_devices"},
        "truncated":targets.len()>cap,"limitations":"SMART may be unavailable for volumes, external enclosures, or unsupported devices; Verified does not rule out failure. No self-test or filesystem repair is run."}),
    )
}

fn parse_clam_version(raw: &str) -> Value {
    let Some(line) = raw.lines().find_map(|l| l.trim().strip_prefix("ClamAV ")) else {
        return json!({"availability":"unavailable","reason":"Unrecognized ClamAV version response"});
    };
    let mut fields = line.splitn(3, '/');
    let engine = fields.next().unwrap_or("");
    let serial = fields.next().and_then(|v| v.parse::<u64>().ok());
    let built = fields.next().filter(|s| !s.trim().is_empty());
    json!({"availability":"available","coverage":if serial.is_some(){"local_engine_and_default_database_metadata"}else{"engine_only"},"engine_version":engine,"definitions":{"availability":if serial.is_some(){"available"}else{"unknown"},
        "database_version":serial,"built_at_reported":built,"source":"clamscan --version; scanner default database",
        "freshness":"not_checked_against_remote","signature_integrity":"not_verified_by_this_observation"}})
}
pub(super) fn security_definitions() -> Value {
    let scanner = ["/opt/homebrew/bin/clamscan", "/usr/local/bin/clamscan"]
        .into_iter()
        .find(|p| Path::new(p).is_file());
    let updater = ["/opt/homebrew/bin/freshclam", "/usr/local/bin/freshclam"]
        .into_iter()
        .find(|p| Path::new(p).is_file());
    let mut result = match scanner {
        Some(exe) => match read(exe, &["--version"], 5) {
            Ok(raw) => parse_clam_version(&raw),
            Err(e) => observation_error(e),
        },
        None => {
            json!({"availability":"dependency_missing","dependency":"ClamAV clamscan","coverage":"unavailable","definitions":{"availability":"unknown"}})
        }
    };
    result["scanner_path"] = json!(scanner);
    result["observed_at"] = json!(macctl_core::now());
    result["network"] = json!(false);
    result["update_guidance"] = json!({"tool":"freshclam","executable":updater,"arguments":[],
        "availability":if updater.is_some(){"manual_action_required"}else{"dependency_missing"},
        "executed":false,"network_required":true,"mutates":"Configured ClamAV signature database and updater logs",
        "preconditions":["Review freshclam.conf and its DatabaseDirectory/DatabaseOwner settings","The updater must have write access to its configured database directory","Avoid running concurrently with an existing FreshClam service"],
        "documentation":"https://docs.clamav.net/manual/Usage/SignatureManagement.html"});
    result["verdict"] = json!("no_scan_performed");
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn btm_preserves_uid_and_registration_without_claiming_running() {
        let v = parse_background_items(
            "Records for UID -2 :\n#1:\n UUID: a\n Name: Background Helper\n Type: legacy agent (0x10008)\n Disposition: [enabled, allowed, visible] (7)\nRecords for UID 501 :\n#1:\n UUID: b\n Name: Login Helper\n URL: file:///Applications/Test.app/\n",
            10,
        );
        assert_eq!(v["items"][0]["uid"], -2);
        assert_eq!(v["items"][1]["uid"], 501);
        assert_eq!(v["observed_records"], 2);
        assert_eq!(v["coverage"], "reported_records");
        assert!(v["items"][0].get("running").is_none());
    }
    #[test]
    fn btm_unknown_and_truncated_are_partial() {
        let v = parse_background_items(
            "Records for UID 501 :\nUUID: a\n New Field: value\nUUID: b\nName: second\n",
            1,
        );
        assert_eq!(v["coverage"], "partial");
        assert_eq!(v["truncated"], true);
        assert_eq!(
            parse_background_items("new unknown format", 10)["availability"],
            "unavailable"
        );
    }
    #[test]
    fn denied_and_empty_commands_never_produce_empty_success() {
        assert_eq!(
            checked_output(Ok((0, String::new(), "authorization failed".into())))
                .unwrap_err()
                .code,
            "PERMISSION_REQUIRED"
        );
        assert!(checked_output(Ok((0, String::new(), String::new()))).is_err());
        assert_eq!(
            observation_error(crate::dependency("test"))["availability"],
            "dependency_missing"
        );
        assert_eq!(
            observation_error(ApiError::new("BUDGET_EXCEEDED", "timeout", 3))["availability"],
            "budget_exceeded"
        );
    }
    #[test]
    fn physical_disk_headers_only() {
        assert_eq!(
            disk_ids(
                "/dev/disk0 (internal, physical):\n 0: GUID_partition_scheme *1 TB disk0\n/dev/disk2s1 (synthesized):\n/dev/disk3 (external, physical):\n"
            ),
            vec!["disk0", "disk3"]
        );
    }
    #[test]
    fn smart_states_never_become_overall_health_claims() {
        for (raw, state) in [
            ("Verified", "verified"),
            ("Failing", "failing"),
            ("Not Supported", "not_supported"),
            ("Future", "unknown"),
        ] {
            let v = parse_disk_info(&format!("Device Identifier: disk0\nSMART Status: {raw}\n"));
            assert_eq!(v["smart"]["state"], state);
            assert_eq!(v["health_verdict"], "not_inferred");
        }
        assert_eq!(
            parse_disk_info("Device Identifier: disk3\n")["smart"]["state"],
            "unknown"
        );
        assert_eq!(
            parse_disk_info("unrecognized")["availability"],
            "unavailable"
        );
    }
    #[test]
    fn disk_info_accepts_current_macos_media_keys() {
        let v = parse_disk_info(
            "Device Identifier: disk0\nDevice Location: Internal\nMedia Read-Only: No\nSMART Status: Verified\n",
        );
        assert_eq!(v["device_location"], "Internal");
        assert_eq!(v["read_only_media"], "No");
    }
    #[test]
    fn clam_version_distinguishes_engine_from_definitions() {
        let v = parse_clam_version("ClamAV 1.4.3/27800/Mon Jan 1 08:00:00 2024\n");
        assert_eq!(v["engine_version"], "1.4.3");
        assert_eq!(v["definitions"]["database_version"], 27800);
        assert_eq!(
            parse_clam_version("ClamAV 1.4.3\n")["definitions"]["availability"],
            "unknown"
        );
        assert_eq!(parse_clam_version("error")["availability"], "unavailable");
    }
}
