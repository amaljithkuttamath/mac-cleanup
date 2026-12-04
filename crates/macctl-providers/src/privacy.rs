//! Local browser stores only. Never opens a user's database with SQLite: inspection
//! works on a private, bounded copy including its journals, then removes that copy.
use crate::*;
use macctl_core::PathValue;
use rusqlite::{Connection, OpenFlags, types::Value as SqlValue};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    time::{Duration, Instant},
};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Options {
    home: Option<PathBuf>,
    browser: Option<String>,
    profile: Option<String>,
    data_type: Option<String>,
    /// "all" (metadata only) or "range" (bounded history visit count).
    time_range: Option<String>,
    /// Inclusive UTC Unix milliseconds, independent of filesystem modification time.
    start_unix_ms: Option<i64>,
    /// Exclusive UTC Unix milliseconds.
    end_unix_ms: Option<i64>,
    #[serde(default = "crate::limit")]
    limit: usize,
    #[serde(default = "crate::entries")]
    max_entries: usize,
    #[serde(default = "snapshot_budget")]
    max_bytes: u64,
}
fn snapshot_budget() -> u64 {
    64 * 1024 * 1024
}

pub(crate) fn schema() -> Value {
    let mut v = serde_json::to_value(schemars::schema_for!(Options)).expect("schema");
    for (key, values) in [
        ("browser", json!(["chrome", "firefox", "safari"])),
        ("data_type", json!(["cache", "history", "cookies"])),
        ("time_range", json!(["all", "range"])),
    ] {
        v["properties"][key] = json!({"type":"string", "enum":values});
    }
    v
}

pub(crate) fn range(
    mode: Option<&str>,
    start: Option<i64>,
    end: Option<i64>,
) -> Result<Option<(i64, i64)>> {
    match mode.unwrap_or("all") {
        "all" if start.is_none() && end.is_none() => Ok(None),
        "all" => Err(ApiError::invalid("date bounds require time_range=range")),
        "range" => {
            let (Some(start), Some(end)) = (start, end) else {
                return Err(ApiError::invalid(
                    "range requires start_unix_ms and end_unix_ms",
                ));
            };
            // Keep conversions to Chromium microseconds exact and far below i64 overflow.
            if start < 0 || end > 253_402_300_799_999 || start >= end {
                return Err(ApiError::invalid(
                    "range must satisfy 0 <= start_unix_ms < end_unix_ms <= 253402300799999",
                ));
            }
            Ok(Some((start, end)))
        }
        _ => Err(ApiError::invalid("time_range must be all or range")),
    }
}
fn profile_valid(profile: &str) -> Result<()> {
    if profile.is_empty()
        || profile.contains('/')
        || profile.contains('\0')
        || profile == "."
        || profile == ".."
    {
        return Err(ApiError::invalid("profile must be one path component"));
    }
    Ok(())
}
pub(crate) fn store_paths(store: &Path) -> Vec<PathBuf> {
    let mut paths = vec![store.to_path_buf()];
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut path = store.as_os_str().to_os_string();
        path.push(suffix);
        paths.push(PathBuf::from(path));
    }
    paths
}
fn names(browser: &str) -> Vec<String> {
    match browser {
        "chrome" => vec!["Google Chrome", "Google Chrome Helper"],
        "firefox" => vec!["firefox", "Firefox"],
        // WebKit's networking service may continue writing after Safari quits.
        "safari" => vec![
            "Safari",
            "SafariHistoryService",
            "com.apple.Safari.History",
            "com.apple.WebKit.Networking",
            "SafariBookmarksSyncAgent",
        ],
        _ => vec![],
    }
    .into_iter()
    .map(str::to_owned)
    .collect()
}
fn history_path(home: &Path, browser: &str, profile: &str) -> Result<PathBuf> {
    profile_valid(profile)?;
    match browser {
        "chrome" => Ok(home
            .join("Library/Application Support/Google/Chrome")
            .join(profile)
            .join("History")),
        "firefox" => Ok(home
            .join("Library/Application Support/Firefox/Profiles")
            .join(profile)
            .join("places.sqlite")),
        "safari" if profile == "Default" => Ok(home.join("Library/Safari/History.db")),
        "safari" => Err(ApiError::unsupported(
            "Safari named profiles have no supported local store mapping; only Default is supported",
        )),
        _ => Err(ApiError::invalid(
            "browser must be chrome, firefox, or safari",
        )),
    }
}
pub(crate) fn paths(
    home: &Path,
    browser: &str,
    profile: &str,
    kind: &str,
) -> Result<(Vec<PathBuf>, Vec<String>)> {
    profile_valid(profile)?;
    let base = match browser {
        "chrome" => home
            .join("Library/Application Support/Google/Chrome")
            .join(profile),
        "firefox" => home
            .join("Library/Application Support/Firefox/Profiles")
            .join(profile),
        "safari" if profile == "Default" => home.join("Library/Safari"),
        "safari" => {
            return Err(ApiError::unsupported(
                "Safari named profiles are unsupported; only Default is mapped",
            ));
        }
        _ => {
            return Err(ApiError::invalid(
                "browser must be chrome, firefox, or safari",
            ));
        }
    };
    let stores = match (browser, kind) {
        ("chrome", "history") | ("safari", "history") => store_paths(&history_path(home, browser, profile)?),
        ("firefox", "history") => return Err(ApiError::unsupported("Firefox places.sqlite contains bookmarks; all-time file removal is refused. Date-range history inspection is available.")),
        ("chrome", "cookies") => [store_paths(&base.join("Cookies")), store_paths(&base.join("Network/Cookies"))].concat(),
        ("firefox", "cookies") => store_paths(&base.join("cookies.sqlite")),
        ("safari", "cookies") => return Err(ApiError::unsupported("Safari cookie clearing requires a browser-mediated adapter; shared website data and credentials are excluded")),
        ("chrome", "cache") => vec![home.join("Library/Caches/Google/Chrome").join(profile).join("Cache")],
        ("firefox", "cache") => vec![home.join("Library/Caches/Firefox/Profiles").join(profile).join("cache2")],
        ("safari", "cache") => vec![home.join("Library/Caches/com.apple.Safari/WebKitCache"), home.join("Library/Containers/com.apple.Safari/Data/Library/Caches/com.apple.Safari/WebKitCache")],
        _ => return Err(ApiError::invalid("data_type must be cache, history, or cookies")),
    };
    Ok((stores, names(browser)))
}
fn presence(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            super::no_symlinks(path)?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(ApiError::io(e)),
    }
}
fn busy() -> ApiError {
    ApiError::new(
        "RESOURCE_BUSY",
        "Quit the browser and its history/network writers before inspecting history",
        6,
    )
}
fn sqlite_error(_: rusqlite::Error) -> ApiError {
    ApiError::new(
        "UNSUPPORTED_CAPABILITY",
        "History snapshot has an unsupported schema, needs recovery, is invalid, or exceeded its query budget",
        7,
    )
}

/// Counts visits, never returns URLs, titles, cookies, bookmarks or credentials.
fn history_count(
    home: &Path,
    browser: &str,
    profile: &str,
    bounds: (i64, i64),
    max_bytes: u64,
    max_entries: usize,
    writers: &[String],
) -> Result<Value> {
    if crate::platform::running(writers)? {
        return Err(busy());
    }
    let main = history_path(home, browser, profile)?;
    if !presence(&main)? {
        return Err(ApiError::new(
            "NOT_FOUND",
            "History store does not exist",
            2,
        ));
    }
    let paths = store_paths(&main);
    let before = paths
        .iter()
        .map(|p| {
            if presence(p)? {
                super::fingerprint(p).map(Some)
            } else {
                Ok(None)
            }
        })
        .collect::<Result<Vec<_>>>()?;
    let tmp = tempfile::Builder::new()
        .prefix("macctl-history-snapshot-")
        .tempdir()
        .map_err(ApiError::io)?;
    let mut budget = max_bytes;
    for (p, identity) in paths.iter().zip(&before) {
        if identity.is_none() {
            continue;
        }
        let mut input = super::file(p)?.take(budget + 1);
        let mut bytes = Vec::new();
        input.read_to_end(&mut bytes).map_err(ApiError::io)?;
        if bytes.len() as u64 > budget {
            return Err(ApiError::new(
                "BUDGET_EXCEEDED",
                "History snapshot exceeds max_bytes",
                3,
            ));
        }
        budget -= bytes.len() as u64;
        let mut copy = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(tmp.path().join(p.file_name().expect("store filename")))
            .map_err(ApiError::io)?;
        copy.write_all(&bytes).map_err(ApiError::io)?;
    }
    for (p, identity) in paths.iter().zip(&before) {
        let after = if presence(p)? {
            Some(super::fingerprint(p)?)
        } else {
            None
        };
        if after != *identity {
            return Err(ApiError::new(
                "PLAN_STALE",
                "History store changed during snapshot",
                5,
            ));
        }
    }
    if crate::platform::running(writers)? {
        return Err(busy());
    }
    // SQLite may recover journals and create shm only inside the disposable snapshot.
    let conn = Connection::open_with_flags(
        tmp.path().join(main.file_name().expect("store filename")),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sqlite_error)?;
    let started = Instant::now();
    conn.progress_handler(
        1000,
        Some(move || started.elapsed() > Duration::from_secs(2)),
    )
    .map_err(sqlite_error)?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(sqlite_error)?;
    let (table, column, start, end, encoding) = match browser {
        "chrome" => (
            "visits",
            "visit_time",
            SqlValue::Integer(bounds.0 * 1000 + 11_644_473_600_000_000),
            SqlValue::Integer(bounds.1 * 1000 + 11_644_473_600_000_000),
            "microseconds_since_1601_01_01_utc",
        ),
        "firefox" => (
            "moz_historyvisits",
            "visit_date",
            SqlValue::Integer(bounds.0 * 1000),
            SqlValue::Integer(bounds.1 * 1000),
            "microseconds_since_1970_01_01_utc",
        ),
        "safari" => (
            "history_visits",
            "visit_time",
            SqlValue::Real(bounds.0 as f64 / 1000.0 - 978_307_200.0),
            SqlValue::Real(bounds.1 as f64 / 1000.0 - 978_307_200.0),
            "seconds_since_2001_01_01_utc",
        ),
        _ => unreachable!(),
    };
    // Refuse views or virtual tables; browser schema names are fixed allowlisted constants.
    let definition: String = conn
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )
        .map_err(sqlite_error)?;
    if definition.to_ascii_uppercase().contains("VIRTUAL TABLE") {
        return Err(ApiError::unsupported("Virtual history tables are excluded"));
    }
    let sql = format!(
        "SELECT COUNT(*) FROM (SELECT 1 FROM {table} WHERE {column} >= ?1 AND {column} < ?2 LIMIT ?3)"
    );
    let count: i64 = conn
        .query_row(
            &sql,
            rusqlite::params![start, end, (max_entries + 1) as i64],
            |r| r.get(0),
        )
        .map_err(sqlite_error)?;
    let count = count as usize;
    Ok(
        json!({"visit_count":count.min(max_entries),"truncated":count>max_entries,"count_semantics":if count>max_entries {"lower_bound"} else {"exact"},"timestamp_encoding":encoding,"timestamp_semantics":"persisted_visit_time; not file mtime, retention cutoff, or deletion time","start_unix_ms":bounds.0,"end_unix_ms":bounds.1,"interval":"start_inclusive_end_exclusive","snapshot_bytes":max_bytes-budget,"source_modified":false,"content_fields_returned":false,"source_identity":before[0]}),
    )
}

pub(crate) fn inspect(params: Value) -> Result<Value> {
    let o: Options = macctl_core::decode(params)?;
    if o.limit == 0
        || o.limit > 1000
        || o.max_entries == 0
        || o.max_entries > 100_000
        || o.max_bytes == 0
        || o.max_bytes > snapshot_budget()
    {
        return Err(ApiError::invalid(
            "limit 1..1000; max_entries 1..100000; max_bytes 1..67108864",
        ));
    }
    let bounds = range(o.time_range.as_deref(), o.start_unix_ms, o.end_unix_ms)?;
    if o.data_type
        .as_deref()
        .is_some_and(|s| !["cache", "history", "cookies"].contains(&s))
    {
        return Err(ApiError::invalid("unknown data_type"));
    }
    if bounds.is_some() && o.data_type.as_deref() != Some("history") {
        return Err(ApiError::invalid(
            "date-range inspection requires data_type=history",
        ));
    }
    let home = o
        .home
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| ApiError::invalid("home required"))?;
    super::no_symlinks(&home)?;
    let browser = o.browser.as_deref().unwrap_or("chrome");
    let base = match browser {
        "chrome" => home.join("Library/Application Support/Google/Chrome"),
        "firefox" => home.join("Library/Application Support/Firefox/Profiles"),
        "safari" => home.join("Library/Safari"),
        _ => return Err(ApiError::invalid("unknown browser")),
    };
    if bounds.is_some() && o.profile.is_none() {
        return Err(ApiError::invalid(
            "date-range inspection requires an explicit profile",
        ));
    }
    let mut truncated = false;
    let mut profiles = if let Some(profile) = o.profile {
        profile_valid(&profile)?;
        vec![profile]
    } else if browser == "safari" {
        vec!["Default".into()]
    } else if presence(&base)? {
        let mut profiles = Vec::new();
        for (index, entry) in fs::read_dir(&base).map_err(ApiError::io)?.enumerate() {
            if index >= o.max_entries {
                truncated = true;
                break;
            }
            let entry = entry.map_err(ApiError::io)?;
            let file_type = entry.file_type().map_err(ApiError::io)?;
            if file_type.is_dir() && !file_type.is_symlink() {
                if let Ok(name) = entry.file_name().into_string() {
                    if browser == "firefox" || name == "Default" || name.starts_with("Profile ") {
                        profiles.push(name);
                    }
                } else {
                    truncated = true;
                }
            }
        }
        profiles
    } else {
        vec![]
    };
    profiles.sort();
    let mut items = Vec::new();
    let started = Instant::now();
    'profiles: for profile in profiles {
        for kind in ["cache", "history", "cookies"] {
            if o.data_type.as_deref().is_some_and(|t| t != kind) {
                continue;
            }
            if items.len() >= o.limit || started.elapsed() > Duration::from_secs(30) {
                truncated = true;
                break 'profiles;
            }
            let mut item = json!({"browser":browser,"profile":profile,"data_type":kind,"time_range":if bounds.is_some(){"range"}else{"all"},"clear_time_ranges":["all"],"sync_state":"unknown","cloud_effects":"not verified; data may return through sync","credentials":"excluded"});
            let result: Result<Value> = if let Some(bounds) = bounds {
                history_count(&home,browser,&profile,bounds,o.max_bytes,o.max_entries,&names(browser)).map(|count|json!({"availability":"available","inspection":count,"clear_availability":"unsupported_capability","reason":"Date-range mutation requires a transactional browser-aware adapter; no file removal plan is generated"}))
            } else {
                (|| {
                    let (paths, writers) = paths(&home, browser, &profile, kind)?;
                    let running = crate::platform::running(&writers)?;
                    let mut present = false;
                    let paths = paths
                        .iter()
                        .map(|p| {
                            let exists = presence(p)?;
                            present |= exists;
                            Ok(json!({"path":PathValue::from_path(p),"exists":exists}))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    Ok(
                        json!({"paths":paths,"running":running,"availability":if running{"busy"}else if present{"available"}else{"not_found"},"consequences":if kind=="cookies"{"Signs out local accounts; browser sync may restore data"}else if kind=="history"{"Moves the complete local history store to Trash, including download history where stored together. Trash retains recoverable history; bookmarks are excluded. Cloud sync is not inspected or cleared."}else{"Moves only mapped local cache stores to Trash"}}),
                    )
                })()
            };
            if browser == "firefox" && kind == "history"
                || browser == "safari" && (kind == "cookies" || profile != "Default")
            {
                item["clear_time_ranges"] = json!([]);
            }
            match result {
                Ok(fields) => item
                    .as_object_mut()
                    .unwrap()
                    .extend(fields.as_object().unwrap().clone()),
                Err(e) => {
                    item["availability"] = json!(match e.code.as_str() {
                        "RESOURCE_BUSY" => "busy",
                        "NOT_FOUND" => "not_found",
                        "ACCESS_DENIED" | "IO_ERROR" => "unavailable",
                        _ => "unsupported_capability",
                    });
                    item["error"] = json!({"code":e.code,"message":e.message});
                }
            }
            items.push(item);
        }
    }
    Ok(
        json!({"items":items,"truncated":truncated,"credentials":"excluded","content_read":bounds.is_some(),"source_modified":false,"scope":"mapped_local_stores_only","profile_coverage":if browser=="safari"{"Default only; named profiles unsupported"}else{"discovered profile directories"},"range_semantics":"UTC Unix milliseconds; inclusive start, exclusive end; persisted visit timestamps"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    fn root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("macctl-privacy-fixture-")
            .tempdir_in("/private/tmp")
            .unwrap()
    }
    fn fixture(home: &Path, browser: &str) -> (PathBuf, Connection) {
        let path = history_path(home, browser, "Default").unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let db = Connection::open(&path).unwrap();
        let (table, col, values) = match browser {
            "chrome" => (
                "visits",
                "visit_time",
                vec![
                    11_644_473_601_000_000_i64,
                    11_644_473_602_000_000,
                    11_644_473_603_000_000,
                ],
            ),
            "firefox" => (
                "moz_historyvisits",
                "visit_date",
                vec![1_000_000, 2_000_000, 3_000_000],
            ),
            _ => (
                "history_visits",
                "visit_time",
                vec![-978_307_199, -978_307_198, -978_307_197],
            ),
        };
        db.execute_batch(&format!("CREATE TABLE {table} ({col} REAL); CREATE TABLE bookmarks (title TEXT); INSERT INTO bookmarks VALUES ('keep');")).unwrap();
        for value in values {
            db.execute(&format!("INSERT INTO {table} VALUES (?1)"), [value])
                .unwrap();
        }
        (path, db)
    }
    #[test]
    fn persisted_timestamp_epochs_have_half_open_boundaries_and_source_is_unchanged() {
        for browser in ["chrome", "firefox", "safari"] {
            let home = root();
            let (path, db) = fixture(home.path(), browser);
            drop(db);
            let before = fs::read(&path).unwrap();
            let identity = super::super::fingerprint(&path).unwrap();
            let value = history_count(
                home.path(),
                browser,
                "Default",
                (1000, 3000),
                snapshot_budget(),
                100,
                &[],
            )
            .unwrap();
            assert_eq!(value["visit_count"], 2, "{browser}");
            assert_eq!(value["count_semantics"], "exact");
            assert_eq!(fs::read(&path).unwrap(), before);
            assert_eq!(super::super::fingerprint(&path).unwrap(), identity);
            assert!(!PathBuf::from(format!("{}-shm", path.display())).exists());
            let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            assert_eq!(
                db.query_row("SELECT title FROM bookmarks", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "keep"
            );
        }
    }
    #[test]
    fn wal_snapshot_includes_committed_visits_without_modifying_source_sidecars() {
        let home = root();
        let (path, db) = fixture(home.path(), "firefox");
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; INSERT INTO moz_historyvisits VALUES (2500000);").unwrap();
        let paths = store_paths(&path);
        let before: Vec<_> = paths.iter().map(|p| fs::read(p).ok()).collect();
        let count = history_count(
            home.path(),
            "firefox",
            "Default",
            (1000, 3000),
            snapshot_budget(),
            100,
            &[],
        )
        .unwrap();
        assert_eq!(count["visit_count"], 3);
        for (p, bytes) in paths.iter().zip(before) {
            assert_eq!(fs::read(p).ok(), bytes);
        }
    }
    #[test]
    fn range_validation_never_widens_and_unknown_options_are_rejected() {
        assert!(range(None, Some(1), Some(2)).is_err());
        assert!(range(Some("last_hour"), None, None).is_err());
        assert!(range(Some("range"), Some(2), Some(2)).is_err());
        assert!(range(Some("range"), Some(-1), Some(2)).is_err());
        assert!(range(Some("range"), Some(0), Some(i64::MAX)).is_err());
        assert!(inspect(json!({"time_range":"range","start_unix_ms":0,"end_unix_ms":100,"data_type":"cookies"})).is_err());
        assert!(inspect(json!({"start_unix_ms":1000,"typo":true})).is_err());
        assert_eq!(schema()["additionalProperties"], false);
        assert!(schema()["properties"]["start_unix_ms"].is_object());
    }
    #[test]
    fn snapshots_enforce_byte_and_visit_budgets_and_reject_symlinks() {
        let home = root();
        let (path, db) = fixture(home.path(), "safari");
        drop(db);
        assert_eq!(
            history_count(home.path(), "safari", "Default", (1000, 3000), 1, 100, &[])
                .unwrap_err()
                .code,
            "BUDGET_EXCEEDED"
        );
        let count = history_count(
            home.path(),
            "safari",
            "Default",
            (1000, 4000),
            snapshot_budget(),
            1,
            &[],
        )
        .unwrap();
        assert_eq!(count["visit_count"], 1);
        assert_eq!(count["count_semantics"], "lower_bound");
        let original = path.with_extension("fixture");
        fs::rename(&path, &original).unwrap();
        symlink(original, &path).unwrap();
        assert!(
            history_count(
                home.path(),
                "safari",
                "Default",
                (1000, 4000),
                snapshot_budget(),
                100,
                &[]
            )
            .is_err()
        );
    }
    #[test]
    fn safari_allowlist_excludes_bookmarks_credentials_cookies_and_named_profiles() {
        let home = root();
        let (stores, writers) = paths(home.path(), "safari", "Default", "history").unwrap();
        assert_eq!(stores.len(), 4);
        assert!(stores.iter().all(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("History.db")
        }));
        assert!(writers.contains(&"SafariHistoryService".to_owned()));
        assert!(writers.contains(&"com.apple.WebKit.Networking".to_owned()));
        assert!(paths(home.path(), "safari", "Work", "history").is_err());
        assert!(paths(home.path(), "safari", "Default", "cookies").is_err());
        assert!(paths(home.path(), "firefox", "Default", "history").is_err());
        assert_eq!(
            paths(home.path(), "safari", "Default", "cache")
                .unwrap()
                .0
                .len(),
            2
        );
    }
    #[test]
    fn process_activity_blocks_history_inspection_before_snapshotting() {
        let home = root();
        let (_path, db) = fixture(home.path(), "safari");
        drop(db);
        let me = crate::platform::process(std::process::id() as i32).unwrap();
        let executable = me["executable"].as_str().unwrap();
        let name = Path::new(executable)
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            history_count(
                home.path(),
                "safari",
                "Default",
                (1000, 3000),
                snapshot_budget(),
                100,
                &[name]
            )
            .unwrap_err()
            .code,
            "RESOURCE_BUSY"
        );
    }
}
