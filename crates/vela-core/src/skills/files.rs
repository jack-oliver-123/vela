use crate::workspace::{linked, safe_path};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirEntry, File, Metadata},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

pub(super) const SKILL_FILE: &str = "SKILL.md";
pub(super) const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub(super) const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const MAX_FILE_COUNT: usize = 64;
/// Hard cap on directory entries visited while enumerating one skill's
/// resource trees, counted across all resource dirs and nesting levels.
/// Enumeration stops as soon as the cap is exceeded instead of collecting
/// and sorting an unbounded directory listing first (issue #254). The cap
/// is well above MAX_FILE_COUNT so legitimate empty subdirectories and
/// intermediate dirs never trip it before the file budget does.
pub(super) const MAX_ENUMERATED_ENTRIES: usize = 512;
const MAX_RELATIVE_DEPTH: usize = 8;
const RESOURCE_DIRS: [&str; 3] = ["scripts", "references", "assets"];

fn component(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value != "."
            && value != ".."
            && !value.contains(['/', '\\', ':', '\0'])
            && !value.ends_with(['.', ' '])
            && !value.chars().any(|c| c.is_control())
            && !matches!(value.to_ascii_lowercase().as_str(), ".git" | ".ssh")
            && !matches!(
                value
                    .split('.')
                    .next()
                    .unwrap_or(value)
                    .to_ascii_uppercase()
                    .as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            ),
        "技能文件路径无效：{value}"
    );
    Ok(())
}

pub(super) fn directory(home: &Path, name: &str) -> Result<PathBuf> {
    ensure!(super::valid_name(name), "技能名称无效");
    let root = safe_path(home, &format!("skills/{name}"))?;
    let meta = root.symlink_metadata().context("技能不存在或无法读取")?;
    ensure!(meta.is_dir() && !linked(&meta), "技能必须是普通目录");
    Ok(root)
}

fn entry(root: &Path, relative: &str) -> Result<(PathBuf, Metadata)> {
    ensure!(
        !relative.starts_with('/') && !relative.starts_with('\\') && !relative.contains('\\'),
        "技能文件路径必须为相对路径：{relative}"
    );
    let mut depth = 0usize;
    for part in relative.split('/') {
        component(part)?;
        depth += 1;
        ensure!(
            depth <= MAX_RELATIVE_DEPTH,
            "技能文件路径层级超过 {MAX_RELATIVE_DEPTH} 层：{relative}"
        );
    }
    let path = safe_path(root, relative)?;
    let meta = path
        .symlink_metadata()
        .with_context(|| format!("技能文件不存在：{relative}"))?;
    ensure!(!linked(&meta), "技能路径不允许使用链接：{relative}");
    Ok((path, meta))
}

pub(super) fn file_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let (path, meta) = entry(root, relative)?;
    ensure!(meta.is_file(), "技能路径必须指向普通文件：{relative}");
    Ok(path)
}

pub(crate) fn safe_file(root: &Path, relative: &str) -> Result<PathBuf> {
    file_path(root, relative)
}

/// Read one directory with a shared entry budget: counting happens while
/// iterating, so an oversized directory errors out after at most
/// MAX_ENUMERATED_ENTRIES + 1 entries instead of being collected and
/// sorted in full first (issue #254).
fn read_dir_bounded(
    path: &Path,
    relative: &str,
    seen: &mut usize,
) -> Result<Vec<DirEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        *seen += 1;
        ensure!(
            *seen <= MAX_ENUMERATED_ENTRIES,
            "技能资源目录条目超过 {MAX_ENUMERATED_ENTRIES} 个：{relative}"
        );
        entries.push(entry?);
    }
    entries.sort_by_key(|entry| entry.file_name());
    Ok(entries)
}

/// Enumerate authorized paths without opening any file contents.
pub(super) fn list_files(root: &Path) -> Result<BTreeSet<String>> {
    let meta = root.symlink_metadata()?;
    ensure!(meta.is_dir() && !linked(&meta), "技能根目录必须是普通目录");
    let mut files = BTreeSet::from([SKILL_FILE.to_owned()]);
    let (_, meta) = entry(root, SKILL_FILE)?;
    ensure!(meta.is_file(), "技能缺少 SKILL.md");
    let mut total = file_budget(0, 0, &meta, SKILL_FILE)?;
    let mut seen = 0usize;
    for name in RESOURCE_DIRS {
        let path = safe_path(root, name)?;
        match path.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_dir() && !linked(&meta),
                "技能资源必须是普通目录：{name}"
            ),
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(err).context("无法读取技能资源目录"),
        }
        list_collect(root, name, &mut files, &mut total, &mut seen)?;
    }
    Ok(files)
}

fn list_collect(
    root: &Path,
    relative: &str,
    files: &mut BTreeSet<String>,
    total: &mut u64,
    seen: &mut usize,
) -> Result<()> {
    let (path, _) = entry(root, relative)?;
    let entries = read_dir_bounded(&path, relative, seen)?;
    for entry in entries {
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("技能资源文件名必须是有效 UTF-8"))?;
        let next = format!("{relative}/{name}");
        let (_, meta) = self::entry(root, &next)?;
        if meta.is_dir() {
            list_collect(root, &next, files, total, seen)?;
        } else {
            ensure!(meta.is_file(), "技能资源只能包含普通文件：{next}");
            *total = file_budget(files.len(), *total, &meta, &next)?;
            files.insert(next);
        }
    }
    Ok(())
}

pub(super) fn manifest_files(root: &Path) -> Result<BTreeMap<String, String>> {
    let meta = root.symlink_metadata()?;
    ensure!(meta.is_dir() && !linked(&meta), "技能根目录必须是普通目录");
    let (path, meta) = entry(root, SKILL_FILE)?;
    ensure!(meta.is_file(), "技能缺少 SKILL.md");
    let mut total = file_budget(0, 0, &meta, SKILL_FILE)?;
    let mut files = BTreeMap::from([(SKILL_FILE.into(), file_digest(&path)?)]);
    let mut seen = 0usize;
    for name in RESOURCE_DIRS {
        let path = safe_path(root, name)?;
        match path.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_dir() && !linked(&meta),
                "技能资源必须是普通目录：{name}"
            ),
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(err).context("无法读取技能资源目录"),
        }
        collect(root, name, &mut files, &mut total, &mut seen)?;
    }
    Ok(files)
}

fn collect(
    root: &Path,
    relative: &str,
    files: &mut BTreeMap<String, String>,
    total: &mut u64,
    seen: &mut usize,
) -> Result<()> {
    let (path, _) = entry(root, relative)?;
    let entries = read_dir_bounded(&path, relative, seen)?;
    for entry in entries {
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("技能资源文件名必须是有效 UTF-8"))?;
        let next = format!("{relative}/{name}");
        let (path, meta) = self::entry(root, &next)?;
        if meta.is_dir() {
            collect(root, &next, files, total, seen)?;
        } else {
            ensure!(meta.is_file(), "技能资源只能包含普通文件：{next}");
            *total = file_budget(files.len(), *total, &meta, &next)?;
            files.insert(next, file_digest(&path)?);
        }
    }
    Ok(())
}

fn file_budget(count: usize, total: u64, meta: &Metadata, relative: &str) -> Result<u64> {
    let bytes = meta.len();
    ensure!(
        bytes <= MAX_FILE_BYTES,
        "技能文件超过 {} MiB：{relative}（{bytes} 字节）",
        MAX_FILE_BYTES / (1024 * 1024)
    );
    ensure!(
        count < MAX_FILE_COUNT,
        "技能文件数量超过 {MAX_FILE_COUNT} 个：{relative}"
    );
    let total = total
        .checked_add(bytes)
        .context("技能文件总大小超出可表示范围")?;
    ensure!(
        total <= MAX_TOTAL_BYTES,
        "技能文件总大小超过 {} MiB（{total} 字节）：{relative}",
        MAX_TOTAL_BYTES / (1024 * 1024)
    );
    Ok(total)
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn file_digest(path: &Path) -> Result<String> {
    let meta = path.metadata()?;
    ensure!(
        meta.len() <= MAX_FILE_BYTES,
        "技能文件超过 {} MiB：{}",
        MAX_FILE_BYTES / (1024 * 1024),
        path.display()
    );
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 16 * 1024];
    let mut read = 0u64;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        read = read
            .checked_add(count as u64)
            .context("技能文件总大小超出可表示范围")?;
        ensure!(
            read <= MAX_FILE_BYTES,
            "技能文件超过 {} MiB：{}",
            MAX_FILE_BYTES / (1024 * 1024),
            path.display()
        );
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
