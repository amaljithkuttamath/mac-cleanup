use macctl_core::{ActionSpec, ApiError, FileIdentity, Intent, PathValue, Result, decode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs::{self, File},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Entry {
    pub relative: Vec<u8>,
    pub identity: FileIdentity,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_permissions: Option<Vec<Permission>>,
    pub path: PathValue,
    pub destination: Option<PathValue>,
    pub acknowledge_activity_unknown: bool,
    #[serde(default)]
    pub provider_guard: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scanner_evidence: Option<Value>,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    restore_permissions: Option<Vec<Permission>>,
    #[serde(default)]
    acknowledge_activity_unknown: bool,
    #[serde(default)]
    provider_guard: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scanner_evidence: Option<Value>,
}
pub(crate) fn owned_identity(m: &fs::Metadata) -> Result<FileIdentity> {
    if m.uid() != unsafe { libc::geteuid() } {
        return Err(ApiError::new(
            "OWNERSHIP_UNVERIFIED",
            "Target must be owned by invoking user",
            4,
        ));
    }
    if !m.is_file() && !m.is_dir() {
        return Err(ApiError::invalid(
            "Only ordinary files and directories are supported; no symlinks or special files",
        ));
    }
    Ok(FileIdentity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        modified_sec: m.mtime(),
        modified_nsec: m.mtime_nsec(),
        changed_sec: m.ctime(),
        changed_nsec: m.ctime_nsec(),
        mode: m.mode(),
        uid: m.uid(),
        links: m.nlink(),
    })
}
pub(crate) fn fail_stale() -> ApiError {
    ApiError::new(
        "PLAN_STALE",
        "Target identity or directory manifest changed",
        5,
    )
}
fn cstr(bytes: &[u8]) -> Result<CString> {
    CString::new(bytes).map_err(|_| ApiError::invalid("NUL in path"))
}
fn fd(result: i32) -> Result<File> {
    if result < 0 {
        Err(ApiError::io(std::io::Error::last_os_error()))
    } else {
        Ok(unsafe { File::from_raw_fd(result) })
    }
}
// Walk every ancestor by descriptor: an attacker cannot redirect an ancestor between opens.
pub(crate) fn parent(path: &Path) -> Result<(File, CString)> {
    if !path.is_absolute() {
        return Err(ApiError::invalid("Paths must be absolute"));
    }
    let parts: Vec<_> = path.components().collect();
    if parts.len() < 2
        || parts
            .iter()
            .any(|p| matches!(p, Component::ParentDir | Component::CurDir))
    {
        return Err(ApiError::invalid("Unsafe path"));
    }
    let mut current = fd(unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    })?;
    for part in &parts[1..parts.len() - 1] {
        let name = cstr(part.as_os_str().as_bytes())?;
        current = fd(unsafe {
            libc::openat(
                current.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })?;
    }
    Ok((current, cstr(parts.last().unwrap().as_os_str().as_bytes())?))
}
pub(crate) fn open_target(path: &Path) -> Result<File> {
    let (p, n) = parent(path)?;
    fd(unsafe {
        libc::openat(
            p.as_raw_fd(),
            n.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    })
}
fn scope(path: &Path) -> Result<()> {
    let unsafe_roots = [
        "/",
        "/Users",
        "/Applications",
        "/Library",
        "/System",
        "/bin",
        "/sbin",
        "/usr",
        "/etc",
        "/private",
        "/private/etc",
        "/private/var",
        "/private/tmp",
        "/Volumes",
        "/dev",
    ];
    if unsafe_roots.iter().any(|p| path == Path::new(p))
        || ["/System", "/bin", "/sbin", "/usr", "/dev", "/private/etc"]
            .iter()
            .any(|p| path.starts_with(p))
        || std::env::var_os("HOME").is_some_and(|h| path == Path::new(&h))
    {
        return Err(ApiError::invalid(
            "System and user roots are not mutation targets",
        ));
    }
    parent(path)?;
    Ok(())
}
pub(crate) fn snapshot(path: &Path) -> Result<Vec<Entry>> {
    scope(path)?;
    let mut out = vec![];
    let root = owned_identity(&open_target(path)?.metadata().map_err(ApiError::io)?)?;
    if parent(path)?.0.metadata().map_err(ApiError::io)?.dev() != root.device {
        return Err(ApiError::invalid("Target is a mount root"));
    }
    walk(path, path, root.device, &mut out)?;
    Ok(out)
}
fn walk(root: &Path, path: &Path, device: u64, out: &mut Vec<Entry>) -> Result<()> {
    if out.len() >= 100_000 {
        return Err(ApiError::invalid("Manifest exceeds 100000 entries"));
    }
    let identity = owned_identity(&open_target(path)?.metadata().map_err(ApiError::io)?)?;
    if identity.device != device {
        return Err(ApiError::invalid("Mount boundary in target tree"));
    }
    let directory = identity.mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFDIR);
    out.push(Entry {
        relative: path
            .strip_prefix(root)
            .unwrap()
            .as_os_str()
            .as_bytes()
            .to_vec(),
        identity,
    });
    if directory {
        let mut children: Vec<_> = fs::read_dir(path)
            .map_err(ApiError::io)?
            .map(|v| v.map(|v| v.path()))
            .collect::<std::io::Result<_>>()
            .map_err(ApiError::io)?;
        children.sort();
        for child in children {
            walk(root, &child, device, out)?;
        }
    }
    Ok(())
}
pub fn prepare_file(intent: &Intent) -> Result<ActionSpec> {
    if !is_file(&intent.kind) {
        return Err(ApiError::unsupported(&intent.kind));
    }
    let opts: Options = decode(if intent.params.is_null() {
        json!({})
    } else {
        intent.params.clone()
    })?;
    let path = intent
        .path
        .clone()
        .ok_or_else(|| ApiError::invalid("path required"))?;
    let source = path.to_path()?;
    let manifest = snapshot(&source)?;
    if let Some(permissions) = &opts.restore_permissions
        && (intent.kind != "files.restore"
            || permissions.len() != manifest.len()
            || !permissions
                .iter()
                .zip(&manifest)
                .all(|(p, e)| p.relative == e.relative && p.mode & !0o777 == 0))
    {
        return Err(ApiError::invalid(
            "restore_permissions must match the exact restore manifest",
        ));
    }
    if matches!(intent.kind.as_str(), "files.delete" | "trash.purge")
        && manifest.iter().any(|e| {
            e.identity.mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFREG)
                && e.identity.links > 1
        })
    {
        return Err(ApiError::unsupported(
            "Irreversible deletion of multiply-linked files; select Trash instead",
        ));
    }
    if manifest.len() > 1 && !opts.acknowledge_activity_unknown && opts.provider_guard.is_none() {
        return Err(ApiError::new(
            "ACTIVITY_UNVERIFIED",
            "Directory activity is unknown; explicit acknowledge_activity_unknown is required",
            4,
        ));
    }
    if matches!(intent.kind.as_str(), "files.restore" | "files.quarantine") {
        let dest = intent
            .destination
            .as_ref()
            .ok_or_else(|| ApiError::invalid("destination required"))?
            .to_path()?;
        destination_available(&source, &dest)?;
    } else if intent.destination.is_some() {
        return Err(ApiError::invalid(
            "destination is only valid for restore/quarantine",
        ));
    }
    let bytes = manifest
        .iter()
        .filter(|e| e.identity.mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFREG))
        .map(|e| e.identity.size)
        .sum();
    Ok(ActionSpec {
        id: macctl_core::new_id("a"),
        kind: intent.kind.clone(),
        params: serde_json::to_value(FileParams {
            path,
            restore_permissions: opts.restore_permissions,
            destination: intent.destination.clone(),
            acknowledge_activity_unknown: opts.acknowledge_activity_unknown,
            provider_guard: opts.provider_guard,
            category: opts.category,
            app: opts.app,
            component: opts.component,
            privacy: opts.privacy,
            scanner_evidence: opts.scanner_evidence,
        })
        .unwrap(),
        expected: json!({"manifest":manifest,"in_use":"unknown","automatic_eligible":false}),
        irreversible: matches!(intent.kind.as_str(), "files.delete" | "trash.purge"),
        estimated_bytes: bytes,
    })
}
pub(crate) fn is_file(kind: &str) -> bool {
    matches!(
        kind,
        "files.trash" | "files.delete" | "files.restore" | "files.quarantine" | "trash.purge"
    )
}
pub(crate) fn manifest(a: &ActionSpec) -> Result<Vec<Entry>> {
    decode(a.expected["manifest"].clone())
}
pub(crate) fn params(a: &ActionSpec) -> Result<FileParams> {
    decode(a.params.clone())
}
pub(crate) fn validate(a: &ActionSpec) -> Result<()> {
    let p = params(a)?;
    let path = p.path.to_path()?;
    let current = snapshot(&path).map_err(|error| {
        if error.code == "ACCESS_DENIED" {
            error
        } else {
            let mut stale = fail_stale();
            stale.details = json!({"cause":error});
            stale
        }
    })?;
    if current != manifest(a)? {
        return Err(fail_stale());
    }
    if let Some(destination) = p.destination {
        destination_available(&path, &destination.to_path()?)?;
    }
    Ok(())
}
pub(crate) fn destination_available(source: &Path, dest: &Path) -> Result<()> {
    scope(dest)?;
    if dest.starts_with(source) {
        return Err(ApiError::invalid("Destination cannot be inside source"));
    }
    let (p, _) = parent(dest)?;
    if p.metadata().map_err(ApiError::io)?.uid() != unsafe { libc::geteuid() } {
        return Err(ApiError::new(
            "OWNERSHIP_UNVERIFIED",
            "Destination parent must be user-owned",
            4,
        ));
    }
    if p.metadata().map_err(ApiError::io)?.dev()
        != open_target(source)?.metadata().map_err(ApiError::io)?.dev()
    {
        return Err(ApiError::unsupported("Cross-volume restore/quarantine"));
    }
    match fs::symlink_metadata(dest) {
        Ok(_) => Err(ApiError::new(
            "DESTINATION_CONFLICT",
            "Destination exists",
            6,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ApiError::io(e)),
    }
}
pub(crate) fn move_exact(source: &Path, dest: &Path) -> Result<()> {
    destination_available(source, dest)?;
    let (sp, sn) = parent(source)?;
    let (dp, dn) = parent(dest)?;
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            sp.as_raw_fd(),
            sn.as_ptr(),
            dp.as_raw_fd(),
            dn.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            sp.as_raw_fd(),
            sn.as_ptr(),
            dp.as_raw_fd(),
            dn.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(ApiError::io(std::io::Error::last_os_error()));
    }
    sp.sync_all().map_err(ApiError::io)?;
    dp.sync_all().map_err(ApiError::io)?;
    Ok(())
}
pub(crate) fn holding_path(a: &ActionSpec) -> Result<PathBuf> {
    let source = params(a)?.path.to_path()?;
    Ok(source
        .parent()
        .ok_or_else(|| ApiError::invalid("Missing source parent"))?
        .join(format!(".macctl-delete-{}", a.id)))
}
fn rename_noreplace(sp: &File, sn: &CString, dp: &File, dn: &CString) -> Result<()> {
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            sp.as_raw_fd(),
            sn.as_ptr(),
            dp.as_raw_fd(),
            dn.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            sp.as_raw_fd(),
            sn.as_ptr(),
            dp.as_raw_fd(),
            dn.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result != 0 {
        return Err(ApiError::io(std::io::Error::last_os_error()));
    }
    Ok(())
}
pub(crate) fn delete_exact(a: &ActionSpec) -> Result<()> {
    use std::os::unix::ffi::OsStringExt;
    let source = params(a)?.path.to_path()?;
    let holding_path = holding_path(a)?;
    let (holding_parent, holding_name) = parent(&holding_path)?;
    if unsafe { libc::mkdirat(holding_parent.as_raw_fd(), holding_name.as_ptr(), 0o700) } != 0 {
        return Err(ApiError::io(std::io::Error::last_os_error()));
    }
    let holding = open_target(&holding_path)?;
    let outcome = (|| {
        for (index, entry) in manifest(a)?.iter().rev().enumerate() {
            let path = source.join(std::ffi::OsString::from_vec(entry.relative.clone()));
            let (p, n) = parent(&path)?;
            let target = fd(unsafe {
                libc::openat(
                    p.as_raw_fd(),
                    n.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            })?;
            let actual = owned_identity(&target.metadata().map_err(ApiError::io)?)?;
            let directory = actual.mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFDIR);
            if (directory
                && (actual.device != entry.identity.device
                    || actual.inode != entry.identity.inode
                    || actual.mode != entry.identity.mode
                    || actual.uid != entry.identity.uid))
                || (!directory && actual != entry.identity)
            {
                return Err(fail_stale());
            }
            let held_name = cstr(index.to_string().as_bytes())?;
            // Capture by rename, then inspect the captured identity before unlink. A racing
            // replacement is retained for reconciliation, never irreversibly removed.
            rename_noreplace(&p, &n, &holding, &held_name)?;
            p.sync_all().map_err(ApiError::io)?;
            holding.sync_all().map_err(ApiError::io)?;
            let held = fd(unsafe {
                libc::openat(
                    holding.as_raw_fd(),
                    held_name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            })?;
            let captured = owned_identity(&held.metadata().map_err(ApiError::io)?)?;
            if captured.device != actual.device
                || captured.inode != actual.inode
                || captured.size != actual.size
                || captured.mode != actual.mode
                || captured.uid != actual.uid
                || captured.links != actual.links
                || captured.modified_sec != actual.modified_sec
                || captured.modified_nsec != actual.modified_nsec
            {
                return Err(fail_stale());
            }
            // rmdir refuses newly created children. Never enumerate deletion targets here.
            if unsafe {
                libc::unlinkat(
                    holding.as_raw_fd(),
                    held_name.as_ptr(),
                    if directory { libc::AT_REMOVEDIR } else { 0 },
                )
            } != 0
            {
                return Err(ApiError::io(std::io::Error::last_os_error()));
            }
            holding.sync_all().map_err(ApiError::io)?;
        }
        Ok(())
    })();
    // Only an empty holding directory can be removed; uncertainty preserves its contents.
    let removed = unsafe {
        libc::unlinkat(
            holding_parent.as_raw_fd(),
            holding_name.as_ptr(),
            libc::AT_REMOVEDIR,
        )
    } == 0;
    holding_parent.sync_all().map_err(ApiError::io)?;
    if let Err(mut error) = outcome {
        error.details = json!({"holding_path":PathValue::from_path(&holding_path),"holding_directory_preserved":!removed,"recovery":"Inspect operation and holding directory; no automatic destructive replay"});
        return Err(error);
    }
    if !removed {
        return Err(ApiError::new(
            "RECONCILIATION_REQUIRED",
            "Deletion finished but holding directory changed; inspect preserved contents",
            6,
        ));
    }
    Ok(())
}
/// Verify directory metadata, traversal, and enumeration access without opening or
/// inspecting any existing Trash item. One readdir call bounds the probe even for
/// very large Trash directories; TCC denial must fail before the source moves.
pub(crate) fn trash_directory_access(path: &Path) -> Result<()> {
    use std::os::fd::IntoRawFd;
    let directory = open_target(path)?;
    let metadata = directory.metadata().map_err(ApiError::io)?;
    if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(ApiError::new(
            "TRASH_UNAVAILABLE",
            "Native Trash must be an existing user-owned directory",
            4,
        ));
    }
    // Unlike fstat, a relative lookup verifies directory search access as well.
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            directory.as_raw_fd(),
            c".".as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(ApiError::io(std::io::Error::last_os_error()));
    }
    let descriptor = directory.into_raw_fd();
    let stream = unsafe { libc::fdopendir(descriptor) };
    if stream.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { libc::close(descriptor) };
        return Err(ApiError::io(error));
    }
    // fdopendir takes ownership of the descriptor only on success.
    #[cfg(target_os = "macos")]
    unsafe {
        *libc::__error() = 0;
    }
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = 0;
    }
    let entry = unsafe { libc::readdir(stream) };
    let error = if entry.is_null() {
        let e = std::io::Error::last_os_error();
        (e.raw_os_error() != Some(0)).then_some(e)
    } else {
        None
    };
    unsafe { libc::closedir(stream) };
    if let Some(error) = error {
        return Err(ApiError::io(error));
    }
    Ok(())
}
pub(crate) fn native_trash_preflight(source: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::{
            ffi::{CStr, OsString},
            os::unix::ffi::OsStringExt,
        };
        unsafe extern "C" {
            fn macctl_trash_directory(
                path: *const libc::c_char,
                directory: *mut *mut libc::c_char,
                message: *mut *mut libc::c_char,
                error_number: *mut libc::c_int,
            ) -> libc::c_int;
        }
        let source = cstr(source.as_os_str().as_bytes())?;
        let mut directory = std::ptr::null_mut();
        let mut message = std::ptr::null_mut();
        let mut error_number = 0;
        let ok = unsafe {
            macctl_trash_directory(
                source.as_ptr(),
                &mut directory,
                &mut message,
                &mut error_number,
            )
        };
        if ok == 0 {
            let detail = if message.is_null() {
                "Native Trash directory is unavailable".into()
            } else {
                unsafe { CStr::from_ptr(message) }
                    .to_string_lossy()
                    .into_owned()
            };
            unsafe { libc::free(message.cast()) };
            let denied = matches!(error_number, libc::EACCES | libc::EPERM);
            return Err(ApiError::new(
                if denied {
                    "ACCESS_DENIED"
                } else {
                    "TRASH_UNAVAILABLE"
                },
                format!(
                    "Cannot verify native Trash access before moving the selected item: {detail}"
                ),
                4,
            ));
        }
        let path = PathBuf::from(OsString::from_vec(
            unsafe { CStr::from_ptr(directory) }.to_bytes().to_vec(),
        ));
        unsafe { libc::free(directory.cast()) };
        trash_directory_access(&path).map_err(|mut error| {
            error.message = format!(
                "Cannot verify native Trash access before moving the selected item: {}",
                error.message
            );
            error
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = source;
        Err(ApiError::unsupported("Native Trash requires macOS"))
    }
}
pub(crate) fn native_trash(path: &Path) -> Result<PathBuf> {
    native_trash_preflight(path)?;
    #[cfg(target_os = "macos")]
    {
        use std::{
            ffi::{CStr, OsString},
            os::unix::ffi::OsStringExt,
        };
        unsafe extern "C" {
            fn macctl_trash(
                path: *const libc::c_char,
                dest: *mut *mut libc::c_char,
                message: *mut *mut libc::c_char,
            ) -> libc::c_int;
        }
        let p = cstr(path.as_os_str().as_bytes())?;
        let mut dest = std::ptr::null_mut();
        let mut msg = std::ptr::null_mut();
        let ok = unsafe { macctl_trash(p.as_ptr(), &mut dest, &mut msg) };
        if ok == 0 {
            let message = if msg.is_null() {
                "Native Trash failed".into()
            } else {
                unsafe { CStr::from_ptr(msg) }
                    .to_string_lossy()
                    .into_owned()
            };
            unsafe { libc::free(msg.cast()) };
            return Err(ApiError::new("TRASH_FAILED", message, 8));
        }
        let result = PathBuf::from(OsString::from_vec(
            unsafe { CStr::from_ptr(dest) }.to_bytes().to_vec(),
        ));
        unsafe { libc::free(dest.cast()) };
        Ok(result)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Err(ApiError::unsupported("Native Trash requires macOS"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Permission {
    pub relative: Vec<u8>,
    pub mode: u32,
}
pub(crate) fn original_permissions(manifest: &[Entry]) -> Vec<Permission> {
    manifest
        .iter()
        .map(|e| Permission {
            relative: e.relative.clone(),
            mode: e.identity.mode & 0o777,
        })
        .collect()
}
pub(crate) fn set_permissions(
    root: &Path,
    manifest: &[Entry],
    restore: Option<&[Permission]>,
) -> Result<()> {
    use std::os::unix::ffi::OsStringExt;
    if let Some(modes) = restore
        && (modes.len() != manifest.len()
            || !modes
                .iter()
                .zip(manifest)
                .all(|(p, e)| p.relative == e.relative && p.mode & !0o777 == 0))
    {
        return Err(ApiError::invalid("Invalid permission manifest"));
    }
    for (index, entry) in manifest.iter().enumerate().rev() {
        let path = root.join(std::ffi::OsString::from_vec(entry.relative.clone()));
        let file = open_target(&path)?;
        let identity = owned_identity(&file.metadata().map_err(ApiError::io)?)?;
        if identity.device != entry.identity.device || identity.inode != entry.identity.inode {
            return Err(fail_stale());
        }
        let directory = identity.mode & u32::from(libc::S_IFMT) == u32::from(libc::S_IFDIR);
        let mode = restore.map_or(if directory { 0o700 } else { 0o600 }, |permissions| {
            permissions[index].mode
        });
        if unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) } != 0 {
            return Err(ApiError::io(std::io::Error::last_os_error()));
        }
        file.sync_all().map_err(ApiError::io)?;
    }
    Ok(())
}

fn open_file_names() -> Result<Vec<u8>> {
    let output = std::process::Command::new("/usr/sbin/lsof")
        .args([
            "-n",
            "-P",
            "-w",
            "-F0n",
            "-u",
            &unsafe { libc::getuid() }.to_string(),
        ])
        .output()
        .map_err(ApiError::io)?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err(ApiError::new(
            "ACTIVITY_UNVERIFIED",
            "Could not check which files are open. Try again.",
            4,
        ));
    }
    if observed_paths(&output.stdout).next().is_none() {
        return Err(ApiError::new(
            "ACTIVITY_UNVERIFIED",
            "Open file information is unavailable.",
            4,
        ));
    }
    Ok(output.stdout)
}

fn observed_paths(output: &[u8]) -> impl Iterator<Item = &Path> {
    use std::os::unix::ffi::OsStrExt;
    output.split(|&byte| byte == 0).filter_map(|field| {
        let name = field
            .strip_prefix(b"n")
            .filter(|name| name.starts_with(b"/"))?;
        Some(Path::new(std::ffi::OsStr::from_bytes(name)))
    })
}

/// Batch review needs a lookup for many targets. During apply only the current target is queried.
pub fn open_cleanup_paths() -> Result<std::collections::HashSet<PathBuf>> {
    let output = open_file_names()?;
    let mut paths = std::collections::HashSet::new();
    for path in observed_paths(&output) {
        for ancestor in path.ancestors() {
            if !paths.insert(ancestor.to_path_buf()) {
                break;
            }
        }
    }
    Ok(paths)
}

pub(crate) fn cleanup_target_open(target: &Path) -> Result<bool> {
    let output = open_file_names()?;
    Ok(observed_paths(&output).any(|path| path.starts_with(target)))
}
