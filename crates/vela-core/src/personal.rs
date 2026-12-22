use crate::{append, kernel::TurnBudget, workspace::safe_path, Core};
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
const MEMORY_CANDIDATE_SEPARATOR: char = '\u{1f}';

fn candidate_now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn encode_candidate(text: &str) -> String {
    format!("{}{}{}", candidate_now(), MEMORY_CANDIDATE_SEPARATOR, text)
}

fn decode_candidate(stored: &str) -> Option<(u128, &str)> {
    let (stamp, text) = stored.split_once(MEMORY_CANDIDATE_SEPARATOR)?;
    Some((stamp.parse().ok()?, text))
}

fn prune_candidates(candidates: &mut HashMap<(String, String), String>) {
    let now = candidate_now();
    let ttl = MEMORY_CANDIDATE_TTL.as_millis();
    candidates.retain(|_, stored| match decode_candidate(stored) {
        Some((created, _)) => now.saturating_sub(created) <= ttl,
        None => false,
    });
    let excess = candidates.len().saturating_sub(MAX_MEMORY_CANDIDATES);
    if excess == 0 {
        return;
    }
    let mut oldest: Vec<_> = candidates
        .iter()
        .filter_map(|(key, stored)| {
            decode_candidate(stored).map(|(created, _)| (created, key.clone()))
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
    let mut out = String::from("\n\n记忆（仅参考）：");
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
    let rates = env::var_os("VELA_USD_PER_MILLION")
        .map(|raw| raw.to_string_lossy().into_owned());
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
    let limit = env::var_os("VELA_TASK_BUDGET_USD")
        .map(|raw| raw.to_string_lossy().into_owned());
    let rates = env::var_os("VELA_USD_PER_MILLION")
        .map(|raw| raw.to_string_lossy().into_owned());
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
    // Past turns with unknown cost (no price then, or estimated usage) were
    // recorded as 0, so the ledger total understates real spending and the
    // budget cannot be verified for this task.
    let unknown: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE task_id=? AND kind='kernel.usage' \
         AND json_extract(payload_json,'$.estimatedCostUsd') IS NULL \
         AND coalesce(json_extract(payload_json,'$.input'),0) \
           + coalesce(json_extract(payload_json,'$.output'),0) > 0)",
        [task],
        |row| row.get(0),
    )?;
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
        let mut timeline = db.prepare("SELECT strftime('%H:%M',e.created_at/1000,'unixepoch','localtime'),t.title,e.kind,coalesce(json_extract(e.payload_json,'$.decision'),json_extract(e.payload_json,'$.status'),json_extract(e.payload_json,'$.nextState'),json_extract(e.payload_json,'$.action'),json_extract(e.payload_json,'$.branch'),'') FROM events e JOIN tasks t ON t.id=e.task_id WHERE date(e.created_at/1000,'unixepoch','localtime')=date('now','localtime') AND e.kind IN ('permission.decision','git.committed','git.pushed','verify.result','review.result','task.state_changed') ORDER BY e.seq DESC LIMIT 80")?;
        let lines = timeline
            .query_map([], |row| {
                Ok(format!(
                    "{}  {} · {}  {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut ledger = db.prepare("SELECT t.title,t.engine_id,json_extract(e.payload_json,'$.source') source,sum(json_extract(e.payload_json,'$.input')),sum(json_extract(e.payload_json,'$.cached')),sum(json_extract(e.payload_json,'$.output')),CASE WHEN count(*)=count(json_extract(e.payload_json,'$.estimatedCostUsd')) THEN sum(json_extract(e.payload_json,'$.estimatedCostUsd')) END FROM events e JOIN tasks t ON t.id=e.task_id WHERE e.kind='kernel.usage' AND date(e.created_at/1000,'unixepoch','localtime')=date('now','localtime') GROUP BY t.id,t.engine_id,source ORDER BY max(e.seq) DESC LIMIT 100")?;
        let usage = ledger
            .query_map([], |row| {
                let input: u64 = row.get(3)?;
                let cached: u64 = row.get(4)?;
                let price = row
                    .get::<_, Option<f64>>(6)?
                    .map(|amount| format!("${amount:.6}"))
                    .unwrap_or_else(|| "费用未知".into());
                let ratio = if input == 0 {
                    "—".into()
                } else {
                    format!("{:.1}%", cached as f64 * 100. / input as f64)
                };
                Ok(format!(
                    "{} / {} · {}\n新输入 {} · 缓存 {cached} ({ratio}) · 输出 {} · {price}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    input.saturating_sub(cached),
                    row.get::<_, u64>(5)?
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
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
        Ok(self.db()?.query_row("SELECT memory_capture_on AND EXISTS(SELECT 1 FROM events WHERE task_id=?1 AND kind='memory.switch') FROM sessions WHERE task_id=?1", [task], |row| row.get(0))?)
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

    /// 记忆索引相对 `~/.vela` 的位置，供 `/memory` 报告，不暴露绝对路径。
    pub(super) fn memory_location(&self, task: &str, project: bool) -> Result<String> {
        let repo: String =
            self.db()?
                .query_row("SELECT repo_id FROM tasks WHERE id=?", [task], |row| {
                    row.get(0)
                })?;
        Ok(if project {
            format!("projects/{repo}/memory/INDEX.md")
        } else {
            "memory/INDEX.md".into()
        })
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
        self.save_memory_locked(task, project, expected, content, None)
    }

    fn save_memory_locked(
        &self,
        task: &str,
        project: bool,
        expected: &str,
        content: &str,
        candidate: Option<&str>,
    ) -> Result<()> {
        ensure!(self.memory_enabled(task)?, "当前会话记忆已关闭");
        let prefix = if candidate.is_some() { expected } else { "" };
        let separator = if prefix.is_empty() || prefix.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        ensure!(
            prefix.len() + separator.len() + content.len() <= MEMORY_LIMIT,
            "记忆索引不能超过 16 KiB"
        );
        let path = safe_path(&self.home, &self.memory_location(task, project)?)?;
        ensure!(
            read_index(&path)?.1.context(OVERSIZED)? == expected,
            "记忆已在别处修改，请重新加载"
        );
        let parent = path.parent().context("记忆目录无效")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(prefix.as_bytes())?;
        file.write_all(separator.as_bytes())?;
        file.write_all(content.as_bytes())?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        append(&tx, task, "memory.saved", json!({"project":project}))?;
        if let Some(turn) = candidate {
            append(
                &tx,
                task,
                "memory.resolved",
                json!({"turnId":turn,"saved":true}),
            )?;
        }
        // An external editor may have changed the file while the transaction
        // was being written; never overwrite that change silently.
        ensure!(
            read_index(&path)?.1.context(OVERSIZED)? == expected,
            "记忆已在别处修改，请重新加载"
        );
        file.persist(path)?;
        tx.commit()
            .context("记忆文件已写入，但事件未记录，请重新加载后重试")?;
        self.changed();
        Ok(())
    }

    pub(super) fn memory_context(&self, task: &str, turn: &str, query: &str) -> Result<String> {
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
        ensure!(self.memory_enabled(task)?, "当前会话记忆已关闭");
        ensure!(!text.trim().is_empty(), "记忆建议不能为空");
        ensure!(text.len() <= 4096, "记忆建议不能超过 4096 字节");
        let mut candidates = self.candidates()?;
        prune_candidates(&mut candidates);
        let db = self.db()?;
        // The event outlives the candidate, including if it was already ignored.
        let suggested: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE task_id=?1 AND kind='memory.suggested'
             AND json_extract(payload_json,'$.turnId')=?2)",
            (task, turn),
            |row| row.get(0),
        )?;
        ensure!(!suggested, "每轮只能提议一条记忆");
        append(&db, task, "memory.suggested", json!({"turnId":turn}))?;
        candidates.insert((task.into(), turn.into()), encode_candidate(text));
        self.changed();
        Ok(())
    }

    pub fn memory_candidate(&self, task: &str, turn: &str) -> Result<Option<String>> {
        let mut candidates = self.candidates()?;
        prune_candidates(&mut candidates);
        Ok(candidates
            .get(&(task.into(), turn.into()))
            .and_then(|stored| decode_candidate(stored).map(|(_, text)| text.to_owned())))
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
        ensure!(candidates.contains_key(&key), EXPIRED);
        if let Some(save) = save {
            ensure!(!save.text.trim().is_empty(), "记忆建议不能为空");
            self.check_turn_skills(task, turn, true)?;
            self.save_memory_locked(task, save.project, &save.expected, &save.text, Some(turn))?;
        } else {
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
