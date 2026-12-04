//! Conservative ZIP subset: no links, extended metadata, encryption, descriptors or ZIP64.
use crate::*;
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
#[derive(Debug)]
struct Entry {
    name: String,
    offset: usize,
    compressed: usize,
    size: usize,
    method: u16,
    crc: u32,
    mode: u32,
    directory: bool,
}
fn invalid() -> ApiError {
    ApiError::invalid(
        "Unsupported or unsafe ZIP: requires ordinary files/directories, matching headers, bounded sizes; no links, ZIP64, encryption, descriptors or extended metadata",
    )
}
fn u16at(b: &[u8], p: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        b.get(p..p + 2).ok_or_else(invalid)?.try_into().unwrap(),
    ))
}
fn u32at(b: &[u8], p: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(p..p + 4).ok_or_else(invalid)?.try_into().unwrap(),
    ))
}
fn entries(bytes: &[u8]) -> Result<Vec<Entry>> {
    if bytes.len() > 256 * 1024 * 1024 || bytes.len() < 22 {
        return Err(invalid());
    }
    let end = (bytes.len().saturating_sub(65557)..=bytes.len() - 22)
        .rev()
        .find(|&p| {
            bytes[p..].starts_with(b"PK\x05\x06")
                && u16at(bytes, p + 20).is_ok_and(|n| p + 22 + n as usize == bytes.len())
        })
        .ok_or_else(invalid)?;
    if u16at(bytes, end + 4)? != 0
        || u16at(bytes, end + 6)? != 0
        || u16at(bytes, end + 8)? != u16at(bytes, end + 10)?
    {
        return Err(invalid());
    }
    let count = u16at(bytes, end + 10)? as usize;
    let start = u32at(bytes, end + 16)? as usize;
    if count == 0
        || count > 20000
        || start.checked_add(u32at(bytes, end + 12)? as usize) != Some(end)
    {
        return Err(invalid());
    }
    let mut pos = start;
    let mut total = 0u64;
    let mut names = BTreeSet::new();
    let mut ranges = Vec::new();
    let mut output = Vec::new();
    let mut root = None;
    for _ in 0..count {
        if bytes.get(pos..pos + 4) != Some(b"PK\x01\x02") {
            return Err(invalid());
        }
        let flags = u16at(bytes, pos + 8)?;
        let method = u16at(bytes, pos + 10)?;
        let crc = u32at(bytes, pos + 16)?;
        let compressed = u32at(bytes, pos + 20)? as usize;
        let size = u32at(bytes, pos + 24)? as usize;
        let name_len = u16at(bytes, pos + 28)? as usize;
        let extra = u16at(bytes, pos + 30)? as usize;
        let comment = u16at(bytes, pos + 32)? as usize;
        let mode = u32at(bytes, pos + 38)? >> 16;
        let offset = u32at(bytes, pos + 42)? as usize;
        let name = std::str::from_utf8(
            bytes
                .get(pos + 46..pos + 46 + name_len)
                .ok_or_else(invalid)?,
        )
        .map_err(|_| invalid())?
        .to_owned();
        let directory = name.ends_with('/');
        let path = name.trim_end_matches('/');
        if name.is_empty()
            || !name.is_ascii()
            || name.contains(['\\', ':'])
            || name.bytes().any(|b| b < 32 || b == 127)
            || path
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == ".." || p.ends_with(['.', ' ']))
            || !names.insert(path.to_ascii_lowercase())
        {
            return Err(invalid());
        }
        let first = path.split('/').next().ok_or_else(invalid)?;
        if !first.ends_with(".app") || root.as_deref().is_some_and(|r| r != first) {
            return Err(invalid());
        }
        root = Some(first.to_string());
        if flags & !0x800 != 0
            || ![0, 8].contains(&method)
            || extra != 0
            || u16at(bytes, pos + 34)? != 0
            || ![0, 0o100000, 0o040000].contains(&(mode & 0o170000))
            || (mode & 0o170000 == 0o040000) != directory && mode & 0o170000 != 0
            || size > 128 * 1024 * 1024
            || size as u64 > (compressed as u64).saturating_mul(100).max(4096)
            || directory && (size != 0 || compressed != 0)
        {
            return Err(invalid());
        }
        total += size as u64;
        if total > 512 * 1024 * 1024 {
            return Err(invalid());
        }
        if bytes.get(offset..offset + 4) != Some(b"PK\x03\x04")
            || u16at(bytes, offset + 6)? != flags
            || u16at(bytes, offset + 8)? != method
            || u32at(bytes, offset + 14)? != crc
            || u32at(bytes, offset + 18)? as usize != compressed
            || u32at(bytes, offset + 22)? as usize != size
            || u16at(bytes, offset + 26)? as usize != name_len
            || u16at(bytes, offset + 28)? != 0
            || bytes.get(offset + 30..offset + 30 + name_len) != Some(name.as_bytes())
        {
            return Err(invalid());
        }
        let data = offset + 30 + name_len;
        let data_end = data.checked_add(compressed).ok_or_else(invalid)?;
        if data_end > start || method == 0 && size != compressed {
            return Err(invalid());
        }
        ranges.push((offset, data_end));
        output.push(Entry {
            name,
            offset: data,
            compressed,
            size,
            method,
            crc,
            mode,
            directory,
        });
        pos = pos
            .checked_add(46 + name_len + extra + comment)
            .ok_or_else(invalid)?;
    }
    if pos != end {
        return Err(invalid());
    }
    ranges.sort();
    if ranges.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err(invalid());
    }
    // Prevent file-as-parent collisions regardless of central-directory ordering.
    let files: BTreeSet<_> = output
        .iter()
        .filter(|e| !e.directory)
        .map(|e| e.name.to_ascii_lowercase())
        .collect();
    if output.iter().any(|e| {
        let mut p = Path::new(&e.name).parent();
        while let Some(parent) = p {
            if files.contains(&parent.to_string_lossy().to_ascii_lowercase()) {
                return true;
            }
            p = parent.parent();
        }
        false
    }) {
        return Err(invalid());
    }
    Ok(output)
}
#[repr(C)]
struct ZStream {
    next_in: *mut u8,
    avail_in: libc::c_uint,
    total_in: libc::c_ulong,
    next_out: *mut u8,
    avail_out: libc::c_uint,
    total_out: libc::c_ulong,
    msg: *mut libc::c_char,
    state: *mut libc::c_void,
    zalloc: Option<
        unsafe extern "C" fn(*mut libc::c_void, libc::c_uint, libc::c_uint) -> *mut libc::c_void,
    >,
    zfree: Option<unsafe extern "C" fn(*mut libc::c_void, *mut libc::c_void)>,
    opaque: *mut libc::c_void,
    data_type: libc::c_int,
    adler: libc::c_ulong,
    reserved: libc::c_ulong,
}
#[link(name = "z")]
unsafe extern "C" {
    fn zlibVersion() -> *const libc::c_char;
    fn inflateInit2_(
        s: *mut ZStream,
        bits: libc::c_int,
        version: *const libc::c_char,
        size: libc::c_int,
    ) -> libc::c_int;
    fn inflate(s: *mut ZStream, flush: libc::c_int) -> libc::c_int;
    fn inflateEnd(s: *mut ZStream) -> libc::c_int;
    fn crc32(crc: libc::c_ulong, b: *const u8, len: libc::c_uint) -> libc::c_ulong;
}
fn decompress(bytes: &[u8], e: &Entry) -> Result<Vec<u8>> {
    let input = bytes
        .get(e.offset..e.offset + e.compressed)
        .ok_or_else(invalid)?;
    let output = if e.method == 0 {
        input.to_vec()
    } else {
        let mut output = vec![0; e.size + 1];
        // zlib specifies an all-zero stream with null allocator callbacks as its default initialization.
        let mut stream: ZStream = unsafe { std::mem::zeroed() };
        stream.next_in = input.as_ptr().cast_mut();
        stream.avail_in = input.len() as u32;
        stream.next_out = output.as_mut_ptr();
        stream.avail_out = output.len() as u32;
        let init = unsafe {
            inflateInit2_(
                &mut stream,
                -15,
                zlibVersion(),
                std::mem::size_of::<ZStream>() as i32,
            )
        };
        if init != 0 {
            return Err(invalid());
        }
        let status = unsafe { inflate(&mut stream, 4) };
        unsafe {
            inflateEnd(&mut stream);
        }
        if status != 1
            || stream.total_in as usize != input.len()
            || stream.total_out as usize != e.size
        {
            return Err(invalid());
        }
        output.truncate(e.size);
        output
    };
    if output.len() != e.size
        || unsafe { crc32(0, output.as_ptr(), output.len() as u32) } as u32 != e.crc
    {
        return Err(invalid());
    }
    Ok(output)
}
pub(super) fn extract(bytes: &[u8], destination: &Path) -> Result<std::path::PathBuf> {
    let list = entries(bytes)?;
    for e in &list {
        let path = destination.join(&e.name);
        if e.directory {
            fs::create_dir_all(&path).map_err(ApiError::io)?;
        } else {
            let data = decompress(bytes, e)?;
            fs::create_dir_all(path.parent().ok_or_else(invalid)?).map_err(ApiError::io)?;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path)
                .map_err(ApiError::io)?;
            file.write_all(&data).map_err(ApiError::io)?;
            file.set_permissions(fs::Permissions::from_mode(if e.mode & 0o111 != 0 {
                0o755
            } else {
                0o644
            }))
            .map_err(ApiError::io)?;
        }
    }
    Ok(destination.join(list[0].name.split('/').next().ok_or_else(invalid)?))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(name: &str, mode: u32, size: Option<u32>) -> Vec<u8> {
        let data = b"abc";
        let crc = 0x352441c2u32;
        let size = size.unwrap_or(3);
        let mut b = Vec::new();
        b.extend(b"PK\x03\x04");
        b.extend(20u16.to_le_bytes());
        b.extend([0; 8]);
        b.extend(crc.to_le_bytes());
        b.extend(3u32.to_le_bytes());
        b.extend(size.to_le_bytes());
        b.extend((name.len() as u16).to_le_bytes());
        b.extend([0; 2]);
        b.extend(name.as_bytes());
        b.extend(data);
        let start = b.len();
        b.extend(b"PK\x01\x02");
        b.extend(0x0314u16.to_le_bytes());
        b.extend(20u16.to_le_bytes());
        b.extend([0; 8]);
        b.extend(crc.to_le_bytes());
        b.extend(3u32.to_le_bytes());
        b.extend(size.to_le_bytes());
        b.extend((name.len() as u16).to_le_bytes());
        b.extend([0; 8]);
        b.extend((mode << 16).to_le_bytes());
        b.extend([0; 4]);
        b.extend(name.as_bytes());
        let len = b.len() - start;
        b.extend(b"PK\x05\x06");
        b.extend([0; 4]);
        b.extend(1u16.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend((len as u32).to_le_bytes());
        b.extend((start as u32).to_le_bytes());
        b.extend([0; 2]);
        b
    }
    #[test]
    fn normal_zip_extracts_exact_content() {
        let t = tempfile::tempdir().unwrap();
        let path = extract(
            &fixture("Example.app/Contents/data", 0o100644, None),
            t.path(),
        )
        .unwrap();
        assert_eq!(fs::read(path.join("Contents/data")).unwrap(), b"abc");
    }
    #[test]
    fn unsafe_archives_are_rejected_before_extract() {
        for name in [
            "../escaped",
            "/Example.app/a",
            "Example.app/../out",
            "Example.app/a\\b",
            "Example.app//a",
        ] {
            assert!(entries(&fixture(name, 0o100644, None)).is_err());
        }
        assert!(entries(&fixture("Example.app/link", 0o120777, None)).is_err());
        assert!(entries(&fixture("Example.app/bomb", 0o100644, Some(500_000_000))).is_err());
        let mut mismatch = fixture("Example.app/a", 0o100644, None);
        mismatch[30] = b'X';
        assert!(entries(&mismatch).is_err());
    }
    #[test]
    fn corrupted_payload_does_not_reach_disk() {
        let t = tempfile::tempdir().unwrap();
        let mut bytes = fixture("Example.app/a", 0o100644, None);
        bytes[43] = b'X';
        assert!(extract(&bytes, t.path()).is_err());
        assert!(!t.path().join("Example.app/a").exists());
    }
    #[test]
    fn raw_deflate_must_match_exact_declared_size_and_crc() {
        let bytes = [0x4b, 0x4c, 0x4a, 0x06, 0x00];
        let mut entry = Entry {
            name: "Example.app/data".into(),
            offset: 0,
            compressed: 5,
            size: 3,
            method: 8,
            crc: 0x352441c2,
            mode: 0o100644,
            directory: false,
        };
        assert_eq!(decompress(&bytes, &entry).unwrap(), b"abc");
        entry.size = 2;
        assert!(decompress(&bytes, &entry).is_err());
        entry.size = 3;
        entry.crc = 0;
        assert!(decompress(&bytes, &entry).is_err());
    }
    #[test]
    fn encrypted_link_metadata_descriptors_and_ratio_bombs_are_rejected() {
        for flags in [1u16, 8u16] {
            let mut bytes = fixture("Example.app/a", 0o100644, None);
            let central = bytes.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
            bytes[central + 8..central + 10].copy_from_slice(&flags.to_le_bytes());
            assert!(entries(&bytes).is_err());
        }
        let mut bytes = fixture("Example.app/a", 0o100644, None);
        let central = bytes.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
        bytes[central + 30..central + 32].copy_from_slice(&4u16.to_le_bytes());
        assert!(entries(&bytes).is_err());
        assert!(entries(&fixture("Example.app/bomb", 0o100644, Some(10000))).is_err());
    }
}
