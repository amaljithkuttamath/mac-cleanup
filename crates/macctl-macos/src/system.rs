use macctl_core::Result;
use serde_json::{Value, json};
#[cfg(target_os = "macos")]
fn sysctl_bytes(name: &std::ffi::CStr) -> Option<Vec<u8>> {
    let mut len = 0usize;
    // SAFETY: immutable NUL-terminated name, valid length pointer; null output queries length.
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
        || len > 1024 * 1024
    {
        return None;
    }
    let mut bytes = vec![0u8; len];
    // SAFETY: the buffer is allocated to len and both mutable pointers are valid for this call.
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    bytes.truncate(len);
    Some(bytes)
}
#[cfg(target_os = "macos")]
fn sysctl_string(name: &std::ffi::CStr) -> Option<String> {
    let bytes = sysctl_bytes(name)?;
    Some(
        String::from_utf8_lossy(&bytes)
            .trim_end_matches('\0')
            .to_string(),
    )
}
pub fn system_info() -> Result<Value> {
    let mut info = json!({"os":std::env::consts::OS,"architecture":std::env::consts::ARCH,"logical_cpus":std::thread::available_parallelism().map(|n|n.get()).ok(),"os_version":null,"hardware_model":null,"memory_bytes":null});
    #[cfg(target_os = "macos")]
    {
        info["os_version"] = json!(sysctl_string(c"kern.osproductversion"));
        info["hardware_model"] = json!(sysctl_string(c"hw.model"));
        info["memory_bytes"] = json!(
            sysctl_bytes(c"hw.memsize")
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
                .map(u64::from_ne_bytes)
        );
    }
    Ok(info)
}
