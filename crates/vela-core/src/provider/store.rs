use super::{
    keyring,
    model::{
        validate_plain_http_credentials, validate_provider_fields, ModelInfo, ModelSelection,
        Provider, ProviderInput, ProviderSecret, ProviderTestResult,
    },
    presets, transport,
};
use crate::Core;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::{sync::MutexGuard, time::Instant};

fn parse_json_map(raw: &str) -> serde_json::Map<String, Value> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|value| match value {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

fn row_provider(row: &rusqlite::Row<'_>) -> rusqlite::Result<Provider> {
    let models: Vec<ModelInfo> =
        serde_json::from_str(&row.get::<_, String>(11)?).unwrap_or_default();
    Ok(Provider {
        id: row.get(0)?,
        name: row.get(1)?,
        base_url: row.get(2)?,
        wire_api: row.get(3)?,
        preset: row.get(4)?,
        api_key_configured: row.get::<_, i64>(5)? != 0,
        auth_header: row.get(6)?,
        extra_headers: parse_json_map(&row.get::<_, String>(7)?),
        extra_query: parse_json_map(&row.get::<_, String>(8)?),
        extra_body: serde_json::from_str(&row.get::<_, String>(9)?).unwrap_or(Value::Null),
        send_reasoning: row.get::<_, i64>(10)? != 0,
        models,
        status: row.get(12)?,
        reason: row.get(13)?,
    })
}

const PROVIDER_COLUMNS: &str = "id,name,base_url,wire_api,preset,api_key_configured,auth_header,extra_headers_json,extra_query_json,extra_body_json,send_reasoning,models_json,status,reason";

/// 密钥撤销的待清理登记（issue #470）：删除提供商/清空密钥时先在 DB 里
/// 落撤销并登记待清理，再删凭据库条目；凭据库删除失败时登记保留，
/// 之后每次列提供商都会重试清理，也可再次删除/清空手动重试，
/// 不会留下无记录的孤儿条目。存 app_settings，无需改表结构。
const PENDING_KEYRING_DELETIONS_KEY: &str = "pending_provider_keyring_deletions";
/// 推送 WSL 快照失败的待重试标记（issue #470）：置位后每次列提供商
/// 都会重试推送，避免 WSL 缓存长期持有已撤销的旧密钥。
const PROVIDER_SYNC_PENDING_KEY: &str = "provider_sync_pending";

fn pending_keyring_deletions_in(db: &rusqlite::Connection) -> Result<Vec<String>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            [PENDING_KEYRING_DELETIONS_KEY],
            |row| row.get(0),
        )
        .optional()?;
    match raw {
        Some(raw) => {
            Ok(serde_json::from_str(&raw).with_context(|| "待清理凭据登记损坏，无法解析")?)
        }
        None => Ok(Vec::new()),
    }
}

fn write_pending_keyring_deletions_in(db: &rusqlite::Connection, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        db.execute(
            "DELETE FROM app_settings WHERE key=?1",
            [PENDING_KEYRING_DELETIONS_KEY],
        )?;
    } else {
        db.execute(
            "INSERT INTO app_settings(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![PENDING_KEYRING_DELETIONS_KEY, serde_json::to_string(ids)?],
        )?;
    }
    Ok(())
}

fn add_pending_keyring_deletion_in(db: &rusqlite::Connection, id: &str) -> Result<()> {
    let mut ids = pending_keyring_deletions_in(db)?;
    if !ids.iter().any(|pending| pending == id) {
        ids.push(id.to_owned());
        write_pending_keyring_deletions_in(db, &ids)?;
    }
    Ok(())
}

fn remove_pending_keyring_deletion_in(db: &rusqlite::Connection, id: &str) -> Result<()> {
    let mut ids = pending_keyring_deletions_in(db)?;
    let before = ids.len();
    ids.retain(|pending| pending != id);
    if ids.len() != before {
        write_pending_keyring_deletions_in(db, &ids)?;
    }
    Ok(())
}

impl Core {
    fn provider_key_guard(&self) -> Result<MutexGuard<'_, ()>> {
        self.provider_key_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("提供商密钥锁异常"))
    }

    pub fn pending_provider_keyring_deletions(&self) -> Result<Vec<String>> {
        pending_keyring_deletions_in(&*self.db()?)
    }

    fn record_pending_keyring_deletion(&self, id: &str) -> Result<()> {
        add_pending_keyring_deletion_in(&*self.db()?, id)
    }

    fn clear_pending_keyring_deletion(&self, id: &str) -> Result<()> {
        remove_pending_keyring_deletion_in(&*self.db()?, id)
    }

    /// 重试清理全部待清理的凭据库条目（孤儿清理入口，issue #470）。
    /// 已重新配置密钥的提供商视为登记已失效，只摘登记、不删新密钥。
    /// 仍有条目删不掉时返回 Err 并保留其登记，等待下次重试。
    pub fn cleanup_pending_provider_keyring_deletions(&self) -> Result<()> {
        self.cleanup_pending_provider_keyring_deletions_with(keyring::delete_api_key)
    }

    pub(crate) fn cleanup_pending_provider_keyring_deletions_with(
        &self,
        delete_key: impl Fn(&str) -> Result<()>,
    ) -> Result<()> {
        let _guard = self.provider_key_guard()?;
        let pending = self.pending_provider_keyring_deletions()?;
        if pending.is_empty() {
            return Ok(());
        }
        let mut remaining = Vec::new();
        let mut first_error: Option<anyhow::Error> = None;
        for id in &pending {
            let configured: Option<i64> = self
                .db()?
                .query_row(
                    "SELECT api_key_configured FROM providers WHERE id=?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            if configured == Some(1) {
                continue;
            }
            if let Err(error) = delete_key(id) {
                remaining.push(id.clone());
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        write_pending_keyring_deletions_in(&*self.db()?, &remaining)?;
        match first_error {
            Some(error) => Err(error).with_context(|| {
                format!(
                    "仍有 {} 个凭据库条目待清理（{}），已保留登记等待重试",
                    remaining.len(),
                    remaining.join(", ")
                )
            }),
            None => Ok(()),
        }
    }

    pub fn provider_sync_pending(&self) -> Result<bool> {
        let value: Option<String> = self
            .db()?
            .query_row(
                "SELECT value FROM app_settings WHERE key=?1",
                [PROVIDER_SYNC_PENDING_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.as_deref() == Some("1"))
    }

    pub fn set_provider_sync_pending(&self, pending: bool) -> Result<()> {
        let db = self.db()?;
        if pending {
            db.execute(
                "INSERT INTO app_settings(key,value) VALUES(?1,'1')
                 ON CONFLICT(key) DO UPDATE SET value='1'",
                [PROVIDER_SYNC_PENDING_KEY],
            )?;
        } else {
            db.execute(
                "DELETE FROM app_settings WHERE key=?1",
                [PROVIDER_SYNC_PENDING_KEY],
            )?;
        }
        Ok(())
    }

    fn provider_sync_guard(&self) -> Result<MutexGuard<'_, ()>> {
        self.provider_sync_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("提供商推送锁异常"))
    }

    /// 串行化推送提供商快照（issue #470）：读快照、调用推送闭包（RPC）、
    /// 更新待重试标记全程持 `provider_sync_lock`。各桌面命令在
    /// spawn_blocking 里并发、WSL dispatch 回复可乱序时，后到的撤销
    /// 推送必然等旧推送结束后再读新状态覆盖，旧快照不会在撤销之后
    /// 落到 WSL、也不会误清待重试标记。锁内经 `providers()` 会再拿
    /// `provider_key_lock` 做待清理重试；密钥设置/撤销/保存只拿后者、
    /// 不等推送锁（推送在本地操作返回后才发起），无反向加锁顺序。
    pub fn push_providers_to_host(
        &self,
        push: impl FnOnce(Vec<Provider>, Vec<ProviderSecret>, Option<ModelSelection>) -> Result<()>,
    ) -> Result<()> {
        let _guard = self.provider_sync_guard()?;
        self.push_providers_locked(push)
    }

    /// 仅在待重试标记置位时推送（列提供商时借机重试，issue #470）。
    /// 标记检查也在推送锁内：排队期间撤销推送已成功并清标记时，
    /// 本次重试直接跳过，不再用任何快照覆盖。返回是否实际推送。
    pub fn retry_pending_provider_push(
        &self,
        push: impl FnOnce(Vec<Provider>, Vec<ProviderSecret>, Option<ModelSelection>) -> Result<()>,
    ) -> Result<bool> {
        let _guard = self.provider_sync_guard()?;
        if !self.provider_sync_pending()? {
            return Ok(false);
        }
        self.push_providers_locked(push)?;
        Ok(true)
    }

    /// 调用方须已持 `provider_sync_lock`。
    fn push_providers_locked(
        &self,
        push: impl FnOnce(Vec<Provider>, Vec<ProviderSecret>, Option<ModelSelection>) -> Result<()>,
    ) -> Result<()> {
        let result = (|| -> Result<()> {
            let providers = self.providers()?;
            let mut secrets = Vec::with_capacity(providers.len());
            for provider in &providers {
                secrets.push(ProviderSecret {
                    provider_id: provider.id.clone(),
                    api_key: self.provider_api_key(&provider.id)?,
                });
            }
            push(providers, secrets, self.default_model()?)
        })();
        match result {
            Ok(()) => {
                self.set_provider_sync_pending(false)?;
                Ok(())
            }
            Err(error) => {
                // 登记待重试，避免 WSL 缓存长期持有已撤销的旧密钥。
                if let Err(mark_error) = self.set_provider_sync_pending(true) {
                    return Err(error).context(format!(
                        "推送提供商快照失败，且登记待重试也失败：{mark_error:#}"
                    ));
                }
                Err(error).context("推送提供商快照到 WSL 失败，已登记待重试")
            }
        }
    }

    pub fn providers(&self) -> Result<Vec<Provider>> {
        // 机会式重试待清理凭据（issue #470）：失败不阻断列表——首次撤销
        // 时已向用户报错，登记保留，下次列表/推送继续重试。
        let _ = self.cleanup_pending_provider_keyring_deletions();
        let db = self.db()?;
        let mut stmt = db.prepare(&format!(
            "SELECT {PROVIDER_COLUMNS} FROM providers ORDER BY updated_at DESC"
        ))?;
        let rows = stmt.query_map([], row_provider)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn provider(&self, id: &str) -> Result<Provider> {
        let db = self.db()?;
        db.query_row(
            &format!("SELECT {PROVIDER_COLUMNS} FROM providers WHERE id=?1"),
            [id],
            row_provider,
        )
        .with_context(|| format!("提供商不存在：{id}"))
    }

    pub fn save_provider(&self, input: ProviderInput) -> Result<Provider> {
        // 整体纳入密钥锁（issue #470）：写凭据库、落 DB、失败补偿清理
        // 与设置/撤销/待清理重试串行，避免并发清理误删或覆盖登记。
        // 调用方（create_preset_provider、桌面命令）均未持该锁。
        let _guard = self.provider_key_guard()?;
        let (wire, base_url) = validate_provider_fields(
            &input.name,
            &input.base_url,
            &input.wire_api,
            input.auth_header.as_deref(),
            &input.extra_headers,
            &input.extra_query,
            &input.extra_body,
        )?;
        let mut models = input.models;
        for model in &mut models {
            ensure!(!model.id.trim().is_empty(), "模型 ID 不能为空");
            model.id = model.id.trim().to_owned();
        }
        let id = crate::id()[..8].to_owned();
        let send_reasoning =
            input.send_reasoning || super::model::requires_reasoning_echo(&base_url);
        let key = input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        let has_key = key.is_some();
        validate_plain_http_credentials(
            &base_url,
            has_key,
            &input.extra_headers,
            &input.extra_query,
            &input.extra_body,
        )?;
        let now = crate::now();
        if let Some(key) = key {
            keyring::set_api_key(&id, key)?;
        }
        let inserted = self.db()?.execute(
            "INSERT INTO providers(id,name,base_url,wire_api,preset,api_key_configured,auth_header,extra_headers_json,extra_query_json,extra_body_json,send_reasoning,models_json,status,reason,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'untested','',?13)",
            params![
                id,
                input.name.trim(),
                base_url,
                wire.as_str(),
                input.preset,
                has_key as i64,
                input.auth_header,
                serde_json::to_string(&input.extra_headers)?,
                serde_json::to_string(&input.extra_query)?,
                serde_json::to_string(&input.extra_body)?,
                send_reasoning as i64,
                serde_json::to_string(&models)?,
                now
            ],
        );
        if let Err(error) = inserted {
            if has_key && keyring::delete_api_key(&id).is_err() {
                // 清理也失败时登记待清理，避免孤儿条目无记录（issue #470）。
                let _ = self.record_pending_keyring_deletion(&id);
                return Err(error).context(format!(
                    "数据库写入失败，凭据清理也失败，已登记待清理：{id}"
                ));
            }
            return Err(error.into());
        }
        self.auto_set_default_model(&id, models.first().map(|model| model.id.as_str()))?;
        self.changed();
        self.provider(&id)
    }

    pub fn delete_provider(&self, id: &str) -> Result<()> {
        self.delete_provider_with(id, keyring::delete_api_key)
    }

    pub(crate) fn delete_provider_with(
        &self,
        id: &str,
        delete_key: impl Fn(&str) -> Result<()>,
    ) -> Result<()> {
        let _guard = self.provider_key_guard()?;
        let provider = match self.provider(id) {
            Ok(provider) => provider,
            Err(error) => {
                // 提供商已删但凭据待清理时，再次删除即重试清理（issue #470），
                // 不再报「提供商不存在」把孤儿条目堵死。
                if self
                    .pending_provider_keyring_deletions()?
                    .iter()
                    .any(|pending| pending == id)
                {
                    delete_key(id).with_context(|| {
                        format!("提供商已删除，但凭据库条目清理仍失败，已保留待清理登记：{id}")
                    })?;
                    self.clear_pending_keyring_deletion(id)?;
                    self.changed();
                    return Ok(());
                }
                return Err(error);
            }
        };
        let needs_keyring_cleanup = provider.api_key_configured
            || self
                .pending_provider_keyring_deletions()?
                .iter()
                .any(|pending| pending == id);
        {
            let mut db = self.db()?;
            let tx = db.transaction()?;
            tx.execute("DELETE FROM providers WHERE id=?", [id])?;
            tx.execute(
                "UPDATE sessions SET provider_id=NULL, model_id=NULL WHERE provider_id=?",
                [id],
            )?;
            let default: Option<String> = tx
                .query_row(
                    "SELECT value FROM app_settings WHERE key='default_model'",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(raw) = default {
                if let Ok(selection) = serde_json::from_str::<ModelSelection>(&raw) {
                    if selection.provider_id == id {
                        tx.execute("DELETE FROM app_settings WHERE key='default_model'", [])?;
                    }
                }
            }
            // 待清理登记与删除同事务落盘：之后凭据库删除失败也有据可重试。
            // 从未配置密钥且无待清理登记的提供商不触碰凭据库：
            // 无凭据后端时删除也应成功。
            if needs_keyring_cleanup {
                add_pending_keyring_deletion_in(&tx, id)?;
            }
            tx.commit()?;
        }
        if needs_keyring_cleanup {
            if let Err(error) = delete_key(id) {
                self.changed();
                return Err(error).with_context(|| {
                    format!("提供商已删除，但凭据库条目清理失败，已登记待清理并会自动重试：{id}")
                });
            }
            self.clear_pending_keyring_deletion(id)?;
        }
        self.changed();
        Ok(())
    }

    pub fn set_provider_api_key(&self, id: &str, api_key: &str) -> Result<()> {
        self.set_provider_api_key_with(id, api_key, keyring::set_api_key, keyring::delete_api_key)
    }

    pub(crate) fn set_provider_api_key_with(
        &self,
        id: &str,
        api_key: &str,
        set_key: impl Fn(&str, &str) -> Result<()>,
        delete_key: impl Fn(&str) -> Result<()>,
    ) -> Result<()> {
        let _guard = self.provider_key_guard()?;
        let provider = self.provider(id)?;
        let key = api_key.trim();
        // 清空密钥永远允许（存量远程 http + extra 配置也要能先撤下密钥）；
        // 写入新密钥时按完整规则校验，含存量 extra。
        if !key.is_empty() {
            validate_plain_http_credentials(
                &provider.base_url,
                true,
                &provider.extra_headers,
                &provider.extra_query,
                &provider.extra_body,
            )?;
        }
        if key.is_empty() {
            // 清空先在 DB 落撤销并登记待清理（同事务），再删凭据库条目：
            // 凭据库删除失败时宿主与推送快照都已是无密钥状态，
            // 登记保留供自动/手动重试，不会继续用旧密钥（issue #470）。
            {
                let mut db = self.db()?;
                let tx = db.transaction()?;
                let updated = tx.execute(
                    "UPDATE providers SET api_key_configured=0, updated_at=?1 WHERE id=?2",
                    params![crate::now(), id],
                )?;
                // 并发删除后 0 行不能报成功；其凭据由删除流程的待清理登记负责。
                ensure!(updated > 0, "提供商不存在：{id}");
                add_pending_keyring_deletion_in(&tx, id)?;
                tx.commit()?;
            }
            if let Err(error) = delete_key(id) {
                self.changed();
                return Err(error).with_context(|| {
                    format!(
                        "密钥已在本地撤销，但凭据库条目清理失败，已登记待清理并会自动重试：{id}"
                    )
                });
            }
            self.clear_pending_keyring_deletion(id)?;
            self.changed();
            return Ok(());
        }
        set_key(id, key)?;
        // 先落变量再 match：直接 match 临时 DB 锁守卫会活满整个 match，
        // Err 分支里再拿 DB 锁复核标记将自死锁。
        let update_result = self.db()?.execute(
            "UPDATE providers SET api_key_configured=1, updated_at=?1 WHERE id=?2",
            params![crate::now(), id],
        );
        let updated = match update_result {
            Ok(updated) => updated,
            Err(error) => {
                // UPDATE 报错时新密钥已写入凭据库（issue #470）：若 DB
                // 本就标记已配置，新密钥实际已生效，摘掉待清理登记后
                // 按成功返回，不报假失败；若未标记（此前已清空且登记
                // 待清理），补偿删除刚写入的条目，免得下次列表清理
                // 删掉新密钥却无据可查，补偿失败则保留登记待重试。
                // 复核也失败时按未生效处理，走补偿删除，不掩盖原错误。
                let configured: Option<i64> = self
                    .db()
                    .and_then(|db| {
                        db.query_row(
                            "SELECT api_key_configured FROM providers WHERE id=?1",
                            [id],
                            |row| row.get(0),
                        )
                        .optional()
                        .map_err(Into::into)
                    })
                    .ok()
                    .flatten();
                if configured == Some(1) {
                    // 摘登记失败也安全：清理入口跳过已配置密钥的提供商。
                    let _ = self.clear_pending_keyring_deletion(id);
                    self.changed();
                    return Ok(());
                }
                if delete_key(id).is_err() {
                    let _ = self.record_pending_keyring_deletion(id);
                    return Err(error).context(format!(
                        "设置密钥失败，凭据补偿清理也失败，已登记待清理：{id}"
                    ));
                }
                let _ = self.clear_pending_keyring_deletion(id);
                return Err(error).context("设置密钥失败，已补偿删除刚写入的凭据");
            }
        };
        if updated == 0 {
            // 并发删除后刚写入的凭据必须补偿删除，失败则登记待清理。
            if delete_key(id).is_err() {
                let _ = self.record_pending_keyring_deletion(id);
            }
            anyhow::bail!("提供商不存在：{id}");
        }
        // 新密钥取代旧的待清理登记；摘登记失败也安全——清理入口会跳过
        // 已重新配置密钥的提供商，不会误删新密钥。
        self.clear_pending_keyring_deletion(id)?;
        self.changed();
        Ok(())
    }

    pub fn default_model(&self) -> Result<Option<ModelSelection>> {
        Self::default_model_in(&*self.db()?)
    }

    pub(crate) fn default_model_in(db: &rusqlite::Connection) -> Result<Option<ModelSelection>> {
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM app_settings WHERE key='default_model'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let Some(raw) = raw else { return Ok(None) };
        let selection: ModelSelection = serde_json::from_str(&raw)?;
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM providers WHERE id=?1)",
            [selection.provider_id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        Ok(Some(selection))
    }

    pub fn set_default_model(&self, selection: ModelSelection) -> Result<()> {
        let provider = self.provider(&selection.provider_id)?;
        ensure!(
            provider.find_model(&selection.model_id).is_some(),
            "所选模型不在提供商列表中"
        );
        self.db()?.execute(
            "INSERT INTO app_settings(key,value) VALUES('default_model',?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(&selection)?],
        )?;
        self.changed();
        Ok(())
    }

    fn auto_set_default_model(&self, provider_id: &str, model_id: Option<&str>) -> Result<()> {
        if self.default_model()?.is_some() {
            return Ok(());
        }
        if let Some(model_id) = model_id {
            self.db()?.execute(
                "INSERT INTO app_settings(key,value) VALUES('default_model',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [serde_json::to_string(&ModelSelection {
                    provider_id: provider_id.to_owned(),
                    model_id: model_id.to_owned(),
                })?],
            )?;
        }
        Ok(())
    }

    pub fn task_model(&self, task: &str) -> Result<Option<ModelSelection>> {
        let row: Option<(Option<String>, Option<String>)> = {
            let db = self.db()?;
            db.query_row(
                "SELECT provider_id,model_id FROM sessions WHERE task_id=?1 ORDER BY created_at DESC LIMIT 1",
                [task],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
        };
        if let Some((Some(provider_id), Some(model_id))) = row {
            let db = self.db()?;
            let models_json: Option<String> = db
                .query_row(
                    "SELECT models_json FROM providers WHERE id=?1",
                    [provider_id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            drop(db);
            if let Some(raw) = models_json {
                let models: Vec<ModelInfo> = serde_json::from_str(&raw).unwrap_or_default();
                if models.iter().any(|model| model.id == model_id) {
                    return Ok(Some(ModelSelection {
                        provider_id,
                        model_id,
                    }));
                }
            }
        }
        self.default_model()
    }

    pub fn set_task_model(&self, task: &str, selection: ModelSelection) -> Result<()> {
        self.task(task)?;
        let provider = self.provider(&selection.provider_id)?;
        ensure!(
            provider.find_model(&selection.model_id).is_some(),
            "所选模型不在提供商列表中"
        );
        let updated = self.db()?.execute(
            "UPDATE sessions SET provider_id=?1, model_id=?2 WHERE task_id=?3",
            params![selection.provider_id, selection.model_id, task],
        )?;
        ensure!(updated > 0, "任务不存在");
        self.changed();
        Ok(())
    }

    pub fn task_reasoning_effort(&self, task: &str) -> Result<Option<String>> {
        let effort: Option<String> = self
            .db()?
            .query_row(
                "SELECT reasoning_effort FROM sessions WHERE task_id=?1 ORDER BY created_at DESC LIMIT 1",
                [task],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(effort)
    }

    pub fn set_task_reasoning_effort(&self, task: &str, effort: Option<&str>) -> Result<()> {
        self.task(task)?;
        ensure!(
            effort.is_none_or(|value| matches!(value, "low" | "medium" | "high")),
            "思考强度无效"
        );
        let updated = self.db()?.execute(
            "UPDATE sessions SET reasoning_effort=?1 WHERE task_id=?2",
            params![effort, task],
        )?;
        ensure!(updated > 0, "任务不存在");
        self.changed();
        Ok(())
    }

    pub fn create_preset_provider(
        &self,
        preset_id: &str,
        api_key: Option<String>,
    ) -> Result<Provider> {
        let preset =
            presets::preset(preset_id).with_context(|| format!("未知预设：{preset_id}"))?;
        self.save_provider(ProviderInput {
            name: preset.name.to_owned(),
            base_url: preset.base_url.to_owned(),
            wire_api: preset.wire_api.as_str().to_owned(),
            preset: Some(preset.id.to_owned()),
            api_key,
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: preset.send_reasoning,
            models: preset.models,
        })
    }

    pub fn test_provider(&self, id: &str) -> Result<ProviderTestResult> {
        let provider = self.provider(id)?;
        provider.wire().context("提供商协议无效")?;
        // 走 provider_api_key：已清空（待清理登记中）的旧凭据不得再被使用。
        let key = self.provider_api_key(id)?;
        let started = Instant::now();
        let mut discovered = transport::probe_models(&provider, key.as_deref()).unwrap_or_default();
        let reason = if discovered.is_empty() {
            match transport::ping(
                &provider,
                provider.models.first().map(|m| m.id.as_str()).unwrap_or(""),
                key.as_deref(),
            ) {
                Ok(()) => "对话探测通过（该端点不支持模型列表）".to_owned(),
                Err(error) => format!("{error:#}"),
            }
        } else {
            let mut existing: Vec<String> = provider.models.iter().map(|m| m.id.clone()).collect();
            for id in &discovered {
                if !existing.contains(id) {
                    existing.push(id.clone());
                }
            }
            discovered = existing;
            "模型列表与连接测试通过".to_owned()
        };
        let status = if reason.contains("通过") {
            "verified"
        } else {
            "failed"
        };
        if status == "verified" && discovered.len() > provider.models.len() {
            let models: Vec<ModelInfo> = discovered
                .iter()
                .map(|model_id| {
                    provider.find_model(model_id).cloned().unwrap_or(ModelInfo {
                        id: model_id.clone(),
                        context_window: None,
                        max_output_tokens: None,
                        price_input: None,
                        price_output: None,
                        price_cache_read: None,
                    })
                })
                .collect();
            self.db()?.execute(
                "UPDATE providers SET models_json=?, status=?, reason=?, updated_at=? WHERE id=?",
                params![
                    serde_json::to_string(&models)?,
                    status,
                    reason,
                    crate::now(),
                    id
                ],
            )?;
        } else {
            self.db()?.execute(
                "UPDATE providers SET status=?, reason=?, updated_at=? WHERE id=?",
                params![status, reason, crate::now(), id],
            )?;
        }
        self.changed();
        Ok(ProviderTestResult {
            status: status.to_owned(),
            latency_ms: started.elapsed().as_millis() as u64,
            models: discovered,
            reason,
        })
    }

    pub fn provider_api_key(&self, provider_id: &str) -> Result<Option<String>> {
        let key = if let Some(cached) = crate::cached_provider_secret(provider_id) {
            cached
        } else if !self.provider(provider_id)?.api_key_configured {
            None
        } else {
            keyring::get_api_key(provider_id)?
        };
        // 取密钥即准备发送/同步：存量远程明文 HTTP 配置（带密钥或 extra）
        // 在这里就拦截，不把密钥交给会明文发送的路径。
        if key.as_deref().is_some_and(|key| !key.trim().is_empty()) {
            let provider = self.provider(provider_id)?;
            validate_plain_http_credentials(
                &provider.base_url,
                true,
                &provider.extra_headers,
                &provider.extra_query,
                &provider.extra_body,
            )?;
        }
        Ok(key)
    }

    pub(crate) fn sync_providers_from_host(
        &self,
        providers: Vec<Provider>,
        secrets: Vec<super::ProviderSecret>,
        default_model: Option<ModelSelection>,
    ) -> Result<()> {
        crate::sync_providers_from_host(self, providers, secrets, default_model)
    }
}
