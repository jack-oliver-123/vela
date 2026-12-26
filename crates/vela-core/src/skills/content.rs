use super::{
    catalog::read_header,
    files::{safe_file, sha256, MAX_FILE_BYTES, SKILL_FILE},
};
use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read};

const CONTENT_LIMIT: usize = 64 * 1024;

enum Resource {
    Text(String),
    Binary { bytes: u64 },
}

fn changed(relative: &str) -> anyhow::Error {
    anyhow::anyhow!("技能授权已失效：{relative} 已变化，请重新信任")
}

// Read the file once and verify the digest of the exact bytes being
// returned. skill_access already verified the whole manifest, but that
// check and this read are separate opens: without re-verifying here, a
// file swapped in between would be served without re-trust (TOCTOU).
fn read_body(root: &std::path::Path, expected_digest: &str) -> Result<String> {
    let path = safe_file(root, SKILL_FILE)?;
    let file = File::open(&path)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "技能文件超过 {} MiB：{SKILL_FILE}",
        MAX_FILE_BYTES / (1024 * 1024)
    );
    ensure!(sha256(&bytes) == expected_digest, "{}", changed(SKILL_FILE));
    let header_len = read_header(&bytes[..])?.len();
    let body = bytes.get(header_len..).context("技能正文格式无效")?;
    ensure!(
        body.len() <= CONTENT_LIMIT,
        "技能正文超过 64 KiB：{SKILL_FILE}"
    );
    ensure!(!body.is_empty(), "技能正文为空：{SKILL_FILE}");
    let text = std::str::from_utf8(body)
        .map_err(|_| anyhow::anyhow!("技能正文不是有效 UTF-8"))?
        .to_owned();
    ensure!(!text.trim().is_empty(), "技能正文为空：{SKILL_FILE}");
    Ok(text)
}

// Validate text incrementally so a large binary resource does not allocate
// its contents merely to report its metadata. The digest is computed over
// the same single pass and must match the trusted manifest before anything
// (text or binary metadata) is returned; see read_body.
fn read_resource(
    root: &std::path::Path,
    relative: &str,
    expected_digest: &str,
) -> Result<Resource> {
    let path = safe_file(root, relative)?;
    let total = path.metadata()?.len();
    ensure!(
        total <= MAX_FILE_BYTES,
        "技能资源超过 {} MiB：{relative}",
        MAX_FILE_BYTES / (1024 * 1024)
    );
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut read_total = 0u64;
    let mut binary = false;
    let mut buffer = vec![0u8; 16 * 1024];
    let mut pending = [0u8; 4];
    let mut pending_len = 0usize;
    let mut text = (total <= CONTENT_LIMIT as u64).then(|| Vec::with_capacity(total as usize));
    loop {
        let count = file.read(&mut buffer[pending_len..])?;
        if count == 0 {
            break;
        }
        // Only the newly read bytes join the digest; the pending prefix was
        // already hashed when it was first read.
        hash.update(&buffer[pending_len..pending_len + count]);
        read_total += count as u64;
        ensure!(
            read_total <= MAX_FILE_BYTES,
            "技能资源超过 {} MiB：{relative}",
            MAX_FILE_BYTES / (1024 * 1024)
        );
        if binary {
            continue;
        }
        let length = pending_len + count;
        if buffer[..length].contains(&0) {
            binary = true;
            text = None;
            pending_len = 0;
            continue;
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
            Err(_) => {
                binary = true;
                text = None;
                pending_len = 0;
            }
        }
    }
    ensure!(
        format!("{:x}", hash.finalize()) == expected_digest,
        "{}",
        changed(relative)
    );
    if binary || pending_len > 0 {
        return Ok(Resource::Binary { bytes: read_total });
    }
    match text {
        Some(bytes) if bytes.len() <= CONTENT_LIMIT => {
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
            let expected = manifest
                .files
                .get(SKILL_FILE)
                .context("技能授权已失效：授权清单缺少 SKILL.md，请重新信任")?;
            return Ok(json!({"text": read_body(&root, &expected.digest)?}));
        };
        ensure!(
            !relative.is_empty()
                && relative != SKILL_FILE
                && !relative.contains('\\')
                && manifest.files.contains_key(relative),
            "资源不在技能授权清单内：{relative}"
        );
        let expected = &manifest.files[relative];
        match read_resource(&root, relative, &expected.digest)? {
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

#[cfg(test)]
mod tests {
    use super::{read_body, read_resource, Resource};
    use crate::skills::files::sha256;
    use std::fs;

    // Regression for #252: content swapped after manifest verification must
    // not be served; the bytes returned are the bytes whose digest matched.
    #[test]
    fn body_swapped_after_verification_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let trusted = "---\nname: review\ndescription: 审查\n---\nTRUSTED_BODY\n";
        fs::write(dir.path().join("SKILL.md"), trusted).unwrap();
        let digest = sha256(trusted.as_bytes());
        assert_eq!(read_body(dir.path(), &digest).unwrap(), "TRUSTED_BODY\n");

        let swapped = "---\nname: review\ndescription: 审查\n---\nSWAPPED_BODY\n";
        fs::write(dir.path().join("SKILL.md"), swapped).unwrap();
        let error = read_body(dir.path(), &digest).unwrap_err();
        assert!(error.to_string().contains("重新信任"), "{error}");
    }

    #[test]
    fn resource_swapped_after_verification_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let references = dir.path().join("references");
        fs::create_dir_all(&references).unwrap();
        fs::write(references.join("note.txt"), "trusted note\n").unwrap();
        let digest = sha256(b"trusted note\n");
        match read_resource(dir.path(), "references/note.txt", &digest).unwrap() {
            Resource::Text(text) => assert_eq!(text, "trusted note\n"),
            Resource::Binary { .. } => panic!("expected text resource"),
        }

        fs::write(references.join("note.txt"), "swapped note\n").unwrap();
        let error = read_resource(dir.path(), "references/note.txt", &digest)
            .err()
            .expect("swapped text resource must be rejected");
        assert!(error.to_string().contains("重新信任"), "{error}");

        // Binary metadata is only reported for the verified bytes too.
        fs::write(references.join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
        let blob_digest = sha256(&[0u8, 1, 2, 3]);
        match read_resource(dir.path(), "references/blob.bin", &blob_digest).unwrap() {
            Resource::Binary { bytes } => assert_eq!(bytes, 4),
            Resource::Text(_) => panic!("expected binary resource"),
        }
        fs::write(references.join("blob.bin"), [0u8, 9, 9, 9, 9]).unwrap();
        assert!(read_resource(dir.path(), "references/blob.bin", &blob_digest).is_err());
    }
}
