use crate::*;
#[path = "local_system.rs"]
mod local_system;
use macctl_core::PathValue;
use std::{
    fs,
    io::Read,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const EXECUTABLES: &[&str] = &[
    "/bin/ps",
    "/usr/bin/codesign",
    "/bin/launchctl",
    "/usr/bin/plutil",
    "/usr/bin/vm_stat",
    "/usr/sbin/sysctl",
    "/bin/df",
    "/usr/sbin/diskutil",
    "/usr/bin/tmutil",
    "/usr/bin/csrutil",
    "/usr/sbin/spctl",
    "/usr/bin/fdesetup",
    "/usr/bin/dscacheutil",
    "/usr/bin/sw_vers",
    "/usr/bin/sfltool",
    "/usr/bin/uptime",
    "/opt/homebrew/bin/brew",
    "/usr/local/bin/brew",
    "/usr/local/bin/docker",
    "/opt/homebrew/bin/docker",
    "/opt/homebrew/bin/clamscan",
    "/usr/local/bin/clamscan",
];
fn drain(mut r: impl Read, overflow: Arc<AtomicBool>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut b = [0; 8192];
    loop {
        match r.read(&mut b) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let remaining = (1024 * 1024usize).saturating_sub(out.len());
                out.extend_from_slice(&b[..n.min(remaining)]);
                if n > remaining {
                    overflow.store(true, Ordering::SeqCst);
                }
            }
        }
    }
    out
}
pub(crate) fn command(exe: &str, args: &[String], seconds: u64) -> Result<(i32, String, String)> {
    if !EXECUTABLES.contains(&exe) {
        return Err(ApiError::invalid("executable not allowlisted"));
    }
    if !std::path::Path::new(exe).exists() {
        return Err(dependency(exe));
    }
    let mut child = Command::new(exe)
        .process_group(0)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LC_ALL", "C")
        .env("HOME", std::env::var_os("HOME").unwrap_or_default())
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_ANALYTICS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(ApiError::io)?;
    let overflow = Arc::new(AtomicBool::new(false));
    let out = child.stdout.take().expect("piped");
    let err = child.stderr.take().expect("piped");
    let a = overflow.clone();
    let b = overflow.clone();
    let out = thread::spawn(move || drain(out, a));
    let err = thread::spawn(move || drain(err, b));
    let start = Instant::now();
    let mut failure = None;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(ApiError::io)? {
            break s;
        }
        if start.elapsed() > Duration::from_secs(seconds.min(60)) || overflow.load(Ordering::SeqCst)
        {
            failure = Some(ApiError::new(
                "BUDGET_EXCEEDED",
                "subprocess exceeded time/output budget",
                3,
            ));
            let _ = child.kill();
            break child.wait().map_err(ApiError::io)?;
        }
        thread::sleep(Duration::from_millis(10));
    };
    // SAFETY: the spawned child created its own process group; stop remaining descendants before draining pipes.
    unsafe {
        libc::killpg(child.id() as i32, libc::SIGKILL);
    }
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if overflow.load(Ordering::SeqCst) {
        failure = Some(ApiError::new(
            "BUDGET_EXCEEDED",
            "subprocess output exceeded 1 MiB",
            3,
        ));
    }
    if let Some(e) = failure {
        return Err(e);
    }
    Ok((
        status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    ))
}
pub(crate) fn run(exe: &str, args: &[String], seconds: u64) -> Result<String> {
    let (code, out, err) = command(exe, args, seconds)?;
    if code != 0 {
        return Err(ApiError::new(
            "PROVIDER_FAILED",
            format!(
                "{exe} exited {code}: {}",
                err.chars().take(1000).collect::<String>()
            ),
            8,
        ));
    }
    Ok(out)
}
fn observe(exe: &str, args: &[&str]) -> Value {
    match run(
        exe,
        &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
        10,
    ) {
        Ok(s) => json!({"availability":"available","output":s}),
        Err(e) => {
            json!({"availability":if e.code=="DEPENDENCY_MISSING"{"dependency_missing"}else{"unavailable"},"error":e})
        }
    }
}
pub(crate) fn processes() -> Result<Vec<Value>> {
    let raw = run(
        "/bin/ps",
        &[
            "-ww".into(),
            "-axo".into(),
            "pid=,uid=,ppid=,%cpu=,rss=,lstart=,comm=".into(),
        ],
        5,
    )?;
    let mut out = Vec::new();
    for line in raw.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 11 {
            continue;
        }
        let pid = fields[0].parse::<i32>().ok();
        if pid.is_none() {
            continue;
        }
        out.push(json!({"pid":pid,"uid":fields[1].parse::<u32>().ok(),"ppid":fields[2].parse::<i32>().ok(),"cpu_percent":fields[3].parse::<f64>().ok(),"resident_bytes":fields[4].parse::<u64>().ok().map(|n|n*1024),"started":fields[5..10].join(" "),"executable":fields[10..].join(" ")}));
    }
    Ok(out)
}
pub(crate) fn process(pid: i32) -> Result<Value> {
    processes()?
        .into_iter()
        .find(|p| p["pid"] == pid)
        .ok_or_else(|| ApiError::new("NOT_FOUND", "process not found", 2))
}
pub(crate) fn process_identity(pid: i32) -> Result<Value> {
    let p = process(pid)?;
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = std::mem::size_of::<libc::proc_bsdinfo>();
        // SAFETY: buffer points to properly sized writable storage, initialized only on a full result.
        let read = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size as i32,
            )
        };
        if read != size as i32 {
            return Err(ApiError::new(
                "PROCESS_UNAVAILABLE",
                "Cannot read native process start identity",
                4,
            ));
        }
        // SAFETY: proc_pidinfo returned the complete proc_bsdinfo structure.
        let info = unsafe { info.assume_init() };
        Ok(
            json!({"pid":pid,"uid":info.pbi_uid,"started_sec":info.pbi_start_tvsec,"started_usec":info.pbi_start_tvusec,"executable":p["executable"]}),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = p;
        Err(ApiError::new(
            "UNSUPPORTED_CAPABILITY",
            "Native process start identity currently requires macOS",
            7,
        ))
    }
}
fn matches_processes(rows: &[Value], names: &[String]) -> bool {
    rows.iter().any(|p| {
        let exe = p["executable"].as_str().unwrap_or("");
        names.iter().any(|n| {
            if n.contains('/') {
                exe == n || exe.starts_with(&format!("{n}/"))
            } else {
                std::path::Path::new(exe)
                    .file_name()
                    .and_then(|f| f.to_str())
                    .is_some_and(|name| {
                        name == n
                            || name.strip_prefix(n).is_some_and(|suffix| {
                                suffix.starts_with(" (")
                                    || (suffix.starts_with('.')
                                        && suffix[1..]
                                            .chars()
                                            .all(|c| c.is_ascii_digit() || c == '.'))
                            })
                    })
            }
        })
    })
}
pub(crate) fn running(names: &[String]) -> Result<bool> {
    Ok(matches_processes(&processes()?, names))
}
/// One-second observations for per-file scan classification only. Mutation guards never use this cache.
pub(crate) fn running_cached(names: &[String]) -> Result<bool> {
    type ProcessCache = std::sync::Mutex<Option<(Instant, Vec<Value>)>>;
    static CACHE: std::sync::OnceLock<ProcessCache> = std::sync::OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .map_err(|_| ApiError::new("INTERNAL_ERROR", "process observation lock poisoned", 1))?;
    if cache
        .as_ref()
        .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(1))
    {
        *cache = Some((Instant::now(), processes()?));
    }
    Ok(matches_processes(
        &cache
            .as_ref()
            .ok_or_else(|| ApiError::new("INTERNAL_ERROR", "process observation missing", 1))?
            .1,
        names,
    ))
}
pub(crate) fn containers() -> Value {
    let exe = ["/usr/local/bin/docker", "/opt/homebrew/bin/docker"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists());
    match exe {
        Some(exe) => {
            json!({"images":observe(exe,&["image","ls","--no-trunc","--format","{{json .}}"]),"containers":observe(exe,&["container","ls","--all","--no-trunc","--format","{{json .}}"]),"mutation":unavailable("Broad prune cannot freeze affected resources; volumes are never cache")})
        }
        None => json!({"availability":"dependency_missing","dependency":"docker"}),
    }
}
pub(crate) fn startup(o: &InspectOptions) -> Result<Value> {
    let dir = o.home()?.join("Library/LaunchAgents");
    let mut items = Vec::new();
    let mut errors = Vec::new();
    let paths = if let Some(p) = &o.path {
        vec![p.clone()]
    } else {
        match fs::read_dir(&dir) {
            Ok(rd) => rd
                .take(o.max_entries)
                .filter_map(|e| e.ok().map(|e| e.path()))
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(ApiError::io(e)),
        }
    };
    for p in paths {
        if p.extension().is_none_or(|s| s != "plist") {
            continue;
        }
        match crate::files::plist(&p){Ok(v)=>items.push(json!({"path":PathValue::from_path(&p),"label":v["Label"],"program":v["Program"],"run_at_load":v["RunAtLoad"],"keep_alive":v["KeepAlive"],"control":if p.parent()==Some(dir.as_path()){"user_launch_agent"}else{"inspection_only"}})),Err(e)=>errors.push(json!({"path":PathValue::from_path(&p),"error":e}))}
    }
    items.sort_by(|a, b| {
        a["path"]["display"]
            .as_str()
            .cmp(&b["path"]["display"].as_str())
    });
    let count = items.len();
    items.truncate(o.limit);
    Ok(
        json!({"items":items,"errors":errors,"truncated":count>o.limit,"modern_items":local_system::startup_inventory(o),"other_login_items_control":unavailable("SMAppService does not control arbitrary apps; manage them in System Settings"),"launch_agent_scope":"selected_path_or_current_user_Library/LaunchAgents"}),
    )
}
pub(crate) fn inspect(method: &str, o: &InspectOptions, _offline: bool) -> Result<Value> {
    match method {
        "browser.resources" => {
            let rows = processes()?;
            let mut items: Vec<Value> = rows
                .into_iter()
                .filter(|p| p["uid"].as_u64() == Some(unsafe { libc::getuid() } as u64))
                .filter_map(|mut p| {
                    let exe = p["executable"].as_str().unwrap_or("");
                    let browser = [
                        ("Google Chrome.app/", "Chrome"),
                        ("Safari.app/", "Safari"),
                        ("Firefox.app/", "Firefox"),
                        ("Microsoft Edge.app/", "Edge"),
                        ("Brave Browser.app/", "Brave"),
                        ("Arc.app/", "Arc"),
                    ]
                    .iter()
                    .find(|(name, _)| {
                        exe.to_ascii_lowercase()
                            .contains(&name.to_ascii_lowercase())
                    })
                    .map(|(_, name)| *name)?;
                    p["browser"] = json!(browser);
                    Some(p)
                })
                .collect();
            items.sort_by(|a, b| {
                b["resident_bytes"]
                    .as_u64()
                    .cmp(&a["resident_bytes"].as_u64())
            });
            let total = items.len();
            items.truncate(o.limit);
            Ok(
                json!({"items":items,"total":total,"coverage":if total>o.limit{"partial"}else{"identified_current_user_browser_processes"},"tab_mapping":"not_available_without_browser_integration","memory_semantics":"Per-process resident bytes; summing shared pages can overcount"}),
            )
        }
        "processes.list" => {
            let mut items = processes()?;
            let total = items.len();
            items.truncate(o.limit);
            Ok(
                json!({"items":items,"total":total,"truncated":total>o.limit,"arguments":"excluded"}),
            )
        }
        "processes.inspect" => process(o.pid.ok_or_else(|| ApiError::invalid("pid required"))?),
        "performance.sample" => Ok(
            json!({"sample_kind":"instantaneous","vm":observe("/usr/bin/vm_stat",&[]),"swap":observe("/usr/sbin/sysctl",&["vm.swapusage"]),"load":observe("/usr/bin/uptime",&[]),"energy":unavailable("No per-process energy API integrated"),"thermal":unavailable("No thermal provider integrated")}),
        ),
        "system.health" | "maintenance.checks" => Ok(
            json!({"load":observe("/usr/bin/uptime",&[]),"storage":observe("/bin/df",&["-k","/"]),"security":posture(),"aggregate_score":null}),
        ),
        "system.permissions" => {
            let h = o.home()?;
            let roots = if o.roots.is_empty() {
                vec![h.join("Library/Caches"), h.join("Library/LaunchAgents")]
            } else {
                o.roots.clone()
            };
            Ok(
                json!({"items":roots.iter().map(|p|json!({"path":PathValue::from_path(p),"directory_read":match fs::read_dir(p){Ok(_)=>"available",Err(e)if e.kind()==std::io::ErrorKind::NotFound=>"absent",Err(_)=>"permission_required"}})).collect::<Vec<_>>(),"full_disk_access":"not_inferred","elevation":"never_requested"}),
            )
        }
        "storage.volumes" => Ok(
            json!({"volumes":observe("/usr/sbin/diskutil",&["list","-plist"]),"space":observe("/bin/df",&["-k"])}),
        ),
        "storage.cloud" => Ok(
            json!({"scope":o.roots,"eviction":unavailable("No provider-authorized eviction adapter; ordinary deletion is not eviction"),"hydration":"never_requested","placeholder_detection":".icloud names only; other providers unknown"}),
        ),
        "storage.snapshots" => Ok(
            json!({"snapshots":observe("/usr/bin/tmutil",&["listlocalsnapshots","/"]),"delete":unavailable("Snapshot deletion requires an integrated authorized provider")}),
        ),
        "startup.list" | "startup.inspect" => startup(o),
        "startup.inventory" => Ok(local_system::startup_inventory(o)),
        "disk.health" => local_system::disk_health(o),
        "security.definitions" => Ok(local_system::security_definitions()),
        "updates.check" | "updates.inspect" => updates(o),
        "security.posture" => Ok(posture()),
        "security.scan" => security_scan(o),
        "security.findings" => Err(ApiError::new(
            "NOT_FOUND",
            "No scan result supplied; use security.scan and persist its evidence",
            2,
        )),
        "maintenance.tasks" => Ok(
            json!({"items":[{"id":"dns.flush","availability":"available","action":"maintenance.run","command":"/usr/bin/dscacheutil -flushcache","scope":"directory_service_cache","irreversible":true,"limitations":"Does not send privileged signals to mDNSResponder"},{"id":"spotlight.rebuild","availability":"user_action_required","reason":"No nonprivileged scoped rebuild adapter"}]}),
        ),
        "diagnostics.collect" => diagnostics(o),
        "diagnostics.inspect" => Err(ApiError::new(
            "NOT_FOUND",
            "Diagnostics are returned inline; no stored report id supplied",
            2,
        )),
        _ => Err(ApiError::unsupported(method)),
    }
}
fn posture() -> Value {
    json!({"sip":observe("/usr/bin/csrutil",&["status"]),"gatekeeper":observe("/usr/sbin/spctl",&["--status"]),"filevault":observe("/usr/bin/fdesetup",&["status"]),"xprotect":{"availability":"observation_only","on_demand_scan":"unsupported"},"malware_diagnosis":null})
}
fn updates(o: &InspectOptions) -> Result<Value> {
    let exe = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .ok_or_else(|| dependency("Homebrew"))?;
    let mut args = vec!["outdated".into(), "--json=v2".into()];
    if let Some(id) = &o.id {
        if !crate::files::valid_id(id) {
            return Err(ApiError::invalid("invalid package id"));
        }
        args.push(id.clone());
    }
    let raw = run(exe, &args, 30)?;
    let data: Value = serde_json::from_str(&raw)
        .map_err(|e| ApiError::new("PROVIDER_FAILED", e.to_string(), 8))?;
    Ok(
        json!({"provider":"homebrew","source":"local_cached_metadata","network":false,"outdated":data,"mutation":unavailable("brew upgrade cannot pin all dependency and cleanup effects to this immutable manifest; update actions refused"),"system_updates":unavailable("Use Software Update"),"app_store_updates":unavailable("Use App Store")}),
    )
}
fn security_scan(o: &InspectOptions) -> Result<Value> {
    if o.roots.is_empty() {
        return Err(ApiError::invalid(
            "explicit roots required for malware scanning",
        ));
    }
    let exe = ["/opt/homebrew/bin/clamscan", "/usr/local/bin/clamscan"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .ok_or_else(|| dependency("ClamAV clamscan"))?;
    let version = run(exe, &["--version".into()], 5)?;
    let w = crate::files::walk(&o.roots, o.max_entries);
    if w.files.is_empty() {
        return Err(ApiError::new(
            "EMPTY_SCOPE",
            "No readable regular files selected; cannot report clean",
            3,
        ));
    }
    let mut findings = Vec::new();
    let mut errors = w.errors;
    let mut bytes = 0u64;
    let mut scanned = 0;
    let start = Instant::now();
    for p in &w.files {
        let m = fs::metadata(p).map_err(ApiError::io)?;
        if bytes.saturating_add(m.len()) > o.max_bytes || start.elapsed() > Duration::from_secs(30)
        {
            errors.push(json!({"code":"BUDGET_EXCEEDED"}));
            break;
        }
        if m.len() > 64 * 1024 * 1024 {
            errors.push(json!({"path":PathValue::from_path(p),"code":"ENGINE_SIZE_LIMIT"}));
            continue;
        }
        let (code, out, err) = command(
            exe,
            &[
                "--no-summary".into(),
                "--stdout".into(),
                "--max-filesize=64M".into(),
                "--max-scansize=128M".into(),
                "--".into(),
                p.to_str()
                    .ok_or_else(|| ApiError::invalid("scanner requires UTF-8 path"))?
                    .to_owned(),
            ],
            10,
        )?;
        bytes += m.len();
        scanned += 1;
        if code == 1 {
            findings.push(json!({"path":PathValue::from_path(p),"identity":crate::files::fingerprint(p)?,"evidence":out}));
        } else if code != 0 {
            errors.push(json!({"path":PathValue::from_path(p),"exit_code":code,"error":err}));
        }
    }
    Ok(
        json!({"engine":"ClamAV","version_and_definitions":version.trim(),"scanned_files":scanned,"logical_bytes":bytes,"findings":findings,"errors":errors,"coverage":if w.truncated||scanned<w.files.len()||!errors.is_empty(){"partial"}else{"selected_files"},"verdict":if findings.is_empty(){"no_detection_in_scanned_scope"}else{"detections"},"engine_limits":{"max_filesize":"64M","max_scansize":"128M"}}),
    )
}
fn diagnostics(o: &InspectOptions) -> Result<Value> {
    let sections = if o.sections.is_empty() {
        vec!["system".to_string(), "storage".to_string()]
    } else {
        o.sections.clone()
    };
    let mut data = serde_json::Map::new();
    for section in sections {
        let value = match section.as_str() {
            "system" => {
                json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"logical_cpus":std::thread::available_parallelism().map(|n|n.get()).ok(),"version":observe("/usr/bin/sw_vers",&[])})
            }
            "storage" => json!({"root_volume":observe("/bin/df",&["-k","/"])}),
            "security" => posture(),
            "performance" => json!({"vm":observe("/usr/bin/vm_stat",&[])}),
            _ => {
                return Err(ApiError::invalid(
                    "diagnostic sections: system, storage, security, performance",
                ));
            }
        };
        data.insert(section, value);
    }
    let raw = serde_json::to_string(&data).map_err(|e| ApiError::invalid(e.to_string()))?;
    let redacted = raw.replace(&o.home()?.to_string_lossy().to_string(), "<HOME>");
    Ok(
        json!({"id":macctl_core::new_id("diag"),"observed_at":macctl_core::now(),"sections":serde_json::from_str::<Value>(&redacted).map_err(|e|ApiError::invalid(e.to_string()))?,"redaction":{"home":true,"process_arguments":"excluded","environment":"excluded","file_contents":"excluded"},"upload":false}),
    )
}
