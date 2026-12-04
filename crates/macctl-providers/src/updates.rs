//! Same-volume staged application replacement, with the old bundle retained at staging.
#[path = "update_feed.rs"]
pub(crate) mod feed;
use crate::*;
use macctl_core::{ActionSpec, PathValue};
use serde_json::json;
use std::{fs, os::unix::fs::MetadataExt, path::Path};

fn paths(a: &ActionSpec) -> Result<(PathBuf, PathBuf)> {
    let target: PathValue = macctl_core::decode(a.params["target"].clone())?;
    let source: PathValue = macctl_core::decode(a.params["source"].clone())?;
    Ok((target.to_path()?, source.to_path()?))
}
fn strings(p: &Path) -> Result<String> {
    p.to_str()
        .map(str::to_owned)
        .ok_or_else(|| ApiError::invalid("signature adapter requires UTF-8 bundle path"))
}
fn bundle(p: &Path) -> Result<Value> {
    crate::files::no_symlinks(p)?;
    if !fs::metadata(p).map_err(ApiError::io)?.is_dir() || p.extension().is_none_or(|s| s != "app")
    {
        return Err(ApiError::invalid("existing .app directory required"));
    }
    let plist = crate::files::plist(&p.join("Contents/Info.plist"))?;
    let id = plist["CFBundleIdentifier"]
        .as_str()
        .filter(|s| crate::files::valid_id(s))
        .ok_or_else(|| ApiError::invalid("bundle identifier required"))?;
    let version = plist["CFBundleShortVersionString"]
        .as_str()
        .ok_or_else(|| ApiError::invalid("bundle version required"))?;
    Ok(json!({"bundle_id":id,"version":version}))
}
fn signer(p: &Path) -> Result<Value> {
    crate::platform::run(
        "/usr/bin/codesign",
        &[
            "--verify".into(),
            "--deep".into(),
            "--strict".into(),
            strings(p)?,
        ],
        20,
    )?;
    let (code, out, err) = crate::platform::command(
        "/usr/bin/codesign",
        &[
            "--display".into(),
            "--verbose=4".into(),
            "--requirements".into(),
            "-".into(),
            strings(p)?,
        ],
        10,
    )?;
    if code != 0 {
        return Err(ApiError::new(
            "SIGNATURE_INVALID",
            "Cannot inspect verified signature",
            8,
        ));
    }
    let text = format!("{out}\n{err}");
    let team = text.lines().find_map(|l| l.strip_prefix("TeamIdentifier="));
    let requirement = text
        .lines()
        .find_map(|l| l.strip_prefix("designated => "))
        .ok_or_else(|| {
            ApiError::new(
                "SIGNATURE_INVALID",
                "Designated code requirement missing",
                8,
            )
        })?;
    let principal = match team {
        Some(t) if t != "not set" && !t.is_empty() => format!("team:{t}"),
        _ if requirement.contains("anchor apple")
            && !requirement.contains("anchor apple generic") =>
        {
            "apple-platform".to_string()
        }
        _ => {
            return Err(ApiError::new(
                "SIGNATURE_INVALID",
                "Ad-hoc or unidentifiable signatures cannot authorize an app update",
                8,
            ));
        }
    };
    Ok(
        json!({"principal":principal,"designated_requirement":requirement,"verification":"codesign_deep_strict","gatekeeper_assessment":"not_performed_by_codesign","network":false}),
    )
}
/// Read the literal root quarantine attribute: root ctime is intentionally omitted
/// from manifests for rename-swap reconciliation, so it cannot protect this metadata.
fn quarantine_attribute(path: &Path) -> Result<Option<Vec<u8>>> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| ApiError::invalid("invalid quarantine path"))?;
        let mut bytes = vec![0u8; 4096];
        // The bounded buffer is writable; NOFOLLOW prevents dereferencing a replaced symlink.
        let len = unsafe {
            libc::getxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
                0,
                libc::XATTR_NOFOLLOW,
            )
        };
        if len < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ENOATTR) {
                return Ok(None);
            }
            return Err(ApiError::io(error));
        }
        bytes.truncate(len as usize);
        Ok(Some(bytes))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Ok(None)
    }
}

/// Establish web-download quarantine using the documented Launch Services resource
/// property API, rather than constructing undocumented quarantine flag strings.
fn quarantine_download(path: &Path) -> Result<()> {
    crate::files::no_symlinks(path)?;
    #[cfg(target_os = "macos")]
    {
        use std::{ffi::c_void, os::unix::ffi::OsStrExt};
        type Ref = *const c_void;
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFURLCreateFromFileSystemRepresentation(
                allocator: Ref,
                bytes: *const u8,
                length: isize,
                is_directory: u8,
            ) -> Ref;
            fn CFDictionaryCreate(
                allocator: Ref,
                keys: *const Ref,
                values: *const Ref,
                count: isize,
                key_callbacks: Ref,
                value_callbacks: Ref,
            ) -> Ref;
            fn CFURLSetResourcePropertyForKey(
                url: Ref,
                key: Ref,
                value: Ref,
                error: *mut Ref,
            ) -> u8;
            fn CFRelease(object: Ref);
            static kCFURLQuarantinePropertiesKey: Ref;
            static kCFTypeDictionaryKeyCallBacks: u8;
            static kCFTypeDictionaryValueCallBacks: u8;
        }
        #[link(name = "CoreServices", kind = "framework")]
        unsafe extern "C" {
            static kLSQuarantineTypeKey: Ref;
            static kLSQuarantineTypeWebDownload: Ref;
        }
        let bytes = path.as_os_str().as_bytes();
        // All borrowed byte arrays and framework constants outlive these synchronous calls.
        // Core Foundation callbacks retain and compare CFString keys by value.
        let success = unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(
                std::ptr::null(),
                bytes.as_ptr(),
                bytes.len() as isize,
                u8::from(path.is_dir()),
            );
            if url.is_null() {
                return Err(ApiError::invalid("Cannot construct quarantine file URL"));
            }
            let keys = [kLSQuarantineTypeKey];
            let values = [kLSQuarantineTypeWebDownload];
            let dictionary = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks).cast(),
                std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks).cast(),
            );
            if dictionary.is_null() {
                CFRelease(url);
                return Err(ApiError::invalid("Cannot construct quarantine properties"));
            }
            let mut error = std::ptr::null();
            let success = CFURLSetResourcePropertyForKey(
                url,
                kCFURLQuarantinePropertiesKey,
                dictionary,
                &mut error,
            ) != 0;
            if !error.is_null() {
                CFRelease(error);
            }
            CFRelease(dictionary);
            CFRelease(url);
            success
        };
        // The property setter can report success for unsupported filesystem properties;
        // require actual persisted quarantine metadata before returning any staged result.
        if !success || quarantine_attribute(path)?.is_none_or(|bytes| bytes.is_empty()) {
            return Err(ApiError::new(
                "QUARANTINE_FAILED",
                "Cannot establish downloaded-file quarantine; staging refused",
                8,
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(ApiError::unsupported("download quarantine requires macOS"))
    }
}

/// Includes every directory, file, and literal symlink. Does not traverse bundle symlinks.
fn manifest(root: &Path) -> Result<Value> {
    crate::files::no_symlinks(root)?;
    let root_meta = fs::symlink_metadata(root).map_err(ApiError::io)?;
    let mut entries = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut budget = 1024 * 1024 * 1024;
    while let Some(p) = stack.pop() {
        if entries.len() >= 100_000 {
            return Err(ApiError::new(
                "BUDGET_EXCEEDED",
                "App manifest exceeds 100000 entries",
                3,
            ));
        }
        let m = fs::symlink_metadata(&p).map_err(ApiError::io)?;
        if m.dev() != root_meta.dev() {
            return Err(ApiError::invalid("Bundle cannot cross a mount"));
        }
        let relative = p
            .strip_prefix(root)
            .map_err(|_| ApiError::invalid("bundle path escaped"))?;
        let mut identity = json!({"device":m.dev(),"inode":m.ino(),"size":m.len(),"mode":m.mode(),"uid":m.uid(),"gid":m.gid(),"mtime":m.mtime(),"mtime_nsec":m.mtime_nsec(),"ctime":m.ctime(),"ctime_nsec":m.ctime_nsec()});
        // Renaming changes only the top directory ctime; omit it so a swap has a testable postcondition.
        if p == root {
            identity["ctime"] = Value::Null;
            identity["ctime_nsec"] = Value::Null;
        }
        let content = if m.file_type().is_symlink() {
            json!({"symlink":PathValue::from_path(&fs::read_link(&p).map_err(ApiError::io)?)})
        } else if m.is_file() {
            json!({"sha256":crate::files::digest(&p,&mut budget)?})
        } else if m.is_dir() {
            let mut children = Vec::new();
            for e in fs::read_dir(&p).map_err(ApiError::io)? {
                children.push(e.map_err(ApiError::io)?.path());
                if entries.len() + stack.len() + children.len() > 100_000 {
                    return Err(ApiError::new(
                        "BUDGET_EXCEEDED",
                        "App tree exceeds entry budget",
                        3,
                    ));
                }
            }
            children.sort();
            stack.extend(children.into_iter().rev());
            json!({"directory":true})
        } else {
            return Err(ApiError::invalid(
                "Bundles cannot contain sockets, devices or pipes",
            ));
        };
        entries.push(json!({"relative":PathValue::from_path(relative),"identity":identity,"content":content}));
    }
    Ok(
        json!({"entries":entries,"bytes_hashed":1024*1024*1024-budget,"root_quarantine":quarantine_attribute(root)?}),
    )
}
fn scope(target: &Path, source: &Path) -> Result<()> {
    for p in [target, source] {
        crate::files::no_symlinks(p)?;
        let m = fs::symlink_metadata(p).map_err(ApiError::io)?;
        // SAFETY: getuid has no arguments and no side effects.
        let uid = unsafe { libc::getuid() };
        if m.uid() != uid || m.mode() & 0o022 != 0 {
            return Err(ApiError::new(
                "ACCESS_DENIED",
                "Both bundles must be invoking-user-owned and not group/world writable",
                4,
            ));
        }
        let parent = p
            .parent()
            .ok_or_else(|| ApiError::invalid("bundle parent missing"))?;
        if fs::metadata(parent).map_err(ApiError::io)?.mode() & 0o002 != 0 {
            return Err(ApiError::new(
                "ACCESS_DENIED",
                "Bundle parents cannot be world writable",
                4,
            ));
        }
    }
    let a = fs::metadata(target).map_err(ApiError::io)?;
    let b = fs::metadata(source).map_err(ApiError::io)?;
    if target.starts_with(source)
        || source.starts_with(target)
        || a.ino() == b.ino() && a.dev() == b.dev()
    {
        return Err(ApiError::invalid(
            "distinct nonoverlapping bundles required",
        ));
    }
    if a.dev() != b.dev() {
        return Err(ApiError::new(
            "UNSUPPORTED_CAPABILITY",
            "Atomic staged app update requires the same volume",
            7,
        ));
    }
    if crate::platform::running(&[strings(target)?, strings(source)?])? {
        return Err(ApiError::new(
            "RESOURCE_BUSY",
            "Quit target and staged applications before updating",
            6,
        ));
    }
    Ok(())
}
pub(crate) fn prepare(target: &Path, source: &Path) -> Result<Value> {
    if !cfg!(target_os = "macos") {
        return Err(ApiError::unsupported("staged app updates require macOS"));
    }
    scope(target, source)?;
    let old = bundle(target)?;
    let new = bundle(source)?;
    if old["bundle_id"] != new["bundle_id"] {
        return Err(ApiError::invalid(
            "staged bundle identifier differs from installed app",
        ));
    }
    let old_signer = signer(target)?;
    let new_signer = signer(source)?;
    if old_signer["principal"] != new_signer["principal"]
        || old_signer["designated_requirement"] != new_signer["designated_requirement"]
    {
        return Err(ApiError::new(
            "SIGNER_MISMATCH",
            "Update must preserve signing principal and designated requirement",
            8,
        ));
    }
    Ok(
        json!({"bundle_id":old["bundle_id"],"old_version":old["version"],"new_version":new["version"],"signer":new_signer,"target_manifest":manifest(target)?,"source_manifest":manifest(source)?}),
    )
}
pub(crate) fn validate(a: &ActionSpec) -> Result<()> {
    let (target, source) = paths(a)?;
    scope(&target, &source)?;
    if manifest(&target)? != a.expected["target_manifest"]
        || manifest(&source)? != a.expected["source_manifest"]
    {
        return Err(ApiError::new(
            "PLAN_STALE",
            "Staged or installed bundle changed",
            5,
        ));
    }
    Ok(())
}
fn swap(target: &Path, source: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let a = std::ffi::CString::new(target.as_os_str().as_bytes())
            .map_err(|_| ApiError::invalid("invalid target path"))?;
        let b = std::ffi::CString::new(source.as_os_str().as_bytes())
            .map_err(|_| ApiError::invalid("invalid source path"))?;
        // SAFETY: both C strings are live and NUL-terminated. RENAME_SWAP preserves both directories.
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } != 0 {
            return Err(ApiError::io(std::io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (target, source);
        Err(ApiError::unsupported("rename swap requires macOS"))
    }
}
pub(crate) fn execute(a: &ActionSpec) -> Result<Value> {
    validate(a)?;
    let (target, source) = paths(a)?;
    swap(&target, &source)?;
    let verification = reconcile(a)?;
    if verification["state"] != "completed" {
        return Err(ApiError::new(
            "RECONCILIATION_REQUIRED",
            "Bundle swap occurred but postconditions could not be proven",
            8,
        ));
    }
    Ok(
        json!({"target":PathValue::from_path(&target),"preserved_previous_bundle":PathValue::from_path(&source),"old_version":a.expected["old_version"],"new_version":a.expected["new_version"],"atomic_swap":true,"verification":verification,"undo":"Create and accept a fresh apps.update using the preserved previous bundle"}),
    )
}
pub(crate) fn reconcile(a: &ActionSpec) -> Result<Value> {
    let (target, source) = paths(a)?;
    let t = manifest(&target)?;
    let s = manifest(&source)?;
    let state = if t == a.expected["source_manifest"] && s == a.expected["target_manifest"] {
        "completed"
    } else if t == a.expected["target_manifest"] && s == a.expected["source_manifest"] {
        "not_started"
    } else {
        "reconciliation_required"
    };
    Ok(json!({"state":state,"automatic_replay":false}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(target_os = "macos")]
    fn exact_manifests_swap_and_reconcile_without_loss() {
        let t = tempfile::Builder::new()
            .prefix("macctl-stage-")
            .tempdir_in("/private/tmp")
            .unwrap();
        let a = t.path().join("old.app");
        let b = t.path().join("new.app");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("payload"), "old").unwrap();
        fs::write(b.join("payload"), "new").unwrap();
        quarantine_download(&b).unwrap();
        let quarantine = quarantine_attribute(&b).unwrap();
        assert!(quarantine.as_ref().is_some_and(|bytes| !bytes.is_empty()));
        let action = ActionSpec {
            id: "fixture".into(),
            kind: "apps.update".into(),
            params: json!({"target":PathValue::from_path(&a),"source":PathValue::from_path(&b)}),
            expected: json!({"target_manifest":manifest(&a).unwrap(),"source_manifest":manifest(&b).unwrap()}),
            irreversible: false,
            estimated_bytes: 0,
        };
        assert_eq!(reconcile(&action).unwrap()["state"], "not_started");
        swap(&a, &b).unwrap();
        assert_eq!(reconcile(&action).unwrap()["state"], "completed");
        assert_eq!(quarantine_attribute(&a).unwrap(), quarantine);
        assert_eq!(quarantine_attribute(&b).unwrap(), None);
        assert_eq!(fs::read_to_string(a.join("payload")).unwrap(), "new");
        assert_eq!(fs::read_to_string(b.join("payload")).unwrap(), "old");
        fs::write(a.join("payload"), "edited").unwrap();
        assert_eq!(
            reconcile(&action).unwrap()["state"],
            "reconciliation_required"
        );
    }
    #[test]
    fn manifest_includes_symlinks_without_following() {
        let t = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
        fs::write(t.path().join("a"), "data").unwrap();
        std::os::unix::fs::symlink("a", t.path().join("link")).unwrap();
        let result = manifest(t.path()).unwrap();
        assert_eq!(result["entries"].as_array().unwrap().len(), 3);
        assert!(result.to_string().contains("symlink"));
    }
    #[test]
    #[cfg(target_os = "macos")]
    fn root_quarantine_removal_invalidates_frozen_manifest_despite_omitted_ctime() {
        use std::os::unix::ffi::OsStrExt;
        let t = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
        let root = t.path().join("Fixture.app");
        fs::create_dir(&root).unwrap();
        let path = std::ffi::CString::new(root.as_os_str().as_bytes()).unwrap();
        let value = b"0081;12345678;fixture;";
        assert_eq!(
            unsafe {
                libc::setxattr(
                    path.as_ptr(),
                    c"com.apple.quarantine".as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                    libc::XATTR_NOFOLLOW,
                )
            },
            0
        );
        let frozen = manifest(&root).unwrap();
        assert_eq!(
            unsafe {
                libc::removexattr(
                    path.as_ptr(),
                    c"com.apple.quarantine".as_ptr(),
                    libc::XATTR_NOFOLLOW,
                )
            },
            0
        );
        assert_ne!(
            manifest(&root).unwrap(),
            frozen,
            "root quarantine must be covered despite root ctime being intentionally omitted"
        );
    }
    #[test]
    #[cfg(target_os = "macos")]
    fn web_download_quarantine_is_persisted_on_inert_archives_and_refuses_missing_files() {
        let t = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
        let archive = t.path().join("download.zip");
        fs::write(&archive, b"inert fixture").unwrap();
        quarantine_download(&archive).unwrap();
        assert!(
            quarantine_attribute(&archive)
                .unwrap()
                .is_some_and(|bytes| !bytes.is_empty())
        );
        assert_eq!(fs::read(&archive).unwrap(), b"inert fixture");
        assert!(quarantine_download(&t.path().join("missing.zip")).is_err());
    }
}
