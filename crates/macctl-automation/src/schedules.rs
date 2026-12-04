use crate::{
    Runner, invoke,
    store::{Store, db_error, get, put},
    timestamp,
    types::Schedule,
};
use macctl_core::{ApiError, Result, decode};
use rusqlite::TransactionBehavior;
use serde_json::{Value, json};
use std::path::Path;
pub(crate) fn validate(s: &Store, p: &Schedule) -> Result<()> {
    if p.name.trim().is_empty() {
        return Err(ApiError::invalid("Schedule name is required"));
    }
    next_due(p, timestamp())?;
    let policy = s.get("policy", &p.policy_id)?;
    if policy["version"] != p.policy_version {
        return Err(crate::store::conflict());
    }
    Ok(())
}
pub(crate) fn run_due(s: &mut Store, r: &dyn Runner) -> Result<Value> {
    let entries = s.list("schedule")?;
    let mut runs = vec![];
    let mut skipped = vec![];
    for entry in entries {
        let id = entry["id"]
            .as_str()
            .ok_or_else(|| ApiError::invalid("Schedule omitted id"))?;
        let Some(_ownership) = crate::store::worker_lock(&s.root, id)? else {
            skipped.push(json!({"id":id,"reason":"overlap"}));
            continue;
        };
        let tx =
            s.db.transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
        let mut current = get(&tx, "schedule", id)?;
        let spec: Schedule = decode(current["schedule"].clone())?;
        if !current["running"].is_null() {
            current["last_result"] = json!({"error":{"code":"WORKER_INTERRUPTED","message":"Previous schedule process exited; inspect operations before retrying"}});
            current["running"] = Value::Null;
            put(&tx, &current)?;
        }
        if !spec.enabled
            || current["next_run_at"]
                .as_i64()
                .is_none_or(|due| due > timestamp())
        {
            tx.commit().map_err(db_error)?;
            continue;
        }
        let occurrence = macctl_core::new_id("occ");
        current["running"] =
            json!({"id":occurrence,"pid":std::process::id(),"started_at":macctl_core::now()});
        // Coalesce all missed ticks to one execution and advance before dispatch.
        current["next_run_at"] = json!(next_due(&spec, timestamp())?);
        put(&tx, &current)?;
        tx.commit().map_err(db_error)?;
        let result = invoke(
            r,
            "policies.run",
            json!({"id":spec.policy_id,"version":spec.policy_version}),
        );
        let outcome = match result {
            Ok((data, _)) => json!({"status":"succeeded","data":data}),
            Err(error) => json!({"status":"failed","error":error}),
        };
        let tx =
            s.db.transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(db_error)?;
        let mut current = get(&tx, "schedule", id)?;
        if current["running"]["id"] == occurrence {
            current["running"] = Value::Null;
            current["last_result"] = outcome.clone();
            current["last_run_at"] = json!(macctl_core::now());
            put(&tx, &current)?;
        }
        tx.commit().map_err(db_error)?;
        runs.push(json!({"id":id,"occurrence_id":occurrence,"result":outcome}));
    }
    Ok(json!({"runs":runs,"skipped":skipped}))
}
#[cfg(target_os = "macos")]
fn launch_paths(state: &Path) -> Result<(String, std::path::PathBuf, std::path::PathBuf)> {
    let state = std::fs::canonicalize(state).map_err(ApiError::io)?;
    use std::os::unix::ffi::OsStrExt;
    let hash = state
        .as_os_str()
        .as_bytes()
        .iter()
        .fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
        });
    let label = format!("com.macctl.scheduler.{hash:x}");
    let home = std::env::var_os("HOME")
        .ok_or_else(|| ApiError::invalid("HOME is required for user launchd installation"))?;
    let directory = std::path::PathBuf::from(home).join("Library/LaunchAgents");
    Ok((
        label.clone(),
        directory.join(format!("{label}.plist")),
        state.join("automation/scheduler-request.json"),
    ))
}
#[cfg(target_os = "macos")]
fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
pub(crate) fn install(state: &Path, interval: u64, offline: bool) -> Result<Value> {
    if !(10..=86400).contains(&interval) {
        return Err(ApiError::invalid(
            "Scheduler tick interval must be 10..=86400 seconds",
        ));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (state, offline);
        Err(ApiError::unsupported("launchd installation requires macOS"))
    }
    #[cfg(target_os = "macos")]
    {
        use crate::store::private_write;
        let (label, plist, request_file) = launch_paths(state)?;
        if plist.exists() {
            return Err(ApiError::new(
                "ALREADY_INSTALLED",
                "Uninstall the existing scheduler before installing a new configuration",
                5,
            ));
        }
        std::fs::create_dir_all(plist.parent().expect("parent")).map_err(ApiError::io)?;
        let executable = std::env::current_exe().map_err(ApiError::io)?;
        let canonical = std::fs::canonicalize(state).map_err(ApiError::io)?;
        if request_file.exists() {
            std::fs::remove_file(&request_file).map_err(ApiError::io)?;
        }
        private_write(
            &request_file,
            &serde_json::to_vec(&crate::request("schedules.run-due", json!({})))
                .map_err(|e| ApiError::invalid(e.to_string()))?,
        )?;
        let mut arguments = vec![executable.as_os_str().to_owned()];
        arguments.extend(crate::worker_arguments(&canonical, &request_file, offline));
        let arguments: Vec<&str> = arguments
            .iter()
            .map(|v| {
                v.to_str()
                    .ok_or_else(|| ApiError::invalid("launchd paths must be UTF-8"))
            })
            .collect::<Result<_>>()?;
        let args = arguments
            .iter()
            .map(|v| format!("<string>{}</string>", xml(v)))
            .collect::<String>();
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key><array>{args}</array><key>StartInterval</key><integer>{interval}</integer><key>ProcessType</key><string>Background</string></dict></plist>"
        );
        private_write(&plist, body.as_bytes())?;
        let output = std::process::Command::new("/bin/launchctl")
            .arg("bootstrap")
            .arg(format!("gui/{}", unsafe { libc::geteuid() }))
            .arg(&plist)
            .output()
            .map_err(ApiError::io)?;
        if !output.status.success() {
            let _ = std::fs::remove_file(&plist);
            return Err(ApiError::new(
                "LAUNCHD_FAILED",
                String::from_utf8_lossy(&output.stderr),
                7,
            ));
        }
        Ok(
            json!({"installed":true,"label":label,"plist":plist,"interval_seconds":interval,"executable":executable,"offline":offline}),
        )
    }
}
pub(crate) fn uninstall(state: &Path) -> Result<Value> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = state;
        Err(ApiError::unsupported(
            "launchd uninstallation requires macOS",
        ))
    }
    #[cfg(target_os = "macos")]
    {
        let (label, plist, request_file) = launch_paths(state)?;
        if !plist.exists() {
            return Ok(json!({"installed":false,"label":label}));
        }
        let output = std::process::Command::new("/bin/launchctl")
            .arg("bootout")
            .arg(format!("gui/{}/{}", unsafe { libc::geteuid() }, label))
            .output()
            .map_err(ApiError::io)?;
        if !output.status.success() {
            return Err(ApiError::new(
                "LAUNCHD_FAILED",
                String::from_utf8_lossy(&output.stderr),
                7,
            ));
        }
        std::fs::remove_file(plist).map_err(ApiError::io)?;
        if request_file.exists() {
            std::fs::remove_file(request_file).map_err(ApiError::io)?;
        }
        Ok(json!({"installed":false,"label":label}))
    }
}

/// Return one next occurrence; DST folds execute only the earlier occurrence.
pub(crate) fn next_due(p: &Schedule, now: i64) -> Result<i64> {
    use chrono::{LocalResult, TimeZone};
    let tz: chrono_tz::Tz = p
        .timezone
        .parse()
        .map_err(|_| ApiError::invalid("timezone must be a recognized IANA name"))?;
    match (p.interval_seconds, p.daily_at.as_deref()) {
        (Some(interval), None) if (1..=31_536_000).contains(&interval) => now
            .checked_add(interval as i64)
            .ok_or_else(|| ApiError::invalid("Schedule time overflow")),
        (None, Some(clock)) => {
            if clock.len() != 5 || clock.as_bytes()[2] != b':' {
                return Err(ApiError::invalid("daily_at must be HH:MM"));
            }
            let hour: u32 = clock[..2]
                .parse()
                .map_err(|_| ApiError::invalid("daily_at must be HH:MM"))?;
            let minute: u32 = clock[3..]
                .parse()
                .map_err(|_| ApiError::invalid("daily_at must be HH:MM"))?;
            if hour > 23 || minute > 59 {
                return Err(ApiError::invalid("daily_at must be a valid local HH:MM"));
            }
            let utc = chrono::DateTime::from_timestamp(now, 0)
                .ok_or_else(|| ApiError::invalid("Schedule timestamp out of range"))?;
            let base = utc.with_timezone(&tz).date_naive();
            for days in 0..370 {
                let date = base
                    .checked_add_days(chrono::Days::new(days))
                    .ok_or_else(|| ApiError::invalid("Schedule date overflow"))?;
                for local_minute in (hour * 60 + minute)..1440 {
                    let local = date
                        .and_hms_opt(local_minute / 60, local_minute % 60, 0)
                        .expect("validated time");
                    let instant = match tz.from_local_datetime(&local) {
                        LocalResult::Single(t) => Some(t),
                        LocalResult::Ambiguous(a, b) => Some(a.min(b)),
                        LocalResult::None => None,
                    };
                    if let Some(t) = instant {
                        if t.timestamp() > now {
                            return Ok(t.timestamp());
                        }
                        break;
                    }
                }
            }
            Err(ApiError::invalid(
                "No valid schedule occurrence in next year",
            ))
        }
        _ => Err(ApiError::invalid(
            "Specify exactly one cadence: interval_seconds in 1..=31536000 or daily_at HH:MM",
        )),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn spec(time: &str) -> Schedule {
        Schedule {
            name: "daily".into(),
            policy_id: "p".into(),
            policy_version: 1,
            interval_seconds: None,
            daily_at: Some(time.into()),
            enabled: true,
            timezone: "America/New_York".into(),
        }
    }
    fn ts(v: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(v).unwrap().timestamp()
    }
    #[test]
    fn spring_gap_moves_to_first_valid_minute() {
        assert_eq!(
            next_due(&spec("02:30"), ts("2026-03-08T05:00:00Z")).unwrap(),
            ts("2026-03-08T07:00:00Z")
        );
    }
    #[test]
    fn autumn_fold_never_runs_second_occurrence() {
        assert_eq!(
            next_due(&spec("01:30"), ts("2026-11-01T04:00:00Z")).unwrap(),
            ts("2026-11-01T05:30:00Z")
        );
        assert_eq!(
            next_due(&spec("01:30"), ts("2026-11-01T05:45:00Z")).unwrap(),
            ts("2026-11-02T06:30:00Z")
        );
    }
    #[test]
    fn invalid_zone_and_conflicting_cadences_fail() {
        let mut p = spec("12:00");
        p.timezone = "invented/zone".into();
        assert!(next_due(&p, 0).is_err());
        p.timezone = "UTC".into();
        p.interval_seconds = Some(60);
        assert!(next_due(&p, 0).is_err());
    }
}
