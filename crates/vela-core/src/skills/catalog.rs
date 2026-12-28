use super::files::{directory, sha256, SKILL_FILE};
use crate::workspace::{linked, safe_path};
use anyhow::{ensure, Context, Result};
use serde_yaml::Value;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, ErrorKind},
    path::Path,
};

pub(super) const HEADER_LIMIT: usize = 16 * 1024;
/// Hard cap on entries enumerated under `skills/` per refresh (issue #254).
/// Refresh errors out as soon as the cap is exceeded instead of reading a
/// header for every entry in an unbounded directory.
pub(super) const MAX_CATALOG_ENTRIES: usize = 1024;
pub(super) const UNVERSIONED: &str = "未标版本";

pub(crate) fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

#[derive(Clone, Debug)]
pub(super) struct Header {
    pub description: String,
    pub version: String,
    pub source: String,
    pub disable_model_invocation: bool,
    pub digest: String,
}

// Retain delimiters and line endings in the hash and byte offset. Bound each
// read, including the first line of a malformed file without any newlines.
pub(super) fn read_header(reader: impl BufRead) -> Result<Vec<u8>> {
    let mut reader = reader.take(HEADER_LIMIT as u64 + 1);
    let mut raw = Vec::new();
    loop {
        let start = raw.len();
        ensure!(
            reader.read_until(b'\n', &mut raw)? > 0,
            "SKILL.md 缺少 YAML 头部分隔符"
        );
        ensure!(raw.len() <= HEADER_LIMIT, "技能头部超过 16 KiB");
        let delimiter = matches!(&raw[start..], b"---\n" | b"---\r\n" | b"---");
        if start == 0 {
            ensure!(delimiter, "SKILL.md 必须以 --- 开头");
        } else if delimiter {
            return Ok(raw);
        }
    }
}

fn parse(name: &str, raw: &[u8], digest: String) -> Result<Header> {
    let start = raw
        .iter()
        .position(|b| *b == b'\n')
        .context("技能头部为空")?
        + 1;
    let end = raw[..raw.len() - 1]
        .iter()
        .rposition(|b| *b == b'\n')
        .context("技能头部为空")?
        + 1;
    // Deserialize to a YAML value before projecting fields. Deserializing
    // directly to String would also accept numeric and boolean scalars.
    let yaml: Value = serde_yaml::from_slice(&raw[start..end])
        .map_err(|_| anyhow::anyhow!("技能 YAML 头部解析失败，请检查格式和重复字段"))?;
    let fields = yaml.as_mapping().context("技能头部必须为 YAML 映射")?;
    ensure!(
        fields.keys().all(Value::is_string),
        "技能头部字段名必须为字符串"
    );
    let string = |key: &str| -> Result<Option<&str>> {
        fields
            .get(key)
            .map(|v| v.as_str().with_context(|| format!("{key} 必须为字符串")))
            .transpose()
    };
    ensure!(
        string("name")? == Some(name) && valid_name(name),
        "name 必须与目录同名，限 1–64 个小写字母或数字，可用单个连字符分隔"
    );
    let description = string("description")?.context("缺少 description")?;
    ensure!(
        !description.trim().is_empty() && description.chars().count() <= 1024,
        "description 不能为空或超过 1024 个字符"
    );
    if let Some(value) = string("compatibility")? {
        ensure!(
            (1..=500).contains(&value.chars().count()),
            "compatibility 应为 1–500 个字符"
        );
    }
    for key in ["license", "allowed-tools", "trust"] {
        string(key)?;
    }
    let metadata_version = if let Some(value) = fields.get("metadata") {
        let map = value.as_mapping().context("metadata 必须是字符串映射")?;
        ensure!(
            map.iter().all(|(k, v)| k.is_string() && v.is_string()),
            "metadata 必须是字符串映射"
        );
        map.get("version").and_then(Value::as_str)
    } else {
        None
    };
    let disable_model_invocation = fields
        .get("disable-model-invocation")
        .map(|v| v.as_bool().context("disable-model-invocation 必须为布尔值"))
        .transpose()?
        .unwrap_or(false);
    Ok(Header {
        description: description.into(),
        version: string("version")?
            .or(metadata_version)
            .unwrap_or(UNVERSIONED)
            .into(),
        source: string("source")?.unwrap_or("local").into(),
        disable_model_invocation,
        digest,
    })
}

pub(super) fn header(root: &Path, name: &str, previous: Option<Header>) -> Result<Header> {
    let path = super::safe_file(root, SKILL_FILE)?;
    let raw = read_header(BufReader::new(File::open(path)?))?;
    let digest = sha256(&raw);
    if let Some(old) = previous.filter(|old| old.digest == digest) {
        return Ok(old);
    }
    parse(name, &raw, digest)
}

#[derive(Default)]
pub(crate) struct SkillHeaders(pub(super) BTreeMap<String, Result<Header, String>>);

impl SkillHeaders {
    pub(super) fn refresh(&mut self, home: &Path) -> Result<()> {
        let mut previous = std::mem::take(&mut self.0);
        let root = safe_path(home, "skills")?;
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err).context("无法读取技能目录"),
        };
        let mut seen = 0usize;
        for entry in entries {
            seen += 1;
            ensure!(
                seen <= MAX_CATALOG_ENTRIES,
                "技能目录条目超过 {MAX_CATALOG_ENTRIES} 个，请清理 skills 目录后重试"
            );
            let entry = entry.context("无法枚举技能目录")?;
            let os_name = entry.file_name();
            let name = os_name.to_string_lossy();
            let item = (|| -> Result<Option<Header>> {
                let meta = entry.path().symlink_metadata()?;
                ensure!(!linked(&meta), "技能目录不允许使用链接");
                if !meta.is_dir() {
                    return Ok(None);
                }
                let name = os_name.to_str().context("技能目录名必须是 UTF-8")?;
                let root = safe_path(home, &format!("skills/{name}"))?;
                let skill = safe_path(&root, SKILL_FILE)?;
                match skill.symlink_metadata() {
                    Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                    Err(error) => return Err(error.into()),
                    Ok(meta) => ensure!(meta.is_file(), "SKILL.md 必须是普通文件"),
                }
                ensure!(
                    valid_name(name),
                    "技能目录名限 1–64 个小写字母或数字，可用单个连字符分隔"
                );
                let old = previous.remove(name).and_then(Result::ok);
                header(&directory(home, name)?, name, old).map(Some)
            })();
            if let Some(item) = item.transpose() {
                self.0
                    .insert(name.into_owned(), item.map_err(|err| err.to_string()));
            }
        }
        Ok(())
    }
}
