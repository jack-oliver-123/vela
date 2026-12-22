use super::{
    catalog::{self, Header, UNVERSIONED},
    files::{
        directory, file_digest, file_path, list_files, manifest_files, safe_file, sha256,
        SKILL_FILE,
    },
    valid_name,
};
use crate::{append, mcp_server, workspace, Core};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillPreview {
    pub name: String,
    pub digest: String,
    pub files: Vec<String>,
    pub version: String,
    pub source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillStatus {
    pub name: String,
    pub description: String,
    pub path: String,
    pub version: String,
    pub source: String,
    pub valid: bool,
    pub trusted: bool,
    pub enabled: bool,
    pub global_enabled: bool,
    pub override_enabled: Option<bool>,
    pub external_only: bool,
    pub disable_model_invocation: bool,
    pub reason: Option<String>,
    #[serde(skip)]
    pub(crate) digest: Option<String>,
    pub triggers: u64,
    pub feedback_count: u64,
    pub useful_count: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct FileStamp {
    pub(super) bytes: u64,
    pub(super) modified: u64,
    pub(super) digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Manifest {
    pub(super) header: String,
    pub(super) files: BTreeMap<String, FileStamp>,
}

impl Manifest {
    pub(super) fn digest(&self) -> Result<String> {
        let entries = self
            .files
            .iter()
            .map(|(path, stamp)| (path.as_str(), stamp.digest.as_str()))
            .collect::<Vec<_>>();
        Ok(sha256(&serde_json::to_vec(&entries)?))
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Policy {
    pub(super) enabled: Option<bool>,
    trusted_digest: Option<String>,
    trusted_manifest: Option<String>,
}

struct SkillContext {
    scope: String,
    repo: Option<String>,
    repo_trusted: bool,
    repo_reason: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct Stat {
    triggers: u64,
    feedback: u64,
    useful: u64,
}

fn stamp(path: &Path, digest: String) -> Result<FileStamp> {
    let meta = path.metadata()?;
    Ok(FileStamp {
        bytes: meta.len(),
        modified: meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64,
        digest,
    })
}

fn content_manifest(root: &Path, header: &Header) -> Result<Manifest> {
    let mut files = BTreeMap::new();
    for (relative, digest) in manifest_files(root)? {
        let path = safe_file(root, &relative)?;
        files.insert(relative, stamp(&path, digest)?);
    }
    Ok(Manifest {
        header: header.digest.clone(),
        files,
    })
}

fn metadata_matches(manifest: &Manifest, root: &Path) -> Result<bool> {
    let names = list_files(root)?;
    if names.len() != manifest.files.len()
        || !names.iter().all(|path| manifest.files.contains_key(path))
    {
        return Ok(false);
    }
    for (relative, expected) in &manifest.files {
        let path = safe_file(root, relative)?;
        let meta = path.metadata()?;
        if meta.len() != expected.bytes
            || meta
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64
                != expected.modified
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn verify_manifest(manifest: &Manifest, root: &Path, header: &Header) -> Result<()> {
    ensure!(
        manifest.header == header.digest,
        "技能授权已失效：SKILL.md 头部已变化，请重新信任"
    );
    let actual = manifest_files(root)?;
    ensure!(
        actual.len() == manifest.files.len()
            && actual.iter().all(|(path, digest)| {
                manifest
                    .files
                    .get(path)
                    .is_some_and(|stamp| stamp.digest == *digest)
            }),
        "技能授权已失效：授权清单内的文件已变化，请重新信任"
    );
    Ok(())
}

fn policy_error(reason: &str) -> anyhow::Error {
    anyhow::anyhow!("技能策略存储损坏：{reason}")
}

fn text_column(value: rusqlite::types::Value) -> Result<Option<String>> {
    match value {
        rusqlite::types::Value::Null => Ok(None),
        rusqlite::types::Value::Text(text) => Ok(Some(text)),
        _ => bail!("字段类型无效"),
    }
}

fn read_policy(db: &Connection, scope: &str, name: &str) -> Result<Policy> {
    let row = db
        .query_row(
            "SELECT enabled,trusted_digest,trusted_manifest FROM skill_settings WHERE scope=?1 AND name=?2",
            params![scope, name],
            |row| {
                Ok((
                    row.get::<_, rusqlite::types::Value>(0)?,
                    row.get::<_, rusqlite::types::Value>(1)?,
                    row.get::<_, rusqlite::types::Value>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((enabled, trusted_digest, trusted_manifest)) = row else {
        return Ok(Policy::default());
    };
    let enabled = match enabled {
        rusqlite::types::Value::Null => None,
        rusqlite::types::Value::Integer(0) => Some(false),
        rusqlite::types::Value::Integer(1) => Some(true),
        _ => return Err(policy_error("enabled 字段无效")),
    };
    let trusted_digest =
        text_column(trusted_digest).map_err(|_| policy_error("trusted_digest 类型无效"))?;
    let trusted_manifest =
        text_column(trusted_manifest).map_err(|_| policy_error("trusted_manifest 类型无效"))?;
    if scope == "global" && (trusted_digest.is_some() || trusted_manifest.is_some()) {
        return Err(policy_error("全局行不允许写入受信摘要"));
    }
    if trusted_digest.is_some() != trusted_manifest.is_some() {
        return Err(policy_error("受信摘要与清单不完整"));
    }
    if let Some(digest) = &trusted_digest {
        ensure!(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "{}",
            policy_error("受信摘要格式无效")
        );
    }
    Ok(Policy {
        enabled,
        trusted_digest,
        trusted_manifest,
    })
}

fn stored_manifest(policy: &Policy) -> Result<Option<Manifest>> {
    let Some(raw) = policy.trusted_manifest.as_deref() else {
        return Ok(None);
    };
    let manifest: Manifest =
        serde_json::from_str(raw).map_err(|_| policy_error("受信清单格式无效"))?;
    ensure!(
        policy.trusted_digest.as_deref() == Some(manifest.digest()?.as_str()),
        "{}",
        policy_error("受信摘要与清单不一致")
    );
    Ok(Some(manifest))
}

fn vela_root(home: &Path) -> Result<PathBuf> {
    let root = directory(home, "vela")?;
    ensure!(
        manifest_files(&root)?.len() == 1,
        "内置 vela 技能不允许附加资源"
    );
    let path = file_path(&root, SKILL_FILE)?;
    ensure!(
        file_digest(&path)? == sha256(mcp_server::skill_text().as_bytes()),
        "内置 vela 技能内容与当前版本不一致"
    );
    Ok(root)
}

impl Core {
    fn skill_context(&self, task: Option<&str>) -> Result<SkillContext> {
        let Some(task) = task else {
            return Ok(SkillContext {
                scope: "global".into(),
                repo: None,
                repo_trusted: false,
                repo_reason: None,
            });
        };
        let repo: String = self
            .db()?
            .query_row("SELECT repo_id FROM tasks WHERE id=?1", [task], |row| {
                row.get(0)
            })
            .optional()?
            .context("任务不存在或已归档")?;
        let entry = self.repo(&repo)?;
        let (repo_trusted, repo_reason) = match workspace::load(&entry.root) {
            Ok((_, hash)) if entry.trusted.as_deref() == Some(hash.as_str()) => (true, None),
            Ok(_) => (
                false,
                Some("仓库未信任或配置已变更，请重新核对 .vela.yaml 后重新信任".to_owned()),
            ),
            Err(error) => (false, Some(format!("无法核验仓库配置：{error}"))),
        };
        Ok(SkillContext {
            scope: format!("repo:{repo}"),
            repo: Some(repo),
            repo_trusted,
            repo_reason,
        })
    }

    fn header_for(&self, name: &str) -> Result<Header> {
        let headers = self
            .skill_headers
            .lock()
            .map_err(|_| anyhow::anyhow!("技能缓存锁异常"))?;
        headers
            .0
            .get(name)
            .context("技能不存在")?
            .clone()
            .map_err(|reason| anyhow::anyhow!("{reason}"))
    }

    fn stat_map(&self, task: Option<&str>) -> Result<BTreeMap<(String, String), Stat>> {
        let Some(task) = task else {
            return Ok(BTreeMap::new());
        };
        let repo: String = self
            .db()?
            .query_row("SELECT repo_id FROM tasks WHERE id=?1", [task], |row| {
                row.get(0)
            })
            .optional()?
            .context("任务不存在或已归档")?;
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT e.seq,e.task_id,e.kind,e.payload_json FROM events e
             JOIN tasks t ON t.id=e.task_id
             WHERE t.repo_id=?1 AND e.kind IN ('skill.activated','skill.feedback') ORDER BY e.seq",
        )?;
        let rows = stmt.query_map([repo], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        struct Activation {
            task: String,
            name: String,
            digest: String,
        }
        let mut activations: BTreeMap<i64, Activation> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut canonical = BTreeSet::new();
        let mut feedbacks = Vec::new();
        for row in rows {
            let (seq, task, kind, payload) = row?;
            let Ok(payload) = serde_json::from_str::<serde_json::Value>(&payload) else {
                continue;
            };
            if kind == "skill.activated" {
                let (Some(turn), Some(name), Some(digest)) = (
                    payload.get("turnId").and_then(|v| v.as_str()),
                    payload.get("name").and_then(|v| v.as_str()),
                    payload.get("digest").and_then(|v| v.as_str()),
                ) else {
                    continue;
                };
                if !valid_name(name) || digest.len() != 64 || turn.is_empty() {
                    continue;
                }
                if seen.insert((
                    task.clone(),
                    turn.to_owned(),
                    name.to_owned(),
                    digest.to_owned(),
                )) {
                    canonical.insert(seq);
                }
                activations.insert(
                    seq,
                    Activation {
                        task: task.clone(),
                        name: name.to_owned(),
                        digest: digest.to_owned(),
                    },
                );
            } else if kind == "skill.feedback" {
                let (Some(activation), Some(useful)) = (
                    payload.get("activation").and_then(|v| v.as_i64()),
                    payload.get("useful").and_then(|v| v.as_bool()),
                ) else {
                    continue;
                };
                feedbacks.push((task, activation, useful));
            }
        }
        let mut stats: BTreeMap<(String, String), Stat> = BTreeMap::new();
        for seq in canonical {
            if let Some(activation) = activations.get(&seq) {
                stats
                    .entry((activation.name.clone(), activation.digest.clone()))
                    .or_default()
                    .triggers += 1;
            }
        }
        let mut seen_feedback = BTreeSet::new();
        for (task, activation, useful) in feedbacks {
            let Some(item) = activations.get(&activation) else {
                continue;
            };
            if item.task != task || !seen_feedback.insert(activation) {
                continue;
            }
            let entry = stats
                .entry((item.name.clone(), item.digest.clone()))
                .or_default();
            entry.feedback += 1;
            if useful {
                entry.useful += 1;
            }
        }
        Ok(stats)
    }

    fn status(
        &self,
        name: &str,
        header: Result<Header, String>,
        ctx: &SkillContext,
        global: Result<Policy>,
        repo: Option<Result<Policy>>,
        stats: &BTreeMap<(String, String), Stat>,
    ) -> SkillStatus {
        let mut item = self.status_inner(name, header, ctx, global, repo);
        let mut total = Stat::default();
        if let Some(digest) = &item.digest {
            if let Some(stat) = stats.get(&(item.name.clone(), digest.clone())) {
                total = *stat;
            }
        } else {
            for ((name, _), stat) in stats {
                if name == &item.name {
                    total.triggers += stat.triggers;
                    total.feedback += stat.feedback;
                    total.useful += stat.useful;
                }
            }
        }
        item.triggers = total.triggers;
        item.feedback_count = total.feedback;
        item.useful_count = total.useful;
        item
    }

    fn status_inner(
        &self,
        name: &str,
        header: Result<Header, String>,
        ctx: &SkillContext,
        global: Result<Policy>,
        repo: Option<Result<Policy>>,
    ) -> SkillStatus {
        let external_only = name == "vela";
        let mut item = SkillStatus {
            name: name.to_owned(),
            description: String::new(),
            path: format!("skills/{name}/SKILL.md"),
            version: UNVERSIONED.into(),
            source: "local".into(),
            valid: false,
            trusted: false,
            enabled: false,
            global_enabled: false,
            override_enabled: None,
            external_only,
            disable_model_invocation: false,
            reason: None,
            digest: None,
            triggers: 0,
            feedback_count: 0,
            useful_count: 0,
        };
        let header = match header {
            Ok(header) => header,
            Err(reason) => {
                item.reason = Some(reason);
                return item;
            }
        };
        item.description = header.description.clone();
        item.version = header.version.clone();
        item.source = header.source.clone();
        item.disable_model_invocation = header.disable_model_invocation;
        item.valid = true;
        let global_policy = match global {
            Ok(policy) => policy,
            Err(error) => {
                item.reason = Some(error.to_string());
                return item;
            }
        };
        let repo_policy = match repo {
            None => None,
            Some(Ok(policy)) => Some(policy),
            Some(Err(error)) => {
                item.reason = Some(error.to_string());
                return item;
            }
        };
        item.global_enabled = global_policy.enabled.unwrap_or(true);
        item.override_enabled = repo_policy.as_ref().and_then(|policy| policy.enabled);
        item.enabled = if external_only {
            false
        } else {
            item.override_enabled.unwrap_or(item.global_enabled)
        };
        if external_only {
            item.trusted = vela_root(&self.home).is_ok();
            if !item.trusted {
                item.reason = Some("内置 vela 技能已修改或缺少资源".into());
            }
            return item;
        }
        if ctx.repo.is_none() {
            item.reason = Some("请选择任务以核对技能授权".into());
            return item;
        }
        if !ctx.repo_trusted {
            item.reason = ctx.repo_reason.clone();
            return item;
        }
        let policy = repo_policy.as_ref().unwrap_or(&global_policy);
        let manifest = match stored_manifest(policy) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => {
                item.reason = Some("技能尚未信任，请先核对文件清单".into());
                return item;
            }
            Err(error) => {
                item.reason = Some(error.to_string());
                return item;
            }
        };
        let root = match directory(&self.home, name) {
            Ok(root) => root,
            Err(error) => {
                item.reason = Some(error.to_string());
                return item;
            }
        };
        if manifest.header != header.digest {
            item.reason = Some("技能授权已失效：SKILL.md 头部已变化，请重新信任".into());
            return item;
        }
        let verified = match metadata_matches(&manifest, &root) {
            Ok(true) => Ok(()),
            Ok(false) | Err(_) => verify_manifest(&manifest, &root, &header),
        };
        match verified {
            Ok(()) => {
                item.trusted = true;
                item.digest = policy.trusted_digest.clone();
            }
            Err(error) => item.reason = Some(error.to_string()),
        }
        item
    }

    pub(crate) fn refresh_skills(&self) -> Result<()> {
        let mut headers = self
            .skill_headers
            .lock()
            .map_err(|_| anyhow::anyhow!("技能缓存锁异常"))?;
        headers.refresh(&self.home)
    }

    pub fn skills(&self, task: Option<&str>) -> Result<Vec<SkillStatus>> {
        self.refresh_skills()?;
        let ctx = self.skill_context(task)?;
        let headers = {
            let cached = self
                .skill_headers
                .lock()
                .map_err(|_| anyhow::anyhow!("技能缓存锁异常"))?;
            cached
                .0
                .iter()
                .map(|(name, header)| {
                    (
                        name.clone(),
                        header.clone().map_err(|reason| reason.clone()),
                    )
                })
                .collect::<Vec<_>>()
        };
        let stats = self.stat_map(task)?;
        let mut result = Vec::with_capacity(headers.len());
        let db = self.db()?;
        for (name, header) in headers {
            let global = read_policy(&db, "global", &name);
            let repo = ctx
                .scope
                .strip_prefix("repo:")
                .map(|_| read_policy(&db, &ctx.scope, &name));
            result.push(self.status(&name, header, &ctx, global, repo, &stats));
        }
        drop(db);
        result.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(result)
    }

    pub fn preview_skill(&self, name: &str) -> Result<SkillPreview> {
        ensure!(valid_name(name), "技能名称无效");
        let root = directory(&self.home, name)?;
        let header = catalog::header(&root, name, None)?;
        let manifest = content_manifest(&root, &header)?;
        let digest = manifest.digest()?;
        Ok(SkillPreview {
            name: name.to_owned(),
            digest,
            files: manifest.files.keys().cloned().collect(),
            version: header.version,
            source: header.source,
        })
    }

    pub fn generate_skill(&self) -> Result<()> {
        mcp_server::generate_skill(&self.home)?;
        self.refresh_skills()?;
        self.changed();
        Ok(())
    }

    pub fn set_skill_enabled(
        &self,
        task: Option<&str>,
        name: &str,
        enabled: Option<bool>,
    ) -> Result<()> {
        ensure!(valid_name(name), "技能名称无效");
        ensure!(name != "vela", "内置 vela 技能仅供外部安装");
        directory(&self.home, name)?;
        let guard = self.workspace_lock()?;
        let ctx = self.skill_context(task)?;
        if let Some(repo) = &ctx.repo {
            self.trusted(repo).context("请先信任仓库配置")?;
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let value = enabled.map(|value| value as i64);
        if value.is_none() {
            tx.execute(
                "UPDATE skill_settings SET enabled=NULL WHERE scope=?1 AND name=?2",
                params![ctx.scope, name],
            )?;
            tx.execute(
                "DELETE FROM skill_settings WHERE scope=?1 AND name=?2 AND enabled IS NULL AND trusted_digest IS NULL",
                params![ctx.scope, name],
            )?;
        } else {
            tx.execute(
                "INSERT INTO skill_settings(scope,name,enabled) VALUES(?1,?2,?3)
                 ON CONFLICT(scope,name) DO UPDATE SET enabled=excluded.enabled",
                params![ctx.scope, name, value],
            )?;
        }
        tx.commit()?;
        drop(db);
        drop(guard);
        self.changed();
        if enabled != Some(true) {
            self.invalidate_skill_turns(task, name, None, "已禁用")?;
        }
        Ok(())
    }

    pub fn trust_skill(&self, task: &str, name: &str, digest: Option<&str>) -> Result<()> {
        ensure!(valid_name(name), "技能名称无效");
        if name == "vela" {
            bail!("内置 vela 技能仅供外部安装，不需要信任");
        }
        let guard = self.workspace_lock()?;
        let ctx = self.skill_context(Some(task))?;
        let repo = ctx.repo.as_deref().context("任务不存在或已归档")?;
        self.trusted(repo).context("请先信任仓库配置")?;
        let mut manifest_json = None;
        if let Some(expected) = digest {
            let root = directory(&self.home, name)?;
            let header = catalog::header(&root, name, None)?;
            let manifest = content_manifest(&root, &header)?;
            ensure!(
                manifest.digest()? == expected,
                "技能内容已变化，请重新核对文件清单"
            );
            manifest_json = Some(serde_json::to_string(&manifest)?);
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        if let Some(manifest) = manifest_json {
            tx.execute(
                "INSERT INTO skill_settings(scope,name,enabled,trusted_digest,trusted_manifest) VALUES(?1,?2,NULL,?3,?4)
                 ON CONFLICT(scope,name) DO UPDATE SET trusted_digest=excluded.trusted_digest,trusted_manifest=excluded.trusted_manifest",
                params![ctx.scope, name, digest, manifest],
            )?;
        } else {
            tx.execute(
                "UPDATE skill_settings SET trusted_digest=NULL,trusted_manifest=NULL WHERE scope=?1 AND name=?2",
                params![ctx.scope, name],
            )?;
            tx.execute(
                "DELETE FROM skill_settings WHERE scope=?1 AND name=?2 AND enabled IS NULL AND trusted_digest IS NULL",
                params![ctx.scope, name],
            )?;
        }
        tx.commit()?;
        drop(db);
        drop(guard);
        let _ = self.refresh_skills();
        self.changed();
        let reason = if digest.is_some() {
            "授权摘要已变化"
        } else {
            "已撤销信任"
        };
        self.invalidate_skill_turns(Some(task), name, digest, reason)?;
        Ok(())
    }

    fn invalidate_skill_turns(
        &self,
        task: Option<&str>,
        name: &str,
        new_digest: Option<&str>,
        reason: &str,
    ) -> Result<()> {
        let candidates = {
            let active = self.active()?;
            active
                .iter()
                .filter(|(_, entry)| {
                    entry.skills.contains_key(name) || entry.pending_skill.as_deref() == Some(name)
                })
                .map(|(task, entry)| {
                    let digest = entry.skills.get(name).cloned().unwrap_or_default();
                    (task.clone(), entry.turn.clone(), digest)
                })
                .collect::<Vec<_>>()
        };
        let candidates = if let Some(task) = task {
            let repo = self
                .db()?
                .query_row("SELECT repo_id FROM tasks WHERE id=?1", [task], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
                .context("任务不存在或已归档")?;
            let db = self.db()?;
            let mut stmt = db.prepare("SELECT id FROM tasks WHERE repo_id=?1")?;
            let ids = stmt
                .query_map([repo], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?;
            candidates
                .into_iter()
                .filter(|(task, _, _)| ids.contains(task))
                .collect::<Vec<_>>()
        } else {
            candidates
        };
        let mut affected = Vec::new();
        for (task, turn, digest) in candidates {
            if digest.is_empty() {
                affected.push((task, turn));
                continue;
            }
            let allowed = match self.check_skill(&task, name, &digest, true) {
                Ok(()) => new_digest.is_none_or(|new| new == digest),
                Err(_) => false,
            };
            if !allowed {
                affected.push((task, turn));
            }
        }
        for (task, turn) in affected {
            let message = format!("技能 {name} 已失效：{reason}");
            let _ = self.interrupt_with_kind(&task, Some(&turn), "skill_invalidated", &message);
        }
        Ok(())
    }

    pub fn skill_feedback(&self, task: &str, activation: i64, useful: bool) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let payload: Option<String> = tx
            .query_row(
                "SELECT payload_json FROM events WHERE task_id=?1 AND seq=?2 AND kind='skill.activated'",
                params![task, activation],
                |row| row.get(0),
            )
            .optional()?;
        let payload = payload.context("技能激活记录不存在")?;
        let payload: serde_json::Value =
            serde_json::from_str(&payload).context("技能激活记录损坏")?;
        ensure!(
            payload
                .get("name")
                .and_then(|v| v.as_str())
                .is_some_and(valid_name)
                && payload.get("digest").and_then(|v| v.as_str()).is_some(),
            "技能激活记录损坏"
        );
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE task_id=?1 AND kind='skill.feedback' AND json_extract(payload_json,'$.activation')=?2)",
            params![task, activation],
            |row| row.get(0),
        )?;
        ensure!(!exists, "该技能反馈已提交");
        append(
            &tx,
            task,
            "skill.feedback",
            json!({"activation": activation, "useful": useful}),
        )?;
        tx.commit()?;
        drop(db);
        self.changed();
        Ok(())
    }

    /// Authorize and verify a skill snapshot. Caller owns the workspace lock.
    pub(super) fn skill_access(
        &self,
        task: &str,
        name: &str,
        digest: &str,
        full: bool,
    ) -> Result<(PathBuf, Manifest, Header)> {
        ensure!(valid_name(name), "技能名称无效");
        ensure!(name != "vela", "内置 vela 技能仅供外部安装");
        let ctx = self.skill_context(Some(task))?;
        let repo = ctx.repo.as_deref().context("任务不存在或已归档")?;
        ensure!(
            ctx.repo_trusted,
            "{}",
            ctx.repo_reason.unwrap_or_else(|| "仓库未信任".into())
        );
        let root = directory(&self.home, name)?;
        let header = self
            .header_for(name)
            .or_else(|_| catalog::header(&root, name, None))?;
        let (global, repo_policy) = {
            let db = self.db()?;
            (
                read_policy(&db, "global", name)?,
                read_policy(&db, &format!("repo:{repo}"), name)?,
            )
        };
        ensure!(
            repo_policy
                .enabled
                .unwrap_or(global.enabled.unwrap_or(true)),
            "技能已禁用：{name}"
        );
        let manifest = stored_manifest(&repo_policy)?.context("技能尚未信任，请先核对文件清单")?;
        ensure!(
            repo_policy.trusted_digest.as_deref() == Some(digest)
                && manifest.digest()?.as_str() == digest,
            "技能授权已失效：摘要与当前授权不一致，请重新信任"
        );
        ensure!(
            manifest.header == header.digest,
            "技能授权已失效：SKILL.md 头部已变化，请重新信任"
        );
        let metadata = metadata_matches(&manifest, &root)?;
        if full || !metadata {
            verify_manifest(&manifest, &root, &header)?;
        }
        Ok((root, manifest, header))
    }

    pub(super) fn install_source(
        &self,
        task: &str,
        name: &str,
    ) -> Result<(PathBuf, SkillPreview, Manifest)> {
        ensure!(valid_name(name), "技能名称无效");
        self.skill_context(Some(task))?;
        if name == "vela" {
            let root = vela_root(&self.home)?;
            let header = catalog::header(&root, name, None)?;
            let manifest = content_manifest(&root, &header)?;
            let digest = manifest.digest()?;
            let preview = SkillPreview {
                name: name.to_owned(),
                digest,
                files: manifest.files.keys().cloned().collect(),
                version: crate::VERSION.to_owned(),
                source: "generated".into(),
            };
            return Ok((root, preview, manifest));
        }
        let root = directory(&self.home, name)?;
        let header = catalog::header(&root, name, None)?;
        let manifest = content_manifest(&root, &header)?;
        let digest = manifest.digest()?;
        let (root, manifest, header) = self.skill_access(task, name, &digest, true)?;
        let preview = SkillPreview {
            name: name.to_owned(),
            digest,
            files: manifest.files.keys().cloned().collect(),
            version: header.version,
            source: header.source,
        };
        Ok((root, preview, manifest))
    }
}

pub(crate) fn status_for(core: &Core, task: &str, name: &str) -> Result<SkillStatus> {
    ensure!(valid_name(name), "技能名称无效");
    core.skills(Some(task))?
        .into_iter()
        .find(|item| item.name == name)
        .context("技能不存在")
}
