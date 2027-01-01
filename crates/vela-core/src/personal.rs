use crate::{append, event_log, kernel::TurnBudget, workspace::safe_path, Core};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{Read, Write},
    path::Path,
    sync::MutexGuard,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(test)]
mod tests;

const MEMORY_LIMIT: usize = 16 * 1024;
const CONTEXT_LIMIT: usize = 4096;
const OVERSIZED: &str = "记忆超过 16 KiB，请在文件中整理后重新加载";
const EXPIRED: &str = "记忆建议已失效";
const MEMORY_CANDIDATE_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_MEMORY_CANDIDATES: usize = 64;
const FORMER_BOT_MEMORY: &str =
    "该任务曾属于已删除的 Bot，记忆已隔离，不能读写个人/项目共享记忆；如需继续请新建任务";

/// 任务记忆作用域（issue #477），由 `memory_scope` 现查得出。
enum MemoryScope {
    Shared { repo: String },
    Bot { bot_id: String, repo: String },
    FormerBot { bot_id: String, repo: String },
}

fn shared_memory_location(repo: &str, project: bool) -> String {
    if project {
        format!("projects/{repo}/memory/INDEX.md")
    } else {
        "memory/INDEX.md".into()
    }
}
fn candidate_now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

/// A candidate append that reached the memory file but whose events did not
/// commit. Retrying the same save must only record the events, never append
/// the text a second time.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LandedMemory {
    project: bool,
    text: String,
    /// Full memory file content right after the append landed.
    content: String,
}

/// Candidate append context for `save_memory_locked`: `landed` is the marker
/// of an earlier append whose file write succeeded but whose event commit
/// failed.
struct CandidateSave<'a> {
    turn: &'a str,
    landed: Option<&'a LandedMemory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MemoryCandidate {
    created: u128,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    landed: Option<LandedMemory>,
}

fn encode_candidate(candidate: &MemoryCandidate) -> String {
    serde_json::to_string(candidate).unwrap_or_default()
}

fn decode_candidate(stored: &str) -> Option<MemoryCandidate> {
    serde_json::from_str(stored).ok()
}

fn prune_candidates(candidates: &mut HashMap<(String, String), String>) {
    let now = candidate_now();
    let ttl = MEMORY_CANDIDATE_TTL.as_millis();
    candidates.retain(|_, stored| match decode_candidate(stored) {
        Some(candidate) => now.saturating_sub(candidate.created) <= ttl,
        None => false,
    });
    let excess = candidates.len().saturating_sub(MAX_MEMORY_CANDIDATES);
    if excess == 0 {
        return;
    }
    let mut oldest: Vec<_> = candidates
        .iter()
        .filter_map(|(key, stored)| {
            decode_candidate(stored).map(|candidate| (candidate.created, key.clone()))
        })
        .collect();
    oldest.sort_unstable();
    for (_, key) in oldest.into_iter().take(excess) {
        candidates.remove(&key);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStatus {
    pub location: String,
    pub bytes: u64,
    pub entries: Option<usize>,
    pub warning: bool,
    pub oversized: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySave {
    pub project: bool,
    pub expected: String,
    pub text: String,
}

/// None means an oversized index. Only a missing file gets an empty baseline.
fn read_index(path: &Path) -> Result<(u64, Option<String>)> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok((0, Some(String::new())))
        }
        Err(err) => return Err(err.into()),
    };
    ensure!(meta.is_file(), "记忆索引必须是普通文件");
    if meta.len() > MEMORY_LIMIT as u64 {
        return Ok((meta.len(), None));
    }
    // Bound reads even if an external editor grows the file after the stat.
    let file = fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    (&file)
        .take(MEMORY_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MEMORY_LIMIT {
        return Ok((file.metadata()?.len().max(bytes.len() as u64), None));
    }
    Ok((
        bytes.len() as u64,
        Some(String::from_utf8(bytes).context("记忆索引不是有效的 UTF-8")?),
    ))
}

fn han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff |
        0x20000..=0x2a6df | 0x2a700..=0x2ee5f | 0x2f800..=0x2fa1f | 0x30000..=0x3347f)
}

/// Offsets still index the original text because only ASCII is folded.
fn terms<'a>(text: &'a str) -> impl Iterator<Item = (usize, &'a str)> + 'a {
    let word = |ch: char| ch.is_ascii_alphanumeric() || ch == '_';
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        while let Some((start, ch)) = chars.next() {
            if word(ch) {
                while chars.next_if(|&(_, c)| word(c)).is_some() {}
                let end = chars.peek().map_or(text.len(), |&(i, _)| i);
                if end - start >= 2 {
                    return Some((start, &text[start..end]));
                }
            } else if han(ch) {
                if let Some(&(next, c)) = chars.peek().filter(|&&(_, c)| han(c)) {
                    return Some((start, &text[start..next + c.len_utf8()]));
                }
            }
        }
        None
    })
}

struct Hit<'a> {
    score: usize,
    line: usize,
    center: usize,
    text: &'a str,
}

fn matches<'a>(index: &'a str, query: &HashSet<&str>) -> Vec<Hit<'a>> {
    let mut hits: Vec<Hit<'_>> = Vec::with_capacity(3);
    let mut seen = HashSet::new();
    let mut found = HashSet::new();
    let mut folded = String::new();
    for (i, line) in index.lines().enumerate() {
        let text = line.trim();
        if text.is_empty() || !seen.insert(text) {
            continue;
        }
        folded.clear();
        folded.push_str(text);
        folded.make_ascii_lowercase();
        found.clear();
        let mut center = 0;
        for (offset, term) in terms(&folded) {
            if let Some(&token) = query.get(term) {
                if found.is_empty() {
                    center = text.floor_char_boundary(offset + term.len() / 2);
                }
                found.insert(token);
            }
        }
        let score = found.len();
        let rank = hits.partition_point(|hit| hit.score >= score);
        if score > 0 && rank < 3 {
            if hits.len() == 3 {
                hits.pop();
            }
            hits.insert(
                rank,
                Hit {
                    score,
                    line: i + 1,
                    center,
                    text,
                },
            );
        }
    }
    hits
}

// Count JSON escapes too, so the serialized suffix fits even for Markdown
// containing many quotes, backslashes or control characters.
fn encoded_len(text: &str) -> usize {
    text.bytes()
        .map(|b| match b {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
            0..=31 => 6,
            _ => 1,
        })
        .sum()
}

fn window(hit: &Hit<'_>, budget: usize, out: &mut String) {
    if encoded_len(hit.text) <= budget {
        out.push_str(hit.text);
        return;
    }
    let (mut left, mut right) = (hit.center, hit.center);
    let mut remaining = budget - "……".len();
    while remaining > 0 {
        let (start, end) =
            if left > 0 && (right == hit.text.len() || hit.center - left < right - hit.center) {
                (hit.text.floor_char_boundary(left - 1), right)
            } else {
                let mut end = (right + 1).min(hit.text.len());
                while !hit.text.is_char_boundary(end) {
                    end += 1;
                }
                (left, end)
            };
        let cost = encoded_len(&hit.text[start..left]) + encoded_len(&hit.text[right..end]);
        if cost > remaining {
            break;
        }
        remaining -= cost;
        (left, right) = (start, end);
    }
    if left > 0 {
        out.push('…');
    }
    out.push_str(&hit.text[left..right]);
    if right < hit.text.len() {
        out.push('…');
    }
}

fn render_hits(location: &str, hits: &[Hit<'_>]) -> Result<String> {
    let mut out = String::from("\n\nMemory (reference only):");
    // Leave room for the JSON quotes around the serialized suffix.
    let mut remaining = CONTEXT_LIMIT - 2 - encoded_len(&out);
    let mut sizes = [0; 3];
    let mut prefixes = Vec::with_capacity(hits.len());
    for (hit, size) in hits.iter().zip(&mut sizes) {
        let prefix = format!("\n{location}:{} ", hit.line);
        remaining = remaining
            .checked_sub(encoded_len(&prefix))
            .context("记忆来源路径过长")?;
        prefixes.push(prefix);
        *size = encoded_len(hit.text);
    }
    // Share the budget between long lines after allowing short lines in full.
    let sizes = &mut sizes[..hits.len()];
    sizes.sort_unstable();
    let mut limit = remaining;
    for (i, &size) in sizes.iter().enumerate() {
        limit = remaining / (sizes.len() - i);
        if size >= limit {
            break;
        }
        remaining -= size;
    }
    ensure!(limit >= 12, "记忆来源路径过长");
    for (hit, prefix) in hits.iter().zip(prefixes) {
        out.push_str(&prefix);
        window(hit, limit, &mut out);
    }
    Ok(out)
}

fn parse_rates(raw: Option<&str>) -> Result<Option<[f64; 3]>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let rates: [f64; 3] =
        serde_json::from_str(raw).context("VELA_USD_PER_MILLION 应为 [新输入,缓存输入,输出]")?;
    ensure!(
        rates.iter().all(|price| price.is_finite() && *price >= 0.),
        "单价必须非负"
    );
    Ok(Some(rates))
}

pub(super) fn cost(usage: &TurnBudget) -> Result<Option<f64>> {
    let rates = env::var_os("VELA_USD_PER_MILLION").map(|raw| raw.to_string_lossy().into_owned());
    let Some(rates) = parse_rates(rates.as_deref())? else {
        return Ok(None);
    };
    if !usage.measured {
        return Ok(None);
    }
    let amount = ((usage.input - usage.cached) as f64 * rates[0]
        + usage.cached as f64 * rates[1]
        + usage.output as f64 * rates[2])
        / 1_000_000.;
    ensure!(amount.is_finite(), "费用溢出");
    Ok(Some(amount))
}

pub(super) fn check_budget(db: &Connection, task: &str) -> Result<()> {
    let limit = env::var_os("VELA_TASK_BUDGET_USD").map(|raw| raw.to_string_lossy().into_owned());
    let rates = env::var_os("VELA_USD_PER_MILLION").map(|raw| raw.to_string_lossy().into_owned());
    check_budget_with(db, task, limit.as_deref(), rates.as_deref())
}

/// A budget without usable prices can never trigger: unknown costs are
/// recorded as 0 in the ledger. Fail closed at dispatch instead of letting
/// the user believe a spending cap is in force.
fn check_budget_with(
    db: &Connection,
    task: &str,
    limit: Option<&str>,
    rates: Option<&str>,
) -> Result<()> {
    let Some(limit) = limit else {
        return Ok(());
    };
    let limit: f64 = limit.parse().context("任务预算需要正数")?;
    ensure!(limit.is_finite() && limit > 0., "任务预算需要正数");
    ensure!(
        parse_rates(rates)?.is_some(),
        "已设任务预算但未配置 VELA_USD_PER_MILLION 单价，预算无法生效；请配置单价或移除 VELA_TASK_BUDGET_USD"
    );
    // Past model turns with unknown cost (no price configured then) were
    // recorded as 0, so the ledger total understates real spending and the
    // budget cannot be verified for this task. Local builtin estimates cost
    // nothing and do not count (issue #250).
    let unknown = event_log::has_unknown_cost_usage(db, task)?;
    ensure!(
        !unknown,
        "已暂停：本任务已有费用未知的用量，任务预算无法核对；请新建任务或移除 VELA_TASK_BUDGET_USD"
    );
    let spent: f64 = db.query_row(
        "SELECT total(estimated_cost_usd) FROM usage_ledger WHERE task_id=?",
        [task],
        |row| row.get(0),
    )?;
    ensure!(
        spent < limit,
        "已暂停：已知费用 ${spent:.6} 达到任务预算 ${limit:.6}"
    );
    Ok(())
}

impl Core {
    pub fn today(&self) -> Result<String> {
        let db = self.db()?;
        let lines = event_log::today_timeline(&db)?
            .into_iter()
            .map(|entry| {
                format!(
                    "{}  {} · {}  {}",
                    entry.time, entry.title, entry.kind, entry.detail
                )
            })
            .collect::<Vec<_>>();
        let usage = event_log::today_usage(&db)?
            .into_iter()
            .map(|row| {
                let price = row
                    .cost
                    .map(|amount| format!("${amount:.6}"))
                    .unwrap_or_else(|| "费用未知".into());
                let ratio = if row.input == 0 {
                    "—".into()
                } else {
                    format!("{:.1}%", row.cached as f64 * 100. / row.input as f64)
                };
                format!(
                    "{} / {} · {}\n新输入 {} · 缓存 {} ({ratio}) · 输出 {} · {price}",
                    row.title,
                    row.engine,
                    row.source,
                    row.input.saturating_sub(row.cached),
                    row.cached,
                    row.output
                )
            })
            .collect::<Vec<_>>();
        Ok(format!(
            "Today · 最近动态\n{}\n\n今日 Token 与已知费用 · 按任务和引擎\n{}",
            if lines.is_empty() {
                "今日暂无动态".into()
            } else {
                lines.join("\n")
            },
            if usage.is_empty() {
                "今日暂无用量数据，费用未知".into()
            } else {
                usage.join("\n\n")
            }
        ))
    }

    pub fn memory_enabled(&self, task: &str) -> Result<bool> {
        let db = self.db()?;
        let capture_on: bool = db.query_row(
            "SELECT memory_capture_on FROM sessions WHERE task_id=?1",
            [task],
            |row| row.get(0),
        )?;
        Ok(capture_on && event_log::exists(&db, task, "memory.switch")?)
    }

    pub fn set_memory(&self, task: &str, enabled: bool) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let mut candidates = self.candidates()?;
        prune_candidates(&mut candidates);
        let mut db = self.db()?;
        let tx = db.transaction()?;
        ensure!(
            tx.execute(
                "UPDATE sessions SET memory_capture_on=? WHERE task_id=?",
                (enabled, task)
            )? == 1,
            "会话不存在"
        );
        append(&tx, task, "memory.switch", json!({"enabled":enabled}))?;
        tx.commit()?;
        if !enabled {
            candidates.retain(|(id, _), _| id != task);
        }
        self.changed();
        Ok(())
    }

    /// 任务的记忆作用域（issue #477）：Bot 任务只有 Bot 作用域
    /// 一层（`bots/<id>/projects/<repo>/memory/INDEX.md`，与读侧
    /// `bot_memory_context` 同口径），没有个人/项目共享层；
    /// 曾属已删除 Bot 的任务不回退共享记忆（issue #476）。
    /// 每次调用现查映射，候选确认时 Bot 已停用/删除也按现状态
    /// 分流；写入方持 workspace_lock，与 bot_update/bot_delete
    /// 落库互斥，不存在查完又被删的窗口。
    fn memory_scope(&self, task: &str) -> Result<MemoryScope> {
        let (repo, bot_id, former_id) = {
            let db = self.db()?;
            let repo: String =
                db.query_row("SELECT repo_id FROM tasks WHERE id=?", [task], |row| {
                    row.get(0)
                })?;
            (
                repo,
                crate::bots::bot_for_task(&db, task)?,
                crate::bots::former_bot_id(&db, task)?,
            )
        };
        Ok(match (bot_id, former_id) {
            (Some(bot_id), _) => MemoryScope::Bot { bot_id, repo },
            (None, Some(bot_id)) => MemoryScope::FormerBot { bot_id, repo },
            (None, None) => MemoryScope::Shared { repo },
        })
    }

    /// 任务绑定的 Bot（现查），供 `/memory` 报告分流。
    pub(super) fn bot_task_id(&self, task: &str) -> Result<Option<String>> {
        crate::bots::bot_for_task(&*self.db()?, task)
    }

    /// 记忆索引相对数据目录的位置，供 `/memory` 报告，不暴露绝对路径。
    /// Bot 任务两种 `project` 取值都落 Bot 作用域（无个人层），
    /// 保证候选确认读取的 `expected` 基线与写入目标一致；
    /// 已删除 Bot 的任务直接拒绝，绝不回退共享路径。
    pub(super) fn memory_location(&self, task: &str, project: bool) -> Result<String> {
        match self.memory_scope(task)? {
            MemoryScope::Shared { repo } => Ok(shared_memory_location(&repo, project)),
            MemoryScope::Bot { bot_id, repo } => self.bot_memory_location(&bot_id, &repo),
            MemoryScope::FormerBot { .. } => anyhow::bail!(FORMER_BOT_MEMORY),
        }
    }

    pub fn memory_status(&self, task: &str, project: bool) -> Result<MemoryStatus> {
        let location = self.memory_location(task, project)?;
        let (bytes, text) = read_index(&safe_path(&self.home, &location)?)?;
        Ok(MemoryStatus {
            location,
            bytes,
            entries: text
                .as_ref()
                .map(|s| s.lines().filter(|line| !line.trim().is_empty()).count()),
            warning: bytes >= 12 * 1024,
            oversized: text.is_none(),
        })
    }

    pub fn memory(&self, task: &str, project: bool) -> Result<String> {
        let location = self.memory_location(task, project)?;
        read_index(&safe_path(&self.home, &location)?)?
            .1
            .context(OVERSIZED)
    }

    pub fn save_memory(
        &self,
        task: &str,
        project: bool,
        expected: &str,
        content: &str,
    ) -> Result<()> {
        let _guard = self.workspace_lock()?;
        self.save_memory_locked(task, project, expected, content, None, &mut None)
    }

    /// `landed_out` receives the landed marker when this attempt lands the
    /// file but fails to commit its events, so the caller can keep it on the
    /// candidate for an idempotent retry.
    fn save_memory_locked(
        &self,
        task: &str,
        project: bool,
        expected: &str,
        content: &str,
        candidate: Option<CandidateSave<'_>>,
        landed_out: &mut Option<LandedMemory>,
    ) -> Result<()> {
        ensure!(self.memory_enabled(task)?, "当前会话记忆已关闭");
        let prefix = if candidate.is_some() { expected } else { "" };
        let separator = if prefix.is_empty() || prefix.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let intended = format!("{prefix}{separator}{content}");
        // 写侧分流（issue #477）：Bot 任务只写 Bot 作用域，
        // 不写个人/项目共享记忆；已删除 Bot 的任务拒绝写入，
        // 唯一例外是候选文本在删除前已落盘（landed 标记）时
        // 允许重试只补记事件，不再写任何新内容（见下方守卫）。
        let (location, former_landed_only) = match self.memory_scope(task)? {
            MemoryScope::Shared { repo } => (shared_memory_location(&repo, project), false),
            MemoryScope::Bot { bot_id, repo } => (self.bot_memory_location(&bot_id, &repo)?, false),
            MemoryScope::FormerBot { bot_id, repo }
                if candidate
                    .as_ref()
                    .is_some_and(|candidate| candidate.landed.is_some()) =>
            {
                crate::bots::validate_bot_id(&bot_id)?;
                let repo_exists: bool = self.db()?.query_row(
                    "SELECT EXISTS(SELECT 1 FROM repositories WHERE id=?1)",
                    [&repo],
                    |row| row.get(0),
                )?;
                ensure!(repo_exists, "仓库不存在");
                (
                    format!("bots/{bot_id}/projects/{repo}/memory/INDEX.md"),
                    true,
                )
            }
            MemoryScope::FormerBot { .. } => anyhow::bail!(FORMER_BOT_MEMORY),
        };
        let path = safe_path(&self.home, &location)?;
        let current = read_index(&path)?.1.context(OVERSIZED)?;
        // The file already holds exactly what this save would write: an
        // earlier attempt persisted it but its event commit failed (the
        // caller may retry with the old baseline, or reload first and retry
        // with the landed content as the baseline, which the marker covers).
        // Only record the missing events; never append the text again.
        let already_landed = (current == intended && current != expected)
            || candidate
                .as_ref()
                .and_then(|candidate| candidate.landed)
                .is_some_and(|landed| {
                    landed.project == project && landed.text == content && landed.content == current
                });
        if already_landed {
            let mut db = self.db()?;
            let tx = db.transaction()?;
            append(
                &tx,
                task,
                "memory.saved",
                json!({"project":project,"location":location}),
            )?;
            if let Some(candidate) = &candidate {
                append(
                    &tx,
                    task,
                    "memory.resolved",
                    json!({"turnId":candidate.turn,"saved":true}),
                )?;
            }
            tx.commit()
                .context("记忆文件已写入，但事件未记录，请直接重试保存，不要重新加载")?;
            self.changed();
            return Ok(());
        }
        // 已删除 Bot 只允许上面的 landed 补记事件路径走到这里
        // 之前返回；文件内容与落盘标记对不上时拒绝任何新写入。
        ensure!(!former_landed_only, "{FORMER_BOT_MEMORY}");
        ensure!(intended.len() <= MEMORY_LIMIT, "记忆索引不能超过 16 KiB");
        ensure!(current == expected, "记忆已在别处修改，请重新加载");
        let parent = path.parent().context("记忆目录无效")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(intended.as_bytes())?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        append(
            &tx,
            task,
            "memory.saved",
            json!({"project":project,"location":location}),
        )?;
        if let Some(candidate) = &candidate {
            append(
                &tx,
                task,
                "memory.resolved",
                json!({"turnId":candidate.turn,"saved":true}),
            )?;
        }
        // An external editor may have changed the file while the transaction
        // was being written; never overwrite that change silently. A tiny
        // window remains between this recheck and the atomic rename: an
        // external edit landing exactly there is still overwritten, because
        // external editors do not take our lock and the rename cannot be
        // made conditional portably.
        ensure!(
            read_index(&path)?.1.context(OVERSIZED)? == expected,
            "记忆已在别处修改，请重新加载"
        );
        file.persist(path)?;
        if candidate.is_some() {
            *landed_out = Some(LandedMemory {
                project,
                text: content.into(),
                content: intended,
            });
        }
        tx.commit()
            .context("记忆文件已写入，但事件未记录，请直接重试保存，不要重新加载")?;
        self.changed();
        Ok(())
    }

    /// Bot 记忆索引路径：`bots/<botId>/projects/<repoId>/memory/INDEX.md`。
    pub(super) fn bot_memory_location(&self, bot_id: &str, repo_id: &str) -> Result<String> {
        crate::bots::bot_memory_location(&*self.db()?, bot_id, repo_id)
    }

    pub(super) fn bot_memory_status_inner(
        &self,
        bot_id: &str,
        repo_id: &str,
    ) -> Result<MemoryStatus> {
        let location = self.bot_memory_location(bot_id, repo_id)?;
        let (bytes, text) = read_index(&safe_path(&self.home, &location)?)?;
        Ok(MemoryStatus {
            location,
            bytes,
            entries: text
                .as_ref()
                .map(|s| s.lines().filter(|line| !line.trim().is_empty()).count()),
            warning: bytes >= 12 * 1024,
            oversized: text.is_none(),
        })
    }

    pub(super) fn bot_memory_inner(&self, bot_id: &str, repo_id: &str) -> Result<String> {
        let location = self.bot_memory_location(bot_id, repo_id)?;
        read_index(&safe_path(&self.home, &location)?)?
            .1
            .context(OVERSIZED)
    }

    /// Bot 记忆写入：沿用 `expected` 乐观并发确认与 16 KiB 上限，
    /// 由用户显式调用，不写入个人共享记忆。
    pub(super) fn bot_save_memory_inner(
        &self,
        bot_id: &str,
        repo_id: &str,
        expected: &str,
        content: &str,
    ) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let location = self.bot_memory_location(bot_id, repo_id)?;
        let path = safe_path(&self.home, &location)?;
        let current = read_index(&path)?.1.context(OVERSIZED)?;
        ensure!(current == expected, "记忆已在别处修改，请重新加载");
        ensure!(content.len() <= MEMORY_LIMIT, "记忆索引不能超过 16 KiB");
        let parent = path.parent().context("记忆目录无效")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(content.as_bytes())?;
        ensure!(
            read_index(&path)?.1.context(OVERSIZED)? == expected,
            "记忆已在别处修改，请重新加载"
        );
        file.persist(path)?;
        self.changed();
        Ok(())
    }

    /// Bot 任务专属记忆上下文：只读取自身 `bots/<id>/projects/<repo>/memory/INDEX.md`，
    /// 不回退到个人共享记忆或项目记忆。
    pub(super) fn bot_memory_context(
        &self,
        bot_id: &str,
        task: &str,
        turn: &str,
        query: &str,
    ) -> Result<String> {
        if !self.memory_enabled(task)? {
            return Ok(String::new());
        }
        let repo_id: String =
            self.db()?
                .query_row("SELECT repo_id FROM tasks WHERE id=?1", [task], |row| {
                    row.get(0)
                })?;
        let location = self.bot_memory_location(bot_id, &repo_id)?;
        let (bytes, text) = read_index(&safe_path(&self.home, &location)?)?;
        let Some(index) = text else {
            self.memory_warning(task, turn, true, &location, bytes)?;
            return Ok(String::new());
        };
        let folded = query.to_ascii_lowercase();
        let query: HashSet<_> = terms(&folded).map(|(_, term)| term).collect();
        if query.is_empty() {
            return Ok(String::new());
        }
        let hits = matches(&index, &query);
        if hits.is_empty() {
            Ok(String::new())
        } else {
            render_hits(&location, &hits)
        }
    }

    pub(super) fn memory_context(&self, task: &str, turn: &str, query: &str) -> Result<String> {
        let (bot_id, former_bot) = {
            let db = self.db()?;
            (
                crate::bots::bot_for_task(&db, task)?,
                crate::bots::former_bot_task(&db, task)?,
            )
        };
        if let Some(bot_id) = bot_id {
            return self.bot_memory_context(&bot_id, task, turn, query);
        }
        // 曾属已删除 Bot 的任务不注入任何记忆（issue #476）：
        // 删除删掉 bot_tasks 映射后，此前会回退注入个人共享
        // +项目记忆，击穿 Bot 记忆隔离契约。
        if former_bot {
            return Ok(String::new());
        }
        if !self.memory_enabled(task)? {
            return Ok(String::new());
        }
        let folded = query.to_ascii_lowercase();
        let query: HashSet<_> = terms(&folded).map(|(_, term)| term).collect();
        for project in [true, false] {
            let location = self.memory_location(task, project)?;
            let (bytes, text) = read_index(&safe_path(&self.home, &location)?)?;
            let Some(index) = text else {
                self.memory_warning(task, turn, project, &location, bytes)?;
                continue;
            };
            if query.is_empty() {
                continue;
            }
            let hits = matches(&index, &query);
            if !hits.is_empty() {
                return render_hits(&location, &hits);
            }
        }
        Ok(String::new())
    }

    fn candidates(&self) -> Result<MutexGuard<'_, HashMap<(String, String), String>>> {
        self.memory_candidates
            .lock()
            .map_err(|_| anyhow::anyhow!("记忆建议锁异常"))
    }

    pub(super) fn suggest_memory(&self, task: &str, turn: &str, text: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        self.check_turn_skills(task, turn, true)?;
        ensure!(
            self.active_turn(task).as_deref() == Some(turn),
            "记忆建议轮次已结束"
        );
        // 停用/已删除 Bot 与「仅讨论」Bot 不产生记忆候选
        // （issue #477/#476/#475）：工具派发层已拒绝，这里在
        // 候选落点再现查兜底，删除/停用竞态下也不留候选。
        {
            let db = self.db()?;
            if let Some((rule, reason)) = crate::bots::dispatch_denial(&db, task)? {
                anyhow::bail!("{reason}（规则 {rule}）");
            }
            if let Some((rule, reason)) = crate::bots::discuss_denial(&db, task)? {
                anyhow::bail!("{reason}（规则 {rule}）");
            }
        }
        ensure!(self.memory_enabled(task)?, "当前会话记忆已关闭");
        ensure!(!text.trim().is_empty(), "记忆建议不能为空");
        ensure!(text.len() <= 4096, "记忆建议不能超过 4096 字节");
        let mut candidates = self.candidates()?;
        prune_candidates(&mut candidates);
        let db = self.db()?;
        // The event outlives the candidate, including if it was already ignored.
        let suggested = event_log::memory_suggested_for_turn(&db, task, turn)?;
        ensure!(!suggested, "每轮只能提议一条记忆");
        append(&db, task, "memory.suggested", json!({"turnId":turn}))?;
        candidates.insert(
            (task.into(), turn.into()),
            encode_candidate(&MemoryCandidate {
                created: candidate_now(),
                text: text.into(),
                landed: None,
            }),
        );
        self.changed();
        Ok(())
    }

    pub fn memory_candidate(&self, task: &str, turn: &str) -> Result<Option<String>> {
        let mut candidates = self.candidates()?;
        prune_candidates(&mut candidates);
        Ok(candidates
            .get(&(task.into(), turn.into()))
            .and_then(|stored| decode_candidate(stored).map(|candidate| candidate.text)))
    }

    pub fn resolve_memory_candidate(
        &self,
        task: &str,
        turn: &str,
        save: Option<MemorySave>,
    ) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let mut candidates = self.candidates()?;
        prune_candidates(&mut candidates);
        let key = (task.into(), turn.into());
        let mut candidate = candidates
            .get(&key)
            .and_then(|stored| decode_candidate(stored))
            .context(EXPIRED)?;
        if let Some(save) = save {
            ensure!(!save.text.trim().is_empty(), "记忆建议不能为空");
            self.check_turn_skills(task, turn, true)?;
            let mut landed_out = None;
            if let Err(err) = self.save_memory_locked(
                task,
                save.project,
                &save.expected,
                &save.text,
                Some(CandidateSave {
                    turn,
                    landed: candidate.landed.as_ref(),
                }),
                &mut landed_out,
            ) {
                // The append reached the file but its events did not commit:
                // keep the marker so a retry only records the events.
                if let Some(landed) = landed_out {
                    candidate.landed = Some(landed);
                    candidates.insert(key, encode_candidate(&candidate));
                }
                return Err(err);
            }
        } else {
            ensure!(
                candidate.landed.is_none(),
                "这条记忆已写入文件，无法忽略，请重新加载后确认"
            );
            self.event(
                task,
                "memory.resolved",
                json!({"turnId":turn,"saved":false}),
            )?;
        }
        candidates.remove(&key);
        Ok(())
    }
}
