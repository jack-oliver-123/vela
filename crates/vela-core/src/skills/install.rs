use super::{file_digest, safe_file, Manifest};
use crate::{
    event_log,
    workspace::{self, linked},
    Core,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::NamedTempFile;

const SKILL_FILE: &str = "SKILL.md";
const UNVERSIONED: &str = "未标版本";

#[cfg(test)]
std::thread_local! {
    static FAIL_AFTER_SUPPORT_FILES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(usize::MAX) };
}

/// The exact preview returned to the user and sent back when confirming an
/// external copy. No absolute source path is included.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillInstallPreview {
    pub name: String,
    pub version: String,
    pub source: String,
    pub digest: String,
    pub files: Vec<String>,
    /// Sum of the planned file sizes, shown before confirming (issue #254).
    #[serde(default)]
    pub total_bytes: u64,
    pub target: String,
    pub destination: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallTarget {
    Agents,
    Claude,
}

impl InstallTarget {
    fn parse(value: &str) -> Result<Self> {
        match value {
            "agents" => Ok(Self::Agents),
            "claude" => Ok(Self::Claude),
            _ => bail!("安装目标无效，仅支持 agents 或 claude"),
        }
    }

    fn directory(self) -> &'static str {
        match self {
            Self::Agents => ".agents/skills",
            Self::Claude => ".claude/skills",
        }
    }

    fn dot_dir(self) -> &'static str {
        match self {
            Self::Agents => ".agents",
            Self::Claude => ".claude",
        }
    }
}

#[derive(Clone, Debug)]
struct InstallEnvironment {
    user_root: PathBuf,
    codex_home: Option<PathBuf>,
}

impl InstallEnvironment {
    fn current() -> Result<Self> {
        let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let raw = std::env::var_os(variable)
            .filter(|value| !value.is_empty())
            .with_context(|| format!("缺少用户目录环境变量 {variable}"))?;
        let user_root = PathBuf::from(raw);
        ensure!(
            user_root.is_absolute(),
            "用户目录不是绝对路径：{}",
            user_root.display()
        );
        let codex_home = std::env::var_os("CODEX_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Ok(Self {
            user_root,
            codex_home,
        })
    }
}

#[derive(Clone, Debug)]
struct ResolvedTarget {
    parents: Vec<PathBuf>,
    destination: PathBuf,
}

#[derive(Clone, Debug)]
struct PlannedFile {
    bytes: u64,
    digest: String,
}

struct SourcePlan {
    target: ResolvedTarget,
    preview: SkillInstallPreview,
    source_root: PathBuf,
    files: BTreeMap<String, PlannedFile>,
}

#[derive(Debug, PartialEq, Eq)]
enum TargetState {
    Fresh,
    Same,
    Conflict,
}

struct CreatedFile {
    path: PathBuf,
    bytes: u64,
    digest: String,
}

#[derive(Default)]
struct InstallTransaction {
    files: Vec<CreatedFile>,
    dirs: Vec<PathBuf>,
}

impl InstallTransaction {
    fn track_existing_file(&mut self, path: &Path) {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        if linked(&meta) || !meta.is_file() {
            return;
        }
        let Ok(digest) = file_digest(path) else {
            return;
        };
        self.files.push(CreatedFile {
            path: path.to_path_buf(),
            bytes: meta.len(),
            digest,
        });
    }

    fn cleanup(&self) -> Vec<PathBuf> {
        let mut leftovers = Vec::new();
        for file in self.files.iter().rev() {
            if self.remove_if_unchanged(file).is_err() {
                leftovers.push(file.path.clone());
            }
        }
        for dir in self.dirs.iter().rev() {
            match fs::symlink_metadata(dir) {
                Ok(meta) => {
                    if linked(&meta) || !meta.is_dir() {
                        leftovers.push(dir.clone());
                        continue;
                    }
                }
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => {
                    leftovers.push(dir.clone());
                    continue;
                }
            }
            match fs::remove_dir(dir) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => leftovers.push(dir.clone()),
            }
        }
        leftovers.sort();
        leftovers.dedup();
        leftovers
    }

    fn remove_if_unchanged(&self, file: &CreatedFile) -> std::result::Result<(), ()> {
        let meta = match fs::symlink_metadata(&file.path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(()),
        };
        if linked(&meta) || !meta.is_file() || meta.len() != file.bytes {
            return Err(());
        }
        match file_digest(&file.path) {
            Ok(digest) if digest == file.digest => {}
            _ => return Err(()),
        }
        fs::remove_file(&file.path).map_err(|_| ())
    }
}

impl Core {
    pub fn preview_skill_install(
        &self,
        task: &str,
        name: &str,
        target: &str,
    ) -> Result<SkillInstallPreview> {
        let environment = InstallEnvironment::current()?;
        preview_skill_install_in(self, task, name, target, &environment)
    }

    pub fn install_skill(&self, task: &str, preview: SkillInstallPreview) -> Result<String> {
        let environment = InstallEnvironment::current()?;
        install_skill_in(self, task, preview, &environment)
    }
}

fn preview_skill_install_in(
    core: &Core,
    task: &str,
    name: &str,
    target: &str,
    environment: &InstallEnvironment,
) -> Result<SkillInstallPreview> {
    let _guard = core.workspace_lock()?;
    Ok(source_plan(core, task, name, target, environment)?.preview)
}

fn install_skill_in(
    core: &Core,
    task: &str,
    preview: SkillInstallPreview,
    environment: &InstallEnvironment,
) -> Result<String> {
    let _guard = core.workspace_lock()?;
    let plan = source_plan(core, task, &preview.name, &preview.target, environment)?;
    ensure!(
        plan.preview == preview,
        "安装预览已过期或源已变化，请重新预览"
    );
    let destination = &plan.target.destination;
    match inspect_target(destination, &plan.files)? {
        TargetState::Same => {
            ensure_installed_record(core, task, &plan.preview)?;
            Ok("alreadyInstalled".into())
        }
        TargetState::Conflict => {
            bail!("目标已存在，未覆盖：{}", destination.display())
        }
        TargetState::Fresh => {
            install_fresh(&plan)?;
            ensure_installed_record(core, task, &plan.preview)?;
            Ok("installed".into())
        }
    }
}

fn source_plan(
    core: &Core,
    task: &str,
    name: &str,
    target: &str,
    environment: &InstallEnvironment,
) -> Result<SourcePlan> {
    validate_skill_name(name)?;
    let resolved = resolve_target(environment, target, name)?;
    check_task_environment(core, task)?;
    let (source_root, skill_preview, manifest) = core.install_source(task, name)?;
    ensure!(skill_preview.name == name, "技能名称与预览不一致");
    let root_meta = fs::symlink_metadata(&source_root).context("技能源目录不存在")?;
    ensure!(
        root_meta.is_dir() && !linked(&root_meta),
        "技能源目录必须是普通目录"
    );
    let manifest_digest = manifest.digest()?;
    ensure!(
        manifest_digest == skill_preview.digest,
        "技能清单摘要不一致，请重新预览"
    );
    ensure!(is_sha256(&manifest_digest), "技能清单摘要无效");
    let files = manifest_plan(&manifest)?;
    if name == "vela" {
        verify_vela(&source_root, &files)?;
    }
    ensure!(
        !paths_overlap(&source_root, &resolved.destination)?,
        "技能源与安装目标路径重叠：{}",
        resolved.destination.display()
    );
    let version = if skill_preview.version.trim().is_empty() {
        UNVERSIONED.to_string()
    } else {
        skill_preview.version
    };
    let source = if skill_preview.source.trim().is_empty() {
        "local".to_string()
    } else {
        skill_preview.source
    };
    let preview = SkillInstallPreview {
        name: name.to_string(),
        version,
        source,
        digest: manifest_digest,
        files: files.keys().cloned().collect(),
        total_bytes: files.values().map(|file| file.bytes).sum(),
        target: target.to_string(),
        destination: resolved.destination.to_string_lossy().into_owned(),
    };
    Ok(SourcePlan {
        target: resolved,
        preview,
        source_root,
        files,
    })
}

fn manifest_plan(manifest: &Manifest) -> Result<BTreeMap<String, PlannedFile>> {
    let mut files = BTreeMap::new();
    for (relative, stamp) in &manifest.files {
        validate_relative_file(relative)?;
        ensure!(is_sha256(&stamp.digest), "技能文件摘要无效：{relative}");
        files.insert(
            relative.clone(),
            PlannedFile {
                bytes: stamp.bytes,
                digest: stamp.digest.clone(),
            },
        );
    }
    ensure!(files.contains_key(SKILL_FILE), "技能缺少 SKILL.md");
    #[cfg(windows)]
    {
        let mut seen = BTreeSet::new();
        for relative in files.keys() {
            ensure!(
                seen.insert(relative.to_ascii_lowercase()),
                "技能文件路径大小写冲突：{relative}"
            );
        }
    }
    Ok(files)
}

fn verify_vela(source_root: &Path, files: &BTreeMap<String, PlannedFile>) -> Result<()> {
    ensure!(
        files.len() == 1 && files.contains_key(SKILL_FILE),
        "vela 内置技能包含附加资源，拒绝冒充内置"
    );
    // Bounded: stop after the second entry instead of collecting the
    // whole directory just to prove it holds only SKILL.md (issue #254).
    let entries = fs::read_dir(source_root)?
        .take(2)
        .collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        entries.len() == 1 && entries[0].file_name().to_str() == Some(SKILL_FILE),
        "vela 内置技能包含附加资源，拒绝冒充内置"
    );
    let path = safe_file(source_root, SKILL_FILE)?;
    let content = fs::read(&path).context("读取 vela 内置技能失败")?;
    ensure!(
        content == crate::mcp_server::skill_text().as_bytes(),
        "vela 内置技能与当前版本不一致，请重新生成后再安装"
    );
    Ok(())
}

fn resolve_target(
    environment: &InstallEnvironment,
    target: &str,
    name: &str,
) -> Result<ResolvedTarget> {
    validate_skill_name(name)?;
    let kind = InstallTarget::parse(target)?;
    if kind == InstallTarget::Claude && is_claude_reserved(name) {
        bail!("Claude 保留名称，拒绝安装：{name}");
    }
    ensure!(
        environment.user_root.is_absolute(),
        "用户目录不是绝对路径：{}",
        environment.user_root.display()
    );
    let user_root = lexical_absolute(&environment.user_root)?;
    validate_user_root(&user_root)?;
    let relative = format!("{}/{name}", kind.directory());
    let destination = workspace::safe_path(&user_root, &relative)?;

    let mut parents = Vec::new();
    let mut current = user_root.clone();
    for part in [kind.dot_dir(), "skills"] {
        current.push(part);
        parents.push(current.clone());
    }
    for dir in &parents {
        match fs::symlink_metadata(dir) {
            Ok(meta) => {
                ensure!(!linked(&meta), "拒绝链接路径：{}", dir.display());
                ensure!(meta.is_dir(), "安装目标路径不是目录：{}", dir.display());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => break,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("无法读取安装目标路径：{}", dir.display()));
            }
        }
    }
    match fs::symlink_metadata(&destination) {
        Ok(meta) => ensure!(!linked(&meta), "拒绝链接路径：{}", destination.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("无法读取安装目标：{}", destination.display()));
        }
    }
    reject_codex_home(&destination, environment.codex_home.as_deref())?;
    Ok(ResolvedTarget {
        parents,
        destination,
    })
}

fn validate_user_root(root: &Path) -> Result<()> {
    ensure!(
        root.is_absolute(),
        "用户目录不是绝对路径：{}",
        root.display()
    );
    let meta = fs::symlink_metadata(root)
        .with_context(|| format!("用户目录不存在：{}", root.display()))?;
    ensure!(meta.is_dir(), "用户目录不是目录：{}", root.display());
    ensure!(!linked(&meta), "拒绝链接的用户目录：{}", root.display());
    Ok(())
}

fn check_task_environment(core: &Core, task: &str) -> Result<()> {
    let current = if cfg!(windows) { "windows" } else { "wsl" };
    let task_info = core.task(task)?;
    let db = core.db()?;
    let env_kind: String = db.query_row(
        "SELECT env_kind FROM repositories WHERE id=?1",
        [&task_info.repo],
        |row| row.get(0),
    )?;
    ensure!(
        env_kind == current,
        "禁止跨环境写入：任务属于 {env_kind} 环境，当前核心为 {current}"
    );
    Ok(())
}

fn reject_codex_home(destination: &Path, codex_home: Option<&Path>) -> Result<()> {
    let Some(codex_home) = codex_home else {
        return Ok(());
    };
    let codex_home = lexical_absolute(codex_home)?;
    ensure!(
        !paths_overlap(destination, &codex_home)?,
        "禁止复制到 CODEX_HOME：{}",
        destination.display()
    );
    Ok(())
}

fn validate_skill_name(name: &str) -> Result<()> {
    ensure!(!name.is_empty() && name.len() <= 64, "技能名称无效");
    ensure!(
        name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        }),
        "技能名称无效"
    );
    validate_component(name, name)
}

fn is_claude_reserved(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "synced" | "anthropic-skills"
    )
}

fn validate_relative_file(relative: &str) -> Result<()> {
    ensure!(!relative.is_empty(), "技能文件路径为空");
    ensure!(
        !relative.starts_with('/') && !relative.starts_with('\\'),
        "技能文件路径必须为相对路径：{relative}"
    );
    ensure!(
        !relative.contains('\\') && !relative.contains('\0'),
        "技能文件路径无效：{relative}"
    );
    ensure!(
        relative.as_bytes().get(1) != Some(&b':'),
        "技能文件路径无效：{relative}"
    );
    for part in relative.split('/') {
        validate_component(part, relative)?;
    }
    Ok(())
}

fn validate_component(value: &str, full: &str) -> Result<()> {
    ensure!(!value.is_empty(), "技能文件路径无效：{full}");
    ensure!(value != "." && value != "..", "技能文件路径越界：{full}");
    ensure!(
        !value.contains(['/', '\\', ':', '\0']),
        "技能文件路径无效：{full}"
    );
    ensure!(!value.ends_with(['.', ' ']), "技能文件路径无效：{full}");
    ensure!(value.is_ascii(), "技能文件路径必须为 ASCII：{full}");
    ensure!(
        !value.bytes().any(|byte| byte.is_ascii_control()),
        "技能文件路径无效：{full}"
    );
    ensure!(
        !matches!(value.to_ascii_lowercase().as_str(), ".git" | ".ssh"),
        "技能文件路径受保护：{full}"
    );
    #[cfg(windows)]
    ensure!(
        !value.contains(['<', '>', '"', '|', '?', '*']),
        "平台无法表示的文件名：{full}"
    );
    ensure!(!is_windows_reserved(value), "平台无法表示的文件名：{full}");
    let units = if cfg!(windows) {
        value.encode_utf16().count()
    } else {
        value.len()
    };
    ensure!(units <= 255, "文件名过长：{full}");
    Ok(())
}

fn is_windows_reserved(value: &str) -> bool {
    matches!(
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
    )
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn lexical_absolute(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

fn comparable_path(path: &Path) -> Result<PathBuf> {
    let mut current = lexical_absolute(path)?;
    let mut tail = Vec::new();
    loop {
        match fs::canonicalize(&current) {
            Ok(mut base) => {
                for part in tail.iter().rev() {
                    base.push(part);
                }
                return Ok(base);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let Some(name) = current.file_name() else {
                    return Ok(current);
                };
                tail.push(name.to_os_string());
                ensure!(current.pop(), "无法解析路径：{}", path.display());
            }
            Err(error) => {
                return Err(error).with_context(|| format!("无法解析路径：{}", path.display()));
            }
        }
    }
}

fn paths_overlap(left: &Path, right: &Path) -> Result<bool> {
    let left = comparable_path(left)?;
    let right = comparable_path(right)?;
    Ok(path_starts_with(&left, &right) || path_starts_with(&right, &left))
}

fn path_starts_with(child: &Path, parent: &Path) -> bool {
    let child: Vec<_> = child.components().collect();
    let parent: Vec<_> = parent.components().collect();
    if parent.len() > child.len() {
        return false;
    }
    parent
        .iter()
        .zip(child.iter())
        .all(|(left, right)| component_eq(left, right))
}

fn component_eq(left: &Component<'_>, right: &Component<'_>) -> bool {
    #[cfg(windows)]
    {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn inspect_target(
    destination: &Path,
    expected: &BTreeMap<String, PlannedFile>,
) -> Result<TargetState> {
    match fs::symlink_metadata(destination) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(TargetState::Fresh),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("无法读取安装目标：{}", destination.display()));
        }
        Ok(meta) => {
            ensure!(!linked(&meta), "拒绝链接路径：{}", destination.display());
            if !meta.is_dir() {
                return Ok(TargetState::Conflict);
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut entries_seen = 0usize;
    let conflict = scan_target(
        destination,
        destination,
        expected,
        &mut seen,
        &mut entries_seen,
    )?;
    if conflict || seen.len() != expected.len() {
        Ok(TargetState::Conflict)
    } else {
        Ok(TargetState::Same)
    }
}

/// Hard cap on entries visited while inspecting an install target
/// (issue #254). The expected plan holds at most 64 files, so anything
/// beyond this is a conflict; scanning stops instead of walking an
/// unbounded target tree.
const MAX_TARGET_ENTRIES: usize = 512;

fn scan_target(
    root: &Path,
    dir: &Path,
    expected: &BTreeMap<String, PlannedFile>,
    seen: &mut BTreeSet<String>,
    entries_seen: &mut usize,
) -> Result<bool> {
    let mut conflict = false;
    for entry in fs::read_dir(dir)? {
        *entries_seen += 1;
        if *entries_seen > MAX_TARGET_ENTRIES {
            return Ok(true);
        }
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        ensure!(!linked(&meta), "拒绝链接路径：{}", path.display());
        let Some(relative) = relative_path(root, &path) else {
            conflict = true;
            continue;
        };
        if meta.is_dir() {
            let prefix = format!("{relative}/");
            if !expected.keys().any(|key| key.starts_with(&prefix)) {
                conflict = true;
            }
            if scan_target(root, &path, expected, seen, entries_seen)? {
                conflict = true;
            }
        } else if meta.is_file() {
            match expected.get(&relative) {
                Some(file) => {
                    if file_digest(&path)? != file.digest {
                        conflict = true;
                    }
                    seen.insert(relative);
                }
                None => conflict = true,
            }
        } else {
            conflict = true;
        }
    }
    Ok(conflict)
}

fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?.to_string()),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn install_fresh(plan: &SourcePlan) -> Result<()> {
    let mut tx = InstallTransaction::default();
    let result = (|| -> Result<()> {
        create_parent_dirs(&plan.target, &mut tx)?;
        match fs::create_dir(&plan.target.destination) {
            Ok(()) => tx.dirs.push(plan.target.destination.clone()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                bail!("目标已存在，未覆盖：{}", plan.target.destination.display())
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("创建安装目录失败：{}", plan.target.destination.display())
                });
            }
        }
        #[cfg(test)]
        let mut copied_support = 0usize;
        for (relative, file) in plan
            .files
            .iter()
            .filter(|(relative, _)| relative.as_str() != SKILL_FILE)
        {
            copy_support_file(
                &plan.source_root,
                &plan.target.destination,
                relative,
                file,
                &mut tx,
            )?;
            #[cfg(test)]
            {
                copied_support += 1;
                if FAIL_AFTER_SUPPORT_FILES.get() == copied_support {
                    bail!("注入失败：支持文件复制后");
                }
            }
        }
        let skill = plan.files.get(SKILL_FILE).context("技能缺少 SKILL.md")?;
        publish_skill_md(&plan.source_root, &plan.target.destination, skill, &mut tx)?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(()),
        Err(error) => Err(cleanup_after_failure(error, &tx)),
    }
}

fn cleanup_after_failure(error: anyhow::Error, tx: &InstallTransaction) -> anyhow::Error {
    let leftovers = tx.cleanup();
    if leftovers.is_empty() {
        error
    } else {
        anyhow!(
            "{error:#}；残留位置：{}",
            leftovers
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join("、")
        )
    }
}

fn create_parent_dirs(target: &ResolvedTarget, tx: &mut InstallTransaction) -> Result<()> {
    for dir in &target.parents {
        match fs::create_dir(dir) {
            Ok(()) => tx.dirs.push(dir.clone()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(dir)?;
                ensure!(!linked(&meta), "拒绝链接路径：{}", dir.display());
                ensure!(meta.is_dir(), "安装目标路径不是目录：{}", dir.display());
            }
            Err(error) => {
                return Err(error).with_context(|| format!("创建安装目录失败：{}", dir.display()));
            }
        }
    }
    Ok(())
}

fn create_subdirs(dest_root: &Path, dir: &Path, tx: &mut InstallTransaction) -> Result<()> {
    let relative = dir.strip_prefix(dest_root).context("安装目标路径越界")?;
    let mut current = dest_root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            bail!("安装目标路径无效");
        };
        current.push(part);
        match fs::create_dir(&current) {
            Ok(()) => tx.dirs.push(current.clone()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&current)?;
                ensure!(!linked(&meta), "拒绝链接路径：{}", current.display());
                ensure!(meta.is_dir(), "目标路径不是目录：{}", current.display());
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("创建安装目录失败：{}", current.display()));
            }
        }
    }
    Ok(())
}

fn target_path(dest_root: &Path, relative: &str) -> Result<PathBuf> {
    validate_relative_file(relative)?;
    workspace::safe_path(dest_root, relative)
        .with_context(|| format!("安装目标路径无效：{relative}"))
}

fn copy_support_file(
    source_root: &Path,
    dest_root: &Path,
    relative: &str,
    expected: &PlannedFile,
    tx: &mut InstallTransaction,
) -> Result<()> {
    let source = safe_file(source_root, relative)?;
    let target = target_path(dest_root, relative)?;
    if let Some(parent) = target.parent() {
        create_subdirs(dest_root, parent, tx)?;
    }
    copy_exclusive(&source, &target, relative, expected, tx)
}

fn copy_exclusive(
    source: &Path,
    target: &Path,
    relative: &str,
    expected: &PlannedFile,
    tx: &mut InstallTransaction,
) -> Result<()> {
    let mut reader = File::open(source).with_context(|| format!("读取技能文件失败：{relative}"))?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)
        .with_context(|| format!("创建安装文件失败：{}", target.display()))?;
    let streamed = write_stream(&mut reader, &mut writer);
    drop(writer);
    let (bytes, digest) = match streamed {
        Ok(value) => value,
        Err(error) => {
            tx.track_existing_file(target);
            return Err(error).with_context(|| format!("复制技能文件失败：{relative}"));
        }
    };
    tx.files.push(CreatedFile {
        path: target.to_path_buf(),
        bytes,
        digest: digest.clone(),
    });
    ensure!(bytes == expected.bytes, "源文件大小已变化：{relative}");
    ensure!(digest == expected.digest, "源文件摘要已变化：{relative}");
    Ok(())
}

fn publish_skill_md(
    source_root: &Path,
    dest_root: &Path,
    expected: &PlannedFile,
    tx: &mut InstallTransaction,
) -> Result<()> {
    let source = safe_file(source_root, SKILL_FILE)?;
    let target = target_path(dest_root, SKILL_FILE)?;
    let mut temp = NamedTempFile::new_in(dest_root).context("创建 SKILL.md 临时文件失败")?;
    let mut reader = File::open(&source).context("读取 SKILL.md 失败")?;
    let (bytes, digest) =
        write_stream(&mut reader, temp.as_file_mut()).context("写入 SKILL.md 临时文件失败")?;
    ensure!(bytes == expected.bytes, "源文件大小已变化：SKILL.md");
    ensure!(digest == expected.digest, "源文件摘要已变化：SKILL.md");
    match temp.persist_noclobber(&target) {
        Ok(file) => {
            drop(file);
            tx.files.push(CreatedFile {
                path: target,
                bytes,
                digest,
            });
            Ok(())
        }
        Err(error) => Err(anyhow::Error::new(error.error)
            .context(format!("发布 SKILL.md 失败：{}", target.display()))),
    }
}

fn write_stream(reader: &mut impl Read, writer: &mut impl Write) -> std::io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let mut offset = 0;
        while offset < count {
            let written = writer.write(&buffer[offset..count])?;
            if written == 0 {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "写入安装文件无进展",
                ));
            }
            hasher.update(&buffer[offset..offset + written]);
            total += written as u64;
            offset += written;
        }
    }
    writer.flush()?;
    Ok((total, format!("{:x}", hasher.finalize())))
}

fn installed_recorded(core: &Core, task: &str, preview: &SkillInstallPreview) -> Result<bool> {
    let db = core.db()?;
    event_log::skill_install_recorded(
        &db,
        task,
        &preview.name,
        &preview.version,
        &preview.source,
        &preview.digest,
        &preview.target,
    )
}

fn ensure_installed_record(core: &Core, task: &str, preview: &SkillInstallPreview) -> Result<()> {
    if installed_recorded(core, task, preview)? {
        return Ok(());
    }
    let result = core.event(
        task,
        "skill.installed",
        serde_json::json!({
            "name": preview.name,
            "version": preview.version,
            "source": preview.source,
            "digest": preview.digest,
            "target": preview.target,
        }),
    );
    if let Err(error) = result {
        bail!("目标文件已存在但安装记录失败：{error:#}；请重试相同内容以补记");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
