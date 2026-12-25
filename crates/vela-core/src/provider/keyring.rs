use anyhow::{Context, Result};

pub fn credential_target(provider_id: &str) -> Result<String> {
    anyhow::ensure!(
        !provider_id.is_empty()
            && provider_id.len() <= 96
            && provider_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')),
        "提供商 ID 无效"
    );
    let channel = if crate::IS_PREVIEW {
        "dev.vela.desktop.preview"
    } else {
        "dev.vela.desktop"
    };
    Ok(format!("{channel}/provider/{provider_id}"))
}

pub fn set_api_key(provider_id: &str, key: &str) -> Result<()> {
    let target = credential_target(provider_id)?;
    if key.is_empty() {
        return delete_api_key(provider_id);
    }
    let entry = keyring::Entry::new("Vela", &target).context("系统凭据库不可用")?;
    entry.set_password(key).context("无法写入系统凭据库")
}

pub fn get_api_key(provider_id: &str) -> Result<Option<String>> {
    let target = credential_target(provider_id)?;
    let entry = keyring::Entry::new("Vela", &target).context("系统凭据库不可用")?;
    match entry.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error).context("无法读取系统凭据库"),
    }
}

pub fn delete_api_key(provider_id: &str) -> Result<()> {
    let target = credential_target(provider_id)?;
    let entry = keyring::Entry::new("Vela", &target).context("系统凭据库不可用")?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error).context("无法删除系统凭据库条目"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn missing_credential_reads_as_none() {
        let id = format!("missing-{}", std::process::id());
        assert_eq!(get_api_key(&id).unwrap(), None);
    }

    #[test]
    fn credential_target_is_channel_isolated() {
        let target = credential_target("abc123").unwrap();
        assert!(target.starts_with("dev.vela.desktop"));
        assert!(target.ends_with("/provider/abc123"));
        assert!(credential_target("../escape").is_err());
    }
}
