use crate::*;
use macctl_core::PathValue;
use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat, fstat, openat, statat};
use std::{
    collections::HashSet,
    ffi::{CStr, OsStr},
    os::unix::ffi::OsStrExt,
    path::{Component, Path},
    time::{Duration, Instant},
};

#[derive(Default, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ScanMode {
    #[default]
    Bounded,
    Full,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Options {
    path: PathBuf,
    /// A full scan walks all accessible entries. A bounded scan is a preview.
    #[serde(default)]
    mode: ScanMode,
    max_entries: Option<usize>,
    budget_ms: Option<u64>,
    /// Limits returned immediate children only. Omitted sizes are included in totals.
    #[serde(default = "limit")]
    limit: usize,
}
#[derive(Default)]
struct Item {
    path: PathBuf,
    name: String,
    kind: &'static str,
    logical: u64,
    allocated: u64,
    files: u64,
    incomplete: bool,
}
#[derive(Default)]
struct Scan {
    visited: usize,
    symlinks: u64,
    mounts: u64,
    hardlinks: u64,
    linked_files: HashSet<(u64, u64)>,
    directories: HashSet<(u64, u64)>,
    errors: Vec<Value>,
    error_count: usize,
    stop: Option<&'static str>,
    entry_limit: Option<usize>,
    deadline: Option<Instant>,
}
impl Scan {
    fn issue(&mut self, path: &Path, message: impl std::fmt::Display) {
        self.error_count += 1;
        if self.errors.len() < 256 {
            self.errors
                .push(json!({"path":PathValue::from_path(path),"error":message.to_string()}));
        }
    }
    fn may_visit(&mut self, cancel: &dyn Fn(usize) -> bool) -> Result<bool> {
        if self.visited.is_multiple_of(256) && cancel(self.visited) {
            return Err(ApiError::new(
                "CANCELLED",
                "Folder measurement stopped",
                130,
            ));
        }
        if self.entry_limit.is_some_and(|n| self.visited >= n) {
            self.stop = Some("entry_limit");
        }
        if self.deadline.is_some_and(|t| Instant::now() >= t) {
            self.stop = Some("time_limit");
        }
        Ok(self.stop.is_none())
    }
    fn count(&mut self, meta: &Stat, item: &mut Item, device: u64) -> &'static str {
        let kind = FileType::from_raw_mode(meta.st_mode);
        if kind == FileType::Symlink {
            self.symlinks += 1;
            return "excluded";
        }
        if meta.st_dev as u64 != device {
            self.mounts += 1;
            return "mount";
        }
        if kind == FileType::Directory {
            if !self.directories.insert((device, meta.st_ino)) {
                self.hardlinks += 1;
                return "excluded";
            }
            return "directory";
        }
        if kind != FileType::RegularFile {
            return "excluded";
        }
        if meta.st_nlink > 1 && !self.linked_files.insert((device, meta.st_ino)) {
            self.hardlinks += 1;
        } else {
            item.logical += meta.st_size.max(0) as u64;
            item.allocated += (meta.st_blocks.max(0) as u64).saturating_mul(512);
            item.files += 1;
        }
        "file"
    }
}
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
fn root_dir(path: &Path) -> Result<Dir> {
    if !path.is_absolute() {
        return Err(ApiError::invalid("storage.tree requires an absolute path"));
    }
    let open_error = |e: rustix::io::Errno| ApiError::io(e.into());
    let mut fd = openat(CWD, "/", DIR_FLAGS, Mode::empty()).map_err(open_error)?;
    for part in path.components() {
        match part {
            Component::Normal(name) => {
                fd = openat(&fd, name, DIR_FLAGS, Mode::empty()).map_err(open_error)?
            }
            Component::RootDir | Component::CurDir => (),
            _ => return Err(ApiError::invalid("Parent traversal is not supported")),
        }
    }
    Dir::new(fd).map_err(open_error)
}
fn child_dir(parent: &Dir, name: &OsStr, meta: &Stat) -> std::io::Result<Dir> {
    let fd = openat(parent.fd()?, name, DIR_FLAGS, Mode::empty())?;
    let opened = fstat(&fd)?;
    if (opened.st_dev, opened.st_ino) != (meta.st_dev, meta.st_ino) {
        return Err(std::io::Error::other(
            "Directory changed during measurement",
        ));
    }
    Ok(Dir::new(fd)?)
}
fn dot(name: &CStr) -> bool {
    matches!(name.to_bytes(), b"." | b"..")
}

/// Stream one directory at a time, keeping descriptors for the current ancestry only.
fn descendants(
    dir: Dir,
    item: &mut Item,
    scan: &mut Scan,
    device: u64,
    cancel: &dyn Fn(usize) -> bool,
) -> Result<()> {
    let mut dirs = vec![(dir, item.path.clone())];
    while let Some((parent, path)) = dirs.last_mut() {
        let Some(entry) = parent.next() else {
            dirs.pop();
            continue;
        };
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                scan.issue(path, e);
                item.incomplete = true;
                continue;
            }
        };
        if dot(entry.file_name()) {
            continue;
        }
        if !scan.may_visit(cancel)? {
            item.incomplete = true;
            break;
        }
        scan.visited += 1;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        match parent
            .fd()
            .and_then(|fd| statat(fd, name, AtFlags::SYMLINK_NOFOLLOW))
        {
            Ok(meta) if scan.count(&meta, item, device) == "directory" => {
                let child_path = path.join(name);
                match child_dir(parent, name, &meta) {
                    Ok(dir) => dirs.push((dir, child_path)),
                    Err(e) => {
                        scan.issue(&child_path, e);
                        item.incomplete = true;
                    }
                }
            }
            Ok(_) => (),
            Err(e) => {
                scan.issue(&path.join(name), e);
                item.incomplete = true;
            }
        }
    }
    Ok(())
}

pub(crate) fn inspect(params: Value, cancel: &dyn Fn(usize) -> bool) -> Result<Value> {
    let o: Options = macctl_core::decode(params)?;
    let full = o.mode == ScanMode::Full;
    if full && (o.max_entries.is_some() || o.budget_ms.is_some()) {
        return Err(ApiError::invalid(
            "Full mode does not accept preview limits",
        ));
    }
    let max = o.max_entries.unwrap_or_else(entries);
    let ms = o.budget_ms.unwrap_or(10_000);
    if !(1..=1_000_000).contains(&max)
        || !(1..=60_000).contains(&ms)
        || !(1..=1000).contains(&o.limit)
    {
        return Err(ApiError::invalid(
            "max_entries 1..1000000, budget_ms 1..60000, limit 1..1000",
        ));
    }
    let mut root = root_dir(&o.path)?;
    let root_meta = fstat(root.fd().map_err(|e| ApiError::io(e.into()))?)
        .map_err(|e| ApiError::io(e.into()))?;
    let device = root_meta.st_dev as u64;
    let mut scan = Scan {
        directories: HashSet::from([(device, root_meta.st_ino)]),
        entry_limit: (!full).then_some(max),
        deadline: (!full).then(|| Instant::now() + Duration::from_millis(ms)),
        ..Scan::default()
    };
    let mut items = Vec::new();
    let mut folders = Vec::new();
    while let Some(entry) = root.next() {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                scan.issue(&o.path, e);
                continue;
            }
        };
        if dot(entry.file_name()) {
            continue;
        }
        if !scan.may_visit(cancel)? {
            break;
        }
        scan.visited += 1;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        let mut item = Item {
            path: o.path.join(name),
            name: name.to_string_lossy().into_owned(),
            kind: "unknown",
            ..Item::default()
        };
        match root
            .fd()
            .and_then(|fd| statat(fd, name, AtFlags::SYMLINK_NOFOLLOW))
        {
            Ok(meta) => {
                item.kind = scan.count(&meta, &mut item, device);
                if item.kind == "directory" {
                    folders.push((items.len(), meta));
                }
            }
            Err(e) => {
                item.incomplete = true;
                scan.issue(&item.path, e);
            }
        }
        items.push(item);
    }
    folders.sort_by(|(a, _), (b, _)| items[*a].path.cmp(&items[*b].path));
    for (index, meta) in folders {
        let item = &mut items[index];
        if scan.stop.is_some() {
            item.incomplete = true;
            continue;
        }
        match child_dir(
            &root,
            item.path.file_name().expect("directory entry has a name"),
            &meta,
        ) {
            Ok(dir) => descendants(dir, item, &mut scan, device, cancel)?,
            Err(e) => {
                scan.issue(&item.path, e);
                item.incomplete = true;
            }
        }
    }
    items.sort_by(|a, b| b.allocated.cmp(&a.allocated).then(a.path.cmp(&b.path)));
    let allocated: u64 = items.iter().map(|i| i.allocated).sum();
    let logical: u64 = items.iter().map(|i| i.logical).sum();
    let total = items.len();
    let omitted: u64 = items.iter().skip(o.limit).map(|i| i.allocated).sum();
    items.truncate(o.limit);
    let rows:Vec<_>=items.iter().map(|i| json!({"path":PathValue::from_path(&i.path), "name":i.name, "kind":i.kind,
        "coverage":if i.incomplete {"partial"} else {"complete"}, "logical_bytes":i.logical, "allocated_bytes":i.allocated, "file_count":i.files})).collect();
    Ok(
        json!({"path":PathValue::from_path(&o.path), "mode":if full {"full"} else {"bounded"},
        "traversal_finished":scan.stop.is_none(), "stop_reason":scan.stop,
        "coverage":if scan.stop.is_some() || scan.error_count>0 {"partial"} else {"complete"},
        "allocated_bytes":allocated,"logical_bytes":logical,"visited_entries":scan.visited,"error_count":scan.error_count,"errors":scan.errors,
        "excluded_symlinks":scan.symlinks,"excluded_mounts":scan.mounts,"deduplicated_hardlinks":scan.hardlinks,
        "total_children":total,"omitted_children":total-items.len(),"omitted_allocated_bytes":omitted,"items":rows,
        "size_semantics":"Regular file allocation (512-byte blocks), hard links counted once. APFS clones, compression and cloud placeholders can differ from logical or reclaimable space."}),
    )
}
