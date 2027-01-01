use super::{
    keyring,
    model::{
        validate_plain_http_credentials, validate_provider_fields, ModelInfo, ModelSelection,
        Provider, ProviderInput, ProviderTestResult,
    },
    presets, transport,
};
use crate::Core;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use std::time::Instant;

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

impl Core {
    pub fn providers(&self) -> Result<Vec<Provider>> {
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
            if has_key {
                keyring::delete_api_key(&id)
                    .with_context(|| format!("数据库写入失败后清理凭据失败：{id}"))?;
            }
            return Err(error.into());
        }
        self.auto_set_default_model(&id, models.first().map(|model| model.id.as_str()))?;
        self.changed();
        self.provider(&id)
    }

    pub fn delete_provider(&self, id: &str) -> Result<()> {
        let provider = self.provider(id)?;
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
        tx.commit()?;
        // 事务成功后才删凭据，且失败必须透传，避免密钥残留于凭据库而界面无提示。
        // 从未配置密钥的提供商不触碰凭据库：无凭据后端时删除也应成功。
        if provider.api_key_configured {
            keyring::delete_api_key(id)?;
        }
        self.changed();
        Ok(())
    }

    pub fn set_provider_api_key(&self, id: &str, api_key: &str) -> Result<()> {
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
            keyring::delete_api_key(id)?;
        } else {
            keyring::set_api_key(id, key)?;
        }
        self.db()?.execute(
            "UPDATE providers SET api_key_configured=?1, updated_at=?2 WHERE id=?3",
            params![!key.is_empty(), crate::now(), id],
        )?;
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
        let key = keyring::get_api_key(id)?;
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
