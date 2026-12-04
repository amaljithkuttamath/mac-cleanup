use macctl_core::{ApiError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, os::unix::fs::MetadataExt, path::Path};
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Identity {
    pub device: u64,
    pub inode: u64,
    pub size: u64,
    pub modified_sec: i64,
    pub modified_nsec: i64,
    pub changed_sec: i64,
    pub changed_nsec: i64,
    pub uid: u32,
    pub mode: u32,
}
pub(crate) fn no_symlinks(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(ApiError::invalid(
            "Absolute paths without parent traversal required",
        ));
    }
    let mut current = std::path::PathBuf::new();
    for component in path.components() {
        current.push(component);
        let meta = fs::symlink_metadata(&current).map_err(ApiError::io)?;
        if meta.file_type().is_symlink() {
            return Err(ApiError::invalid("Symlink traversal is unsupported"));
        }
    }
    Ok(())
}
pub(crate) fn identity(path: &Path) -> Result<Identity> {
    no_symlinks(path)?;
    let m = fs::symlink_metadata(path).map_err(ApiError::io)?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.nlink() != 1 {
        return Err(ApiError::new(
            "UNSAFE_RESOURCE",
            "Eviction requires an invoking-user-owned ordinary file without hard links",
            4,
        ));
    }
    Ok(Identity {
        device: m.dev(),
        inode: m.ino(),
        size: m.len(),
        modified_sec: m.mtime(),
        modified_nsec: m.mtime_nsec(),
        changed_sec: m.ctime(),
        changed_nsec: m.ctime_nsec(),
        uid: m.uid(),
        mode: m.mode(),
    })
}
#[cfg(target_os = "macos")]
mod bridge {
    use super::*;
    use std::{
        ffi::{CStr, CString},
        os::unix::ffi::OsStrExt,
    };
    unsafe extern "C" {
        fn macctl_image_groups(
            input: *const libc::c_char,
            output: *mut *mut libc::c_char,
            message: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn macctl_monitor_snapshot(
            details: libc::c_int,
            output: *mut *mut libc::c_char,
            message: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn macctl_cloud_status(
            path: *const libc::c_char,
            output: *mut *mut libc::c_char,
            message: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn macctl_cloud_evict(
            path: *const libc::c_char,
            expected: *const Identity,
            output: *mut *mut libc::c_char,
            message: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn macctl_plist_json(
            bytes: *const u8,
            length: usize,
            output: *mut *mut libc::c_char,
            message: *mut *mut libc::c_char,
        ) -> libc::c_int;
    }
    fn call(
        f: impl FnOnce(*mut *mut libc::c_char, *mut *mut libc::c_char) -> libc::c_int,
    ) -> Result<Value> {
        let mut output = std::ptr::null_mut();
        let mut message = std::ptr::null_mut();
        let ok = f(&mut output, &mut message);
        if ok == 0 {
            let detail = if message.is_null() {
                "Native API failed".into()
            } else {
                unsafe { CStr::from_ptr(message) }
                    .to_string_lossy()
                    .into_owned()
            };
            unsafe { libc::free(message.cast()) };
            let (code, exit) = if detail.contains("domain=macctl.native code=2:") {
                ("INVALID_NATIVE_RESPONSE", 8)
            } else if detail.contains("domain=macctl code=1:") {
                ("PLAN_STALE", 5)
            } else if detail.contains("domain=NSCocoaErrorDomain code=257:")
                || detail.contains("domain=NSCocoaErrorDomain code=513:")
                || detail.contains("domain=NSPOSIXErrorDomain code=13:")
                || detail.contains("domain=NSPOSIXErrorDomain code=1:")
            {
                ("ACCESS_DENIED", 4)
            } else {
                ("NATIVE_API_FAILED", 8)
            };
            return Err(ApiError::new(code, detail, exit));
        }
        if output.is_null() {
            return Err(ApiError::new(
                "NATIVE_API_FAILED",
                "Native API omitted response",
                8,
            ));
        }
        let value = serde_json::from_slice(unsafe { CStr::from_ptr(output) }.to_bytes())
            .map_err(|e| ApiError::new("INVALID_NATIVE_RESPONSE", e.to_string(), 8));
        unsafe { libc::free(output.cast()) };
        value
    }
    fn path(path: &Path) -> Result<CString> {
        CString::new(path.as_os_str().as_bytes()).map_err(|_| ApiError::invalid("NUL in path"))
    }
    pub(super) fn images(params: &Value) -> Result<Value> {
        let input = CString::new(params.to_string())
            .map_err(|_| ApiError::invalid("Image request contains NUL"))?;
        call(|o, m| unsafe { macctl_image_groups(input.as_ptr(), o, m) })
    }
    pub(super) fn monitors(details: bool) -> Result<Value> {
        call(|o, m| unsafe { macctl_monitor_snapshot(details as libc::c_int, o, m) })
    }
    pub(super) fn status(p: &Path) -> Result<Value> {
        let p = path(p)?;
        call(|o, m| unsafe { macctl_cloud_status(p.as_ptr(), o, m) })
    }
    pub(super) fn evict(p: &Path, expected: &Identity) -> Result<Value> {
        let p = path(p)?;
        call(|o, m| unsafe { macctl_cloud_evict(p.as_ptr(), expected, o, m) })
    }
    pub(super) fn plist(bytes: &[u8]) -> Result<Value> {
        call(|o, m| unsafe { macctl_plist_json(bytes.as_ptr(), bytes.len(), o, m) })
    }
}
pub(crate) fn status(path: &Path) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        bridge::status(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Err(ApiError::unsupported("Native iCloud APIs require macOS"))
    }
}
pub(crate) fn evict(path: &Path, expected: &Identity) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        bridge::evict(path, expected)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, expected);
        Err(ApiError::unsupported("Native iCloud APIs require macOS"))
    }
}
pub(crate) fn plist(bytes: &[u8]) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        bridge::plist(bytes)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = bytes;
        Err(ApiError::unsupported("Native property lists require macOS"))
    }
}

pub(crate) fn boot_session() -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        let mut bytes = [0u8; 128];
        let mut length = bytes.len();
        if unsafe {
            libc::sysctlbyname(
                c"kern.bootsessionuuid".as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut length,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return Err(ApiError::io(std::io::Error::last_os_error()));
        }
        let length = length.min(bytes.len());
        let end = bytes[..length]
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(length);
        let value = std::str::from_utf8(&bytes[..end])
            .map_err(|_| ApiError::new("NATIVE_API_FAILED", "Invalid boot session identity", 8))?;
        if value.is_empty() {
            return Err(ApiError::new(
                "NATIVE_API_FAILED",
                "Boot session identity unavailable",
                8,
            ));
        }
        Ok(value.to_owned())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(ApiError::unsupported(
            "Native boot session identity requires macOS",
        ))
    }
}
pub(crate) fn same_evicted_identity(before: &Identity, after: &Identity) -> bool {
    before.device == after.device
        && before.inode == after.inode
        && before.uid == after.uid
        && before.mode == after.mode
        && before.size == after.size
        && before.modified_sec == after.modified_sec
        && before.modified_nsec == after.modified_nsec
}

pub(crate) fn monitors(details: bool) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        bridge::monitors(details)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = details;
        Err(ApiError::unsupported("Native monitors require macOS"))
    }
}

pub(crate) fn images(params: &Value) -> Result<Value> {
    #[cfg(target_os = "macos")]
    {
        bridge::images(params)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = params;
        Err(ApiError::unsupported("Image analysis requires macOS"))
    }
}
