use super::{
    catalog::read_header,
    files::{safe_file, MAX_FILE_BYTES, SKILL_FILE},
};
use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
};

const CONTENT_LIMIT: usize = 64 * 1024;

enum Resource {
    Text(String),
    Binary { bytes: u64 },
}

fn read_body(root: &std::path::Path) -> Result<String> {
    let path = safe_file(root, SKILL_FILE)?;
    let mut file = File::open(&path)?;
    let total = file.metadata()?.len();
    ensure!(
        total <= MAX_FILE_BYTES,
        "技能文件超过 {} MiB：{SKILL_FILE}",
        MAX_FILE_BYTES / (1024 * 1024)
    );
    let header_len = {
        let reader = BufReader::new(&mut file);
        read_header(reader)?.len() as u64
    };
    let body_len = total.checked_sub(header_len).context("技能正文格式无效")?;
    ensure!(
        body_len <= CONTENT_LIMIT as u64,
        "技能正文超过 64 KiB：{SKILL_FILE}"
    );
    ensure!(body_len > 0, "技能正文为空：{SKILL_FILE}");
    file.seek(SeekFrom::Start(header_len))?;
    let mut bytes = Vec::with_capacity(body_len as usize);
    file.read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == body_len, "技能正文在读取期间发生变化");
    let text = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("技能正文不是有效 UTF-8"))?;
    ensure!(!text.trim().is_empty(), "技能正文为空：{SKILL_FILE}");
    Ok(text)
}

// Validate text incrementally so a large binary resource does not allocate its
// contents merely to report its metadata.
fn read_resource(root: &std::path::Path, relative: &str) -> Result<Resource> {
    let path = safe_file(root, relative)?;
    let total = path.metadata()?.len();
    ensure!(
        total <= MAX_FILE_BYTES,
        "技能资源超过 {} MiB：{relative}",
        MAX_FILE_BYTES / (1024 * 1024)
    );
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; 16 * 1024];
    let mut pending = [0u8; 4];
    let mut pending_len = 0usize;
    let mut text = (total <= CONTENT_LIMIT as u64).then(|| Vec::with_capacity(total as usize));
    loop {
        let count = file.read(&mut buffer[pending_len..])?;
        if count == 0 {
            break;
        }
        let length = pending_len + count;
        if buffer[..length].contains(&0) {
            return Ok(Resource::Binary { bytes: total });
        }
        match std::str::from_utf8(&buffer[..length]) {
            Ok(_) => {
                if let Some(text) = text.as_mut() {
                    text.extend_from_slice(&buffer[..length]);
                }
                pending_len = 0;
            }
            Err(error) if error.error_len().is_none() => {
                let valid = error.valid_up_to();
                if let Some(text) = text.as_mut() {
                    text.extend_from_slice(&buffer[..valid]);
                }
                pending_len = length - valid;
                pending[..pending_len].copy_from_slice(&buffer[valid..length]);
                buffer[..pending_len].copy_from_slice(&pending[..pending_len]);
            }
            Err(_) => return Ok(Resource::Binary { bytes: total }),
        }
    }
    if pending_len > 0 {
        return Ok(Resource::Binary { bytes: total });
    }
    match text {
        Some(bytes) => {
            let value = String::from_utf8(bytes)
                .map_err(|_| anyhow::anyhow!("技能资源不是有效 UTF-8：{relative}"))?;
            Ok(Resource::Text(value))
        }
        None => bail!("技能资源超过 64 KiB：{relative}"),
    }
}

impl Core {
    pub(crate) fn check_skill(
        &self,
        task: &str,
        name: &str,
        digest: &str,
        full: bool,
    ) -> Result<()> {
        self.skill_access(task, name, digest, full).map(|_| ())
    }

    pub(crate) fn skill_content(
        &self,
        task: &str,
        name: &str,
        digest: &str,
        path: Option<&str>,
    ) -> Result<Value> {
        let (root, manifest, _) = self.skill_access(task, name, digest, true)?;
        let Some(relative) = path else {
            return Ok(json!({"text": read_body(&root)?}));
        };
        ensure!(
            !relative.is_empty()
                && relative != SKILL_FILE
                && !relative.contains('\\')
                && manifest.files.contains_key(relative),
            "资源不在技能授权清单内：{relative}"
        );
        match read_resource(&root, relative)? {
            Resource::Text(text) => Ok(json!({"text": text})),
            Resource::Binary { bytes } => Ok(json!({
                "path": relative,
                "bytes": bytes,
                "binary": true
            })),
        }
    }
}

pub(crate) fn check_skill(
    core: &Core,
    task: &str,
    name: &str,
    digest: &str,
    full: bool,
) -> Result<()> {
    core.check_skill(task, name, digest, full)
}

pub(crate) fn check_and_read(core: &Core, task: &str, name: &str, digest: &str) -> Result<Value> {
    core.skill_content(task, name, digest, None)
}

#[allow(dead_code)]
pub(crate) fn skill_content(
    core: &Core,
    task: &str,
    name: &str,
    digest: &str,
    path: Option<&str>,
) -> Result<Value> {
    core.skill_content(task, name, digest, path)
}
