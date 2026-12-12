use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    net::TcpListener,
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Config {
    worktree: Worktree,
    isolation: Isolation,
    pub verify: BTreeMap<String, Vec<Step>>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Worktree {
    shared_directories: Vec<String>,
    copy_files: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Isolation {
    ports: BTreeMap<String, Port>,
    env: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Port {
    base: u16,
    stride: Option<u16>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub name: String,
    pub run: String,
    pub cwd: Option<String>,
    pub timeout_sec: Option<u64>,
    #[serde(default)]
    pub when: Vec<String>,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub artifacts: Vec<String>,
}

fn merge(base: &mut serde_yaml::Value, next: serde_yaml::Value) {
    match (base, next) {
        (serde_yaml::Value::Mapping(map), serde_yaml::Value::Mapping(extra)) => {
            for (key, value) in extra {
                merge(map.entry(key).or_insert(serde_yaml::Value::Null), value);
            }
        }
        (base, value) => *base = value,
    }
}

pub fn load(root: &Path) -> Result<(Config, String)> {
    let mut hash = Sha256::new();
    let mut raw = serde_yaml::Value::Mapping(Default::default());
    for name in [".vela.yaml", ".vela.local.yaml"] {
        let path = root.join(name);
        if !path.try_exists()? {
            continue;
        }
        ensure!(
            path.symlink_metadata()?.file_attributes() & 0x400 == 0,
            "配置不允许使用链接"
        );
        let bytes = fs::read(path)?;
        hash.update(format!("{}:{name}{}:", name.len(), bytes.len()));
        hash.update(&bytes);
        let value: serde_yaml::Value = serde_yaml::from_slice(&bytes)?;
        if !value.is_null() {
            merge(&mut raw, value);
        }
    }
    let config: Config = serde_yaml::from_value(raw)?;
    for key in config
        .isolation
        .ports
        .keys()
        .chain(config.isolation.env.keys())
    {
        let upper = key.to_ascii_uppercase();
        ensure!(
            !key.is_empty()
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                && !["VELA_", "CLAUDE_", "ANTHROPIC_", "GIT_", "NODE_"]
                    .iter()
                    .any(|prefix| upper.starts_with(prefix))
                && !matches!(
                    upper.as_str(),
                    "PATH" | "PATHEXT" | "COMSPEC" | "SYSTEMROOT" | "WINDIR" | "USERPROFILE"
                ),
            "不安全的环境变量：{key}"
        );
    }
    for path in &config.worktree.shared_directories {
        ensure!(
            !path
                .to_lowercase()
                .split(['/', '\\'])
                .any(|part| matches!(part, "target" | "build" | "dist" | "out" | "bin" | "obj")),
            "禁止共享构建产物：{path}"
        );
    }
    Ok((config, format!("{:x}", hash.finalize())))
}

pub fn safe_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_owned();
    for part in relative.split(['/', '\\']) {
        ensure!(
            !part.is_empty()
                && !part.contains([':', '\0'])
                && !part.ends_with(['.', ' '])
                && !matches!(part.to_ascii_lowercase().as_str(), ".git" | ".ssh"),
            "路径越界或受保护：{relative}"
        );
        path.push(part);
        match path.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.file_attributes() & 0x400 == 0,
                "拒绝链接路径：{relative}"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

pub type Ports = BTreeMap<String, u16>;

impl Config {
    pub fn allocate(&self, slot: u16, mut reserved: Vec<u16>) -> Result<Ports> {
        let mut ports = Ports::new();
        for (name, spec) in &self.isolation.ports {
            let stride = spec.stride.unwrap_or(10);
            ensure!(spec.base > 0 && stride > 0, "无效的端口配置");
            let port = (0..50u16)
                .filter_map(|index| {
                    spec.base
                        .checked_add(slot)?
                        .checked_add(index.checked_mul(stride)?)
                })
                .find(|port| {
                    !reserved.contains(port) && TcpListener::bind(("127.0.0.1", *port)).is_ok()
                })
                .context("没有可用端口")?;
            reserved.push(port);
            ports.insert(name.clone(), port);
        }
        Ok(ports)
    }

    pub fn environment(&self, task: &crate::Task) -> BTreeMap<String, String> {
        let mut values: BTreeMap<_, _> = task
            .ports
            .iter()
            .map(|(name, port)| (name.clone(), port.to_string()))
            .collect();
        values.insert("VELA_TASK_ID".into(), task.id.clone());
        values.insert("VELA_SLOT".into(), task.slot.to_string());
        for (name, template) in &self.isolation.env {
            let mut text = template.clone();
            for (key, value) in &values {
                text = text.replace(&format!("${{{key}}}"), value);
            }
            values.insert(name.clone(), text);
        }
        values
    }

    pub fn prepare(&self, root: &Path, path: &Path) -> Result<()> {
        for name in &self.worktree.copy_files {
            let from = safe_path(root, name)?;
            let to = safe_path(path, name)?;
            if from.try_exists()? && !to.try_exists()? {
                ensure!(from.is_file(), "仅支持复制普通文件");
                fs::create_dir_all(to.parent().context("无效目标目录")?)?;
                fs::copy(from, to)?;
            }
        }
        for name in &self.worktree.shared_directories {
            let from = safe_path(root, name)?;
            let to = safe_path(path, name)?;
            if from.is_dir() && !to.try_exists()? {
                fs::create_dir_all(to.parent().context("无效共享目录")?)?;
                junction::create(from, to)?;
            }
        }
        Ok(())
    }
}

pub fn helper() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("VELA_NATIVE_HELPER") {
        return Ok(path.into());
    }
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("找不到程序目录")?;
    let dir = if cfg!(test) && dir.ends_with("deps") {
        dir.parent().context("找不到测试目录")?
    } else {
        dir
    };
    let path = dir.join("vela-native.exe");
    if path.is_file() {
        return Ok(path);
    }
    if let Some(manifest) = std::env::var_os("CARGO_MANIFEST_DIR") {
        let fallback = PathBuf::from(manifest).join("../../target/debug/vela-native.exe");
        if fallback.is_file() {
            return Ok(fallback);
        }
    }
    bail!("缺少同目录的 vela-native.exe，禁止在没有 Job Object 时运行")
}

pub fn job(cwd: &Path, mode: &str) -> Result<Command> {
    let mut child = Command::new(helper()?);
    child
        .arg(mode)
        .arg(std::process::id().to_string())
        .current_dir(cwd)
        .creation_flags(0x08000000)
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8")
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("FORCE_COLOR", "0");
    Ok(child)
}

fn git_env(path: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    let mut child = job(path, "run")?;
    child
        .args([
            "git",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.quotePath=false",
            "-c",
            "color.ui=false",
            "-c",
            "protocol.ext.allow=never",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(index) = index {
        child
            .env("GIT_INDEX_FILE", index)
            .env("GIT_AUTHOR_NAME", "Vela")
            .env("GIT_AUTHOR_EMAIL", "vela@localhost")
            .env("GIT_COMMITTER_NAME", "Vela")
            .env("GIT_COMMITTER_EMAIL", "vela@localhost");
    }
    let output = child.output()?;
    if !output.status.success() {
        bail!(
            "Git {}：{}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?
        .trim_end_matches(['\n', '\r'])
        .to_string())
}

pub fn git(path: &Path, args: &[&str]) -> Result<String> {
    git_env(path, args, None)
}

fn index_directory(path: &Path) -> Result<tempfile::TempDir> {
    let dir = git(path, &["rev-parse", "--absolute-git-dir"])?;
    Ok(tempfile::Builder::new()
        .prefix("vela-index-")
        .tempdir_in(dir)?)
}

pub fn checkpoint(path: &Path, reference: &str, restore: bool) -> Result<()> {
    ensure!(
        reference.starts_with("refs/vela/checkpoints/"),
        "无效检查点"
    );
    let dir = index_directory(path)?;
    let temp = dir.path().join("index");
    let run = |args: &[&str]| git_env(path, args, Some(&temp));
    run(&["add", "-A"])?;
    if restore {
        run(&["read-tree", "--reset", "-u", reference])?;
    } else {
        let tree = run(&["write-tree"])?;
        let commit = run(&["commit-tree", &tree, "-p", "HEAD", "-m", reference])?;
        run(&["update-ref", reference, &commit])?;
    }
    Ok(())
}

pub fn diff(path: &Path, base: &str) -> Result<String> {
    let dir = index_directory(path)?;
    let temp = dir.path().join("index");
    let run = |args: &[&str]| git_env(path, args, Some(&temp));
    run(&["read-tree", "HEAD"])?;
    run(&["add", "-N", "--all"])?;
    run(&["diff", "--no-ext-diff", "--no-textconv", base, "--"])
}
