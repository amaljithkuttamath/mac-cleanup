//! Explicit vendor appcast checks. Downloads are inert; only apps.update may install.
#[path = "update_archive.rs"]
mod archive;
use crate::*;
use std::{cmp::Ordering, path::Path};

#[cfg(test)]
mod tests {
    use super::*;
    const FEED: &str = r#"<?xml version="1.0"?><rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel>
    <item><sparkle:version>12</sparkle:version><sparkle:shortVersionString>2.0</sparkle:shortVersionString><sparkle:minimumSystemVersion>13.0.0</sparkle:minimumSystemVersion><sparkle:hardwareRequirements>arm64</sparkle:hardwareRequirements><enclosure url="https://download.example.com/app.zip?a=1&amp;b=2" length="1024" sparkle:edSignature="signature"/></item>
    <item><enclosure sparkle:version="11" url="https://download.example.com/old.zip" length="12"/></item>
    </channel></rss>"#;
    #[test]
    fn appcast_reads_build_display_version_constraints_and_exact_enclosure() {
        let result = parse_feed(FEED.as_bytes(), "10", "14.0", "arm64").unwrap();
        assert_eq!(result[0]["build"], "12");
        assert_eq!(result[0]["version"], "2.0");
        assert_eq!(
            result[0]["download"]["url"],
            "https://download.example.com/app.zip?a=1&b=2"
        );
        assert_eq!(result[0]["download"]["length"], 1024);
        assert_eq!(result[0]["compatible"], true);
        assert_eq!(
            parse_feed(FEED.as_bytes(), "10", "12.0", "arm64").unwrap()[0]["compatible"],
            false
        );
        assert_eq!(
            parse_feed(FEED.as_bytes(), "10", "14.0", "x86_64").unwrap()[0]["compatible"],
            false
        );
        assert_eq!(
            parse_feed(FEED.as_bytes(), "12", "14.0", "arm64")
                .unwrap()
                .len(),
            0
        );
    }
    #[test]
    fn untrusted_xml_cannot_expand_entities_or_accept_malformed_markup() {
        assert!(
            parse_feed(
                b"<!DOCTYPE rss [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><rss>&x;</rss>",
                "1",
                "14",
                "arm64"
            )
            .is_err()
        );
        assert!(parse_feed(b"<rss><item></rss>", "1", "14", "arm64").is_err());
    }
    #[test]
    fn url_and_ip_filters_reject_private_credentials_options_and_ambiguous_authority() {
        for url in [
            "http://example.com/a",
            "https://127.0.0.1/a",
            "https://[::1]/a",
            "https://user@example.com/a",
            "https://example.com:444/a",
            "https://localhost/a",
            "https://example.com\\@evil.test/a",
            "https://foo.local/a",
            "https://example.com/a\n",
        ] {
            assert!(https_host(url).is_err(), "{url}");
        }
        assert_eq!(
            https_host("https://updates.example.com/a?x=1").unwrap(),
            "updates.example.com"
        );
        for ip in [
            "127.0.0.1",
            "10.1.1.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fc00::1",
            "::ffff:127.0.0.1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
    }
    #[test]
    fn versions_are_numeric_and_never_guess_prerelease_order() {
        assert_eq!(version_cmp("2.10", "2.9"), Some(Ordering::Greater));
        assert_eq!(version_cmp("2.0", "2"), Some(Ordering::Equal));
        assert_eq!(version_cmp("2.0-beta", "2.0"), None);
    }
    #[test]
    fn offline_staging_has_no_filesystem_or_network_side_effects() {
        let t = tempfile::tempdir().unwrap();
        assert!(stage(Path::new("/missing.app"), t.path(), false).is_err());
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 0);
    }
    #[test]
    #[cfg(target_os = "macos")]
    fn offline_check_reads_only_embedded_feed() {
        let t = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
        let app = t.path().join("Fixture.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"),r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.fixture</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1.0</string><key>SUFeedURL</key><string>https://updates.example.com/appcast.xml</string></dict></plist>"#).unwrap();
        let response = check(&app, false).unwrap();
        assert_eq!(response["network"], false);
        assert_eq!(
            response["feed_url"],
            "https://updates.example.com/appcast.xml"
        );
    }
}

const FEED_LIMIT: u64 = 1024 * 1024;
const DOWNLOAD_LIMIT: u64 = 256 * 1024 * 1024;
const SPARKLE: &str = "http://www.andymatuschak.org/xml-namespaces/sparkle";

pub(crate) fn version_cmp(a: &str, b: &str) -> Option<Ordering> {
    fn parts(s: &str) -> Option<Vec<u64>> {
        if s.is_empty() || s.len() > 128 {
            return None;
        }
        s.split('.')
            .map(|x| {
                if !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit()) {
                    x.parse().ok()
                } else {
                    None
                }
            })
            .collect()
    }
    let (a, b) = (parts(a)?, parts(b)?);
    for i in 0..a.len().max(b.len()) {
        let c = a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0));
        if c != Ordering::Equal {
            return Some(c);
        }
    }
    Some(Ordering::Equal)
}
fn https_host(url: &str) -> Result<String> {
    if url.len() > 4096 || url.bytes().any(|b| b <= 32 || b >= 127 || b == b'\\') {
        return Err(ApiError::invalid("invalid HTTPS URL"));
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| ApiError::invalid("HTTPS required"))?;
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.len() > 253
        || !host.contains('.')
        || host.ends_with('.')
        || host.ends_with(".local")
        || host.ends_with(".localhost")
        || host.ends_with(".internal")
        || host.parse::<std::net::IpAddr>().is_ok()
        || host.split('.').any(|s| {
            s.is_empty()
                || s.len() > 63
                || s.starts_with('-')
                || s.ends_with('-')
                || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || !host
            .rsplit('.')
            .next()
            .unwrap_or("")
            .bytes()
            .all(|b| b.is_ascii_alphabetic())
    {
        return Err(ApiError::invalid(
            "public DNS hostname required; ports and credentials forbidden",
        ));
    }
    Ok(host)
}
fn public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_broadcast()
                && !ip.is_documentation()
                && !ip.is_unspecified()
                && a != 0
                && a < 224
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 198 && (18..=19).contains(&b))
                && !(a == 192 && b == 0)
        }
        std::net::IpAddr::V6(ip) => {
            let s = ip.segments();
            s[0] & 0xe000 == 0x2000
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
                && s[0] != 0x2002
        }
    }
}

#[link(name = "xml2")]
unsafe extern "C" {
    fn xmlReaderForMemory(
        buffer: *const libc::c_char,
        size: libc::c_int,
        url: *const libc::c_char,
        encoding: *const libc::c_char,
        options: libc::c_int,
    ) -> *mut libc::c_void;
    fn xmlFreeTextReader(reader: *mut libc::c_void);
    fn xmlTextReaderRead(reader: *mut libc::c_void) -> libc::c_int;
    fn xmlTextReaderNodeType(reader: *mut libc::c_void) -> libc::c_int;
    fn xmlTextReaderDepth(reader: *mut libc::c_void) -> libc::c_int;
    fn xmlTextReaderConstLocalName(reader: *mut libc::c_void) -> *const libc::c_char;
    fn xmlTextReaderConstNamespaceUri(reader: *mut libc::c_void) -> *const libc::c_char;
    fn xmlTextReaderConstValue(reader: *mut libc::c_void) -> *const libc::c_char;
    fn xmlTextReaderMoveToFirstAttribute(reader: *mut libc::c_void) -> libc::c_int;
    fn xmlTextReaderMoveToNextAttribute(reader: *mut libc::c_void) -> libc::c_int;
    fn xmlTextReaderMoveToElement(reader: *mut libc::c_void) -> libc::c_int;
}
struct Reader(*mut libc::c_void);
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { xmlFreeTextReader(self.0) }
    }
}
fn xml_string(p: *const libc::c_char) -> String {
    // libxml2 owns and NUL-terminates these strings for the current reader node.
    if p.is_null() {
        String::new()
    } else {
        unsafe { std::ffi::CStr::from_ptr(p) }
            .to_string_lossy()
            .into_owned()
    }
}
fn parse_feed(bytes: &[u8], installed: &str, system: &str, arch: &str) -> Result<Vec<Value>> {
    let xml =
        std::str::from_utf8(bytes).map_err(|_| ApiError::invalid("UTF-8 appcast required"))?;
    if bytes.len() > FEED_LIMIT as usize
        || xml.contains("<!DOCTYPE")
        || xml.contains("<!ENTITY")
        || xml.contains('\0')
    {
        return Err(ApiError::invalid(
            "appcast exceeds budget or declares entities",
        ));
    }
    // NONET; no DTD loading, validation, recovery, or entity substitution. Suppress native error output.
    let reader = Reader(unsafe {
        xmlReaderForMemory(
            bytes.as_ptr().cast(),
            bytes.len() as i32,
            std::ptr::null(),
            std::ptr::null(),
            2048 | 32 | 64,
        )
    });
    if reader.0.is_null() {
        return Err(ApiError::invalid("invalid XML appcast"));
    }
    let mut rows = Vec::new();
    let mut item = serde_json::Map::new();
    let mut item_depth = None;
    let mut field = String::new();
    let mut count = 0;
    let mut rss = false;
    let mut channel = false;
    loop {
        let status = unsafe { xmlTextReaderRead(reader.0) };
        if status == 0 {
            break;
        }
        if status < 0 {
            return Err(ApiError::invalid("malformed XML appcast"));
        }
        count += 1;
        if count > 50_000 {
            return Err(ApiError::invalid("appcast node budget exceeded"));
        }
        let (kind, depth, name, ns) = unsafe {
            (
                xmlTextReaderNodeType(reader.0),
                xmlTextReaderDepth(reader.0),
                xml_string(xmlTextReaderConstLocalName(reader.0)),
                xml_string(xmlTextReaderConstNamespaceUri(reader.0)),
            )
        };
        if kind == 1 && depth == 0 {
            rss = name == "rss" && ns.is_empty();
        }
        if kind == 1 && depth == 1 && name == "channel" && ns.is_empty() {
            channel = true;
        }
        if depth > 32 || kind == 10 || kind == 5 {
            return Err(ApiError::invalid("unsafe XML structure"));
        }
        if kind == 1 && name == "item" && depth == 2 && ns.is_empty() {
            item.clear();
            item_depth = Some(depth);
            continue;
        }
        let Some(d) = item_depth else {
            continue;
        };
        if kind == 15 && depth == d && name == "item" {
            if rows.len() >= 500 {
                return Err(ApiError::invalid("appcast item budget exceeded"));
            }
            if let Some(row) = candidate(&item, installed, system, arch) {
                rows.push(row);
            }
            item_depth = None;
            continue;
        }
        if kind == 1 && depth == d + 1 {
            field.clear();
            if ns == SPARKLE {
                field = name.clone();
                item.entry(field.clone()).or_insert(json!(""));
            }
            if name == "link" && ns.is_empty() {
                field = "link".into();
            }
            if name == "enclosure" && ns.is_empty() {
                let mut enclosure = serde_json::Map::new();
                let mut has = unsafe { xmlTextReaderMoveToFirstAttribute(reader.0) };
                while has == 1 {
                    let (key, ns, value) = unsafe {
                        (
                            xml_string(xmlTextReaderConstLocalName(reader.0)),
                            xml_string(xmlTextReaderConstNamespaceUri(reader.0)),
                            xml_string(xmlTextReaderConstValue(reader.0)),
                        )
                    };
                    if ns.is_empty() || ns == SPARKLE {
                        enclosure.insert(key, json!(value));
                    }
                    has = unsafe { xmlTextReaderMoveToNextAttribute(reader.0) };
                }
                unsafe {
                    xmlTextReaderMoveToElement(reader.0);
                }
                if item.contains_key("download") {
                    item.insert("ambiguous_enclosure".into(), json!(true));
                }
                item.insert("download".into(), json!(enclosure));
            }
        } else if (kind == 3 || kind == 4) && depth == d + 2 && !field.is_empty() {
            let value = unsafe { xml_string(xmlTextReaderConstValue(reader.0)) };
            let previous = item.get(&field).and_then(Value::as_str).unwrap_or("");
            item.insert(field.clone(), json!(format!("{previous}{value}")));
        } else if kind == 15 && depth == d + 1 {
            field.clear();
        }
    }
    if !rss || !channel {
        return Err(ApiError::invalid("RSS channel appcast required"));
    }
    rows.sort_by(|a, b| {
        version_cmp(
            b["build"].as_str().unwrap_or(""),
            a["build"].as_str().unwrap_or(""),
        )
        .unwrap_or(Ordering::Equal)
    });
    Ok(rows)
}
fn candidate(
    item: &serde_json::Map<String, Value>,
    installed: &str,
    system: &str,
    arch: &str,
) -> Option<Value> {
    let get = |k: &str| {
        item.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    };
    let enclosure = item.get("download").cloned().unwrap_or(Value::Null);
    let attr = |k: &str| enclosure[k].as_str().unwrap_or("");
    let build = if get("version").is_empty() {
        attr("version")
    } else {
        get("version")
    };
    if version_cmp(build, installed) != Some(Ordering::Greater) || !get("channel").is_empty() {
        return None;
    }
    let min = get("minimumSystemVersion");
    let max = get("maximumSystemVersion");
    let hardware = get("hardwareRequirements");
    let compatible = (min.is_empty()
        || matches!(
            version_cmp(system, min),
            Some(Ordering::Greater | Ordering::Equal)
        ))
        && (max.is_empty()
            || matches!(
                version_cmp(system, max),
                Some(Ordering::Less | Ordering::Equal)
            ))
        && (hardware.is_empty() || hardware == arch);
    let url = attr("url");
    let length = attr("length").parse::<u64>().ok();
    let downloadable = compatible
        && https_host(url).is_ok()
        && length.is_some_and(|n| n > 0 && n <= DOWNLOAD_LIMIT)
        && !item.contains_key("informationalUpdate")
        && !item.contains_key("ambiguous_enclosure")
        && attr("deltaFrom").is_empty()
        && (attr("os").is_empty() || attr("os") == "macos");
    Some(
        json!({"build":build,"version":if get("shortVersionString").is_empty() { attr("shortVersionString") } else { get("shortVersionString") },"minimum_system_version":min,"maximum_system_version":max,"hardware_requirements":hardware,"compatible":compatible,"downloadable":downloadable,"download":{"url":url,"length":length,"type":attr("type"),"ed_signature":attr("edSignature")},"website":get("link"),"minimum_autoupdate_version":get("minimumAutoupdateVersion"),"authenticated":false,"automatic_install":false}),
    )
}

fn fetch(url: &str, limit: u64) -> Result<Vec<u8>> {
    use std::{
        io::Read,
        net::ToSocketAddrs,
        process::{Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering as AtomicOrdering},
        },
        time::{Duration, Instant},
    };
    let host = https_host(url)?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let lookup = host.clone();
    std::thread::spawn(move || {
        let _ = tx.send(
            (lookup.as_str(), 443)
                .to_socket_addrs()
                .map(|v| v.map(|a| a.ip()).collect::<Vec<_>>()),
        );
    });
    let addresses = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| ApiError::new("BUDGET_EXCEEDED", "DNS deadline exceeded", 3))?
        .map_err(ApiError::io)?;
    if addresses.is_empty() || addresses.iter().any(|ip| !public_ip(*ip)) {
        return Err(ApiError::invalid(
            "feed host resolved to a nonpublic address",
        ));
    }
    let ip = match addresses[0] {
        std::net::IpAddr::V4(ip) => ip.to_string(),
        std::net::IpAddr::V6(ip) => format!("[{ip}]"),
    };
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--noproxy",
            "*",
            "--proxy",
            "",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "--max-redirs",
            "0",
            "--max-filesize",
            &limit.to_string(),
            "--resolve",
            &format!("{host}:443:{ip}"),
            "--write-out",
            "%{http_code}",
            "--url",
            url,
        ])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(ApiError::io)?;
    let mut stdout = child.stdout.take().expect("piped");
    let overflow = Arc::new(AtomicBool::new(false));
    let over = overflow.clone();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut chunk = [0; 16384];
        loop {
            let n = stdout.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if bytes.len() as u64 + n as u64 > limit + 3 {
                over.store(true, AtomicOrdering::SeqCst);
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
        }
        Ok::<_, std::io::Error>(bytes)
    });
    let start = Instant::now();
    let status = loop {
        if overflow.load(AtomicOrdering::SeqCst) || start.elapsed() > Duration::from_secs(35) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(ApiError::new(
                "BUDGET_EXCEEDED",
                "HTTPS transfer exceeded byte/time budget",
                3,
            ));
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(ApiError::io(e));
            }
        }
    };
    let mut bytes = reader
        .join()
        .map_err(|_| ApiError::invalid("download reader failed"))?
        .map_err(ApiError::io)?;
    if !status.success()
        || !bytes.ends_with(b"200")
        || bytes.len() < 3
        || overflow.load(AtomicOrdering::SeqCst)
    {
        return Err(ApiError::new(
            "PROVIDER_FAILED",
            "HTTPS fetch failed; redirects are not followed",
            6,
        ));
    }
    bytes.truncate(bytes.len() - 3);
    Ok(bytes)
}
fn installed(target: &Path) -> Result<Value> {
    super::bundle(target)?;
    crate::files::plist(&target.join("Contents/Info.plist"))
}
pub(crate) fn check(target: &Path, online: bool) -> Result<Value> {
    let info = installed(target)?;
    let feed = info["SUFeedURL"].as_str();
    if !online {
        return Ok(
            json!({"network":false,"status":"online_check_required","feed_url":feed,"updates":[],"coverage":"installed_bundle_SUFeedURL_only"}),
        );
    }
    let Some(feed) = feed else {
        return Ok(json!({"network":false,"status":"unsupported_no_embedded_feed","updates":[]}));
    };
    if info["SURequireSignedFeed"].as_bool() == Some(true) {
        return Err(ApiError::unsupported(
            "This app requires signed appcasts; use its built-in updater",
        ));
    }
    let build = info["CFBundleVersion"]
        .as_str()
        .ok_or_else(|| ApiError::invalid("installed build version missing"))?;
    if version_cmp(build, build).is_none() {
        return Err(ApiError::unsupported(
            "Only numeric dotted build versions are supported; use the app updater",
        ));
    }
    let system = crate::platform::run("/usr/bin/sw_vers", &["-productVersion".into()], 5)?;
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    let data = fetch(feed, FEED_LIMIT)?;
    let updates = parse_feed(&data, build, system.trim(), arch)?;
    Ok(
        json!({"network":true,"status":"checked","target":macctl_core::PathValue::from_path(target),"bundle_id":info["CFBundleIdentifier"],"installed_build":build,"feed_url":feed,"updates":updates,"coverage":"numeric_default_channel_Sparkle_appcast","feed_authenticated":false,"installation":"requires_verified_staging_and_frozen_apps.update_plan"}),
    )
}

/// Download and validate a conservative ZIP subset. Never replaces or launches an app.
pub(crate) fn stage(target: &Path, staging: &Path, online: bool) -> Result<Value> {
    use std::{
        fs,
        io::Write,
        os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    };
    if !online {
        return Err(ApiError::invalid(
            "updates.stage requires explicit online=true and is unavailable offline",
        ));
    }
    let info = installed(target)?;
    if info["SUVerifyUpdateBeforeExtraction"].as_bool() == Some(true) {
        return Err(ApiError::unsupported(
            "App requires archive EdDSA verification before extraction; use its built-in updater",
        ));
    }
    crate::files::no_symlinks(staging)?;
    if staging.starts_with(target) {
        return Err(ApiError::invalid(
            "staging directory cannot be inside the installed app",
        ));
    }
    let metadata = fs::symlink_metadata(staging).map_err(ApiError::io)?;
    if !staging.is_absolute()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::getuid() }
        || metadata.mode() & 0o022 != 0
    {
        return Err(ApiError::invalid(
            "Explicit staging directory must exist, be absolute, user-owned and not group/world writable",
        ));
    }
    let checked = check(target, true)?;
    let update = checked["updates"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["downloadable"] == true))
        .ok_or_else(|| {
            ApiError::unsupported("No compatible downloadable update in supported Sparkle feed")
        })?;
    let url = update["download"]["url"]
        .as_str()
        .ok_or_else(|| ApiError::invalid("download URL missing"))?;
    let expected_size = update["download"]["length"]
        .as_u64()
        .ok_or_else(|| ApiError::invalid("download length missing"))?;
    let bytes = fetch(url, expected_size.min(DOWNLOAD_LIMIT))?;
    if bytes.len() as u64 != expected_size {
        return Err(ApiError::invalid("download length differs from appcast"));
    }
    // ZIP signature is checked before any write. DMG, PKG, tar, AAR and delta updates are unsupported.
    if !bytes.starts_with(b"PK\x03\x04") {
        return Err(ApiError::unsupported(
            "Only ZIP app bundles can be staged; DMG, PKG, tar, AAR and delta archives require the app updater",
        ));
    }
    let directory = staging.join(macctl_core::new_id("macctl-update"));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .map_err(ApiError::io)?;
    let result = (|| {
        let archive_path = directory.join("download.zip");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&archive_path)
            .map_err(ApiError::io)?;
        file.write_all(&bytes).map_err(ApiError::io)?;
        file.sync_all().map_err(ApiError::io)?;
        super::quarantine_download(&archive_path)?;
        let source = archive::extract(&bytes, &directory)?;
        super::quarantine_download(&source)?;
        let staged = installed(&source)?;
        if staged["CFBundleVersion"] != update["build"]
            || (!update["version"].as_str().unwrap_or("").is_empty()
                && staged["CFBundleShortVersionString"] != update["version"])
        {
            return Err(ApiError::invalid(
                "staged bundle version does not match selected appcast release",
            ));
        }
        let current = installed(target)?;
        if version_cmp(
            update["build"].as_str().unwrap_or(""),
            current["CFBundleVersion"].as_str().unwrap_or(""),
        ) != Some(Ordering::Greater)
        {
            return Err(ApiError::new(
                "PLAN_STALE",
                "Installed app build changed during staging",
                5,
            ));
        }
        let verified = super::prepare(target, &source)?;
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        Ok(
            json!({"status":"staged_verified","network":true,"installed":false,"target":macctl_core::PathValue::from_path(target),"source":macctl_core::PathValue::from_path(&source),"staging_directory":macctl_core::PathValue::from_path(&directory),"archive_sha256":digest,"archive_bytes":bytes.len(),"release":update,"verification":{"bundle_id":verified["bundle_id"],"old_version":verified["old_version"],"new_version":verified["new_version"],"signer":verified["signer"],"archive_signature_verified":false,"quarantine":"persisted_on_archive_and_bundle_root_and_frozen_in_update_manifest","gatekeeper_assessment":"required_on_normal_OS_launch","archive_checks":"bounded_ZIP_headers_paths_types_sizes_CRC32"},"next_action":{"kind":"apps.update","target":target.to_str(),"options":{"source":source.to_str()}},"requires_frozen_plan":true}),
        )
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&directory);
    }
    result
}
