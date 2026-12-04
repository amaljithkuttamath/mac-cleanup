use macctl_core::{ApiError, Result};
use serde_json::{Value, json};
use std::{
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
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
fn reader(
    mut stream: impl Read + Send + 'static,
    limit: usize,
    overflow: Arc<AtomicBool>,
) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut kept = vec![];
        let mut buffer = [0u8; 8192];
        loop {
            let count = stream.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            let room = limit.saturating_sub(kept.len());
            kept.extend_from_slice(&buffer[..count.min(room)]);
            if count > room {
                overflow.store(true, Ordering::Relaxed);
            }
        }
        Ok(kept)
    })
}
pub(crate) fn diskutil(args: &[String], timeout: Duration) -> Result<Vec<u8>> {
    if !cfg!(target_os = "macos") {
        return Err(ApiError::unsupported("diskutil requires macOS"));
    }
    let mut command = Command::new("/usr/sbin/diskutil");
    command
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command.spawn().map_err(ApiError::io)?;
    let overflow = Arc::new(AtomicBool::new(false));
    let stdout = reader(child.stdout.take().unwrap(), OUTPUT_LIMIT, overflow.clone());
    let stderr = reader(child.stderr.take().unwrap(), 65536, overflow.clone());
    let deadline = Instant::now() + timeout;
    let mut stopped = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(ApiError::io)? {
            break status;
        }
        if Instant::now() >= deadline || overflow.load(Ordering::Relaxed) {
            stopped = Some(if overflow.load(Ordering::Relaxed) {
                "OUTPUT_LIMIT"
            } else {
                "TIMEOUT"
            });
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            break child.wait().map_err(ApiError::io)?;
        }
        thread::sleep(Duration::from_millis(10));
    };
    // A process group cannot leave descendants holding inherited output pipes indefinitely.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let output = stdout
        .join()
        .map_err(|_| ApiError::new("IO_ERROR", "Output reader panicked", 8))?
        .map_err(ApiError::io)?;
    let errors = stderr
        .join()
        .map_err(|_| ApiError::new("IO_ERROR", "Error reader panicked", 8))?
        .map_err(ApiError::io)?;
    if let Some(reason) = stopped {
        return Err(ApiError::new(
            reason,
            "diskutil exceeded its bounded execution budget; outcome may require reconciliation",
            8,
        ));
    }
    if overflow.load(Ordering::Relaxed) {
        return Err(ApiError::new(
            "OUTPUT_LIMIT",
            "diskutil output exceeded limit",
            8,
        ));
    }
    if !status.success() {
        let detail = String::from_utf8_lossy(&errors).into_owned();
        let lower = detail.to_ascii_lowercase();
        let permission = lower.contains("permission")
            || lower.contains("not permitted")
            || lower.contains("privilege")
            || lower.contains("must be root");
        let mut error = ApiError::new(
            if permission {
                "USER_ACTION_REQUIRED"
            } else {
                "NATIVE_COMMAND_FAILED"
            },
            if detail.is_empty() {
                "diskutil failed".into()
            } else {
                detail
            },
            if permission { 4 } else { 8 },
        );
        error.details = json!({"executable":"/usr/sbin/diskutil","exit_status":status.code(),"stdout":String::from_utf8_lossy(&output)});
        return Err(error);
    }
    Ok(output)
}
pub(crate) fn plist(args: &[String]) -> Result<Value> {
    crate::native::plist(&diskutil(args, Duration::from_secs(10))?)
}
