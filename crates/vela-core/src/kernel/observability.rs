//! Tool-result observability: `truncated` detection and `durationMs`
//! percentile stats for the existing `tool.call` / `tool.result` events.
//! No new event kind is introduced; payloads only gain additive fields.

use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};

/// Most recent `tool.result` samples considered for `/status` percentiles.
pub(super) const DURATION_SAMPLE_CAP: i64 = 1000;

// Caps applied inside tools (see `run_tool`); mirrored here only to detect
// results that hit them. Tool behavior and result contents are unchanged.
const READ_FILE_TEXT_CAP_CHARS: usize = 100_000;
const LIST_CAP: usize = 1000;

/// Whether a tool result was cut short anywhere observable at the event
/// layer:
///
/// - the result itself carries `"truncated": true` (e.g. `vela_diff`'s
///   256 KiB cap), or
/// - `outputPreview` was cut to fit the event payload (`preview_cut`), or
/// - the result sits exactly at a known in-tool cap (`read_file` text at
///   100k chars, `glob`/`grep` lists at 1000 entries). Exactly-at-cap is
///   reported as truncated: it is indistinguishable from capped without
///   changing tool behavior, and erring toward "may be incomplete" is the
///   safer signal for observability.
pub(super) fn result_truncated(name: &str, result: Option<&Value>, preview_cut: bool) -> bool {
    if preview_cut {
        return true;
    }
    let Some(value) = result else {
        return false;
    };
    if value.get("truncated").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    match name {
        "read_file" => value
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.chars().count() >= READ_FILE_TEXT_CAP_CHARS),
        "glob" => value
            .get("files")
            .and_then(Value::as_array)
            .is_some_and(|files| files.len() >= LIST_CAP),
        "grep" => value
            .get("matches")
            .and_then(Value::as_array)
            .is_some_and(|matches| matches.len() >= LIST_CAP),
        _ => false,
    }
}

/// Percentile summary over `durationMs` samples, using the nearest-rank
/// method: for percentile `p` over `n` sorted samples, the value at
/// 1-based rank `ceil(p / 100 * n)`. Returns `None` for no samples.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DurationStats {
    pub count: usize,
    pub p50: u64,
    pub p95: u64,
    pub p99: u64,
    pub max: u64,
}

pub(super) fn duration_stats(samples: &[u64]) -> Option<DurationStats> {
    if samples.is_empty() {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let percentile = |p: usize| {
        // Nearest rank, clamped into [1, n]; p in 1..=100 here.
        let rank = (p * sorted.len()).div_ceil(100).clamp(1, sorted.len());
        sorted[rank - 1]
    };
    Some(DurationStats {
        count: sorted.len(),
        p50: percentile(50),
        p95: percentile(95),
        p99: percentile(99),
        max: *sorted.last().expect("non-empty checked above"),
    })
}

/// `toolDurations` value for `/status`: stats over this task's most recent
/// `tool.result` events (capped at [`DURATION_SAMPLE_CAP`]), or `null`
/// when the task has no tool results yet.
pub(super) fn tool_durations(db: &Connection, task_id: &str) -> Result<Value> {
    let mut stmt = db.prepare(
        "SELECT json_extract(payload_json,'$.durationMs')
         FROM events WHERE task_id=?1 AND kind='tool.result'
         ORDER BY seq DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(rusqlite::params![task_id, DURATION_SAMPLE_CAP], |row| {
        Ok(row.get::<_, Option<i64>>(0)?.unwrap_or_default().max(0) as u64)
    })?;
    let samples = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(match duration_stats(&samples) {
        Some(stats) => json!({
            "count": stats.count,
            "p50Ms": stats.p50,
            "p95Ms": stats.p95,
            "p99Ms": stats.p99,
            "maxMs": stats.max,
        }),
        None => Value::Null,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_stats_empty_is_none() {
        assert_eq!(duration_stats(&[]), None);
    }

    #[test]
    fn duration_stats_single_sample() {
        assert_eq!(
            duration_stats(&[42]),
            Some(DurationStats {
                count: 1,
                p50: 42,
                p95: 42,
                p99: 42,
                max: 42,
            })
        );
    }

    #[test]
    fn duration_stats_nearest_rank_known_distribution() {
        // 1..=100: nearest-rank p50 = 50th, p95 = 95th, p99 = 99th value.
        let samples: Vec<u64> = (1..=100).collect();
        assert_eq!(
            duration_stats(&samples),
            Some(DurationStats {
                count: 100,
                p50: 50,
                p95: 95,
                p99: 99,
                max: 100,
            })
        );
    }

    #[test]
    fn duration_stats_unsorted_input_and_small_n() {
        // Sorted: [10, 20, 30, 40]; p50 rank ceil(0.5*4)=2 -> 20,
        // p95/p99 rank ceil(0.95*4)=4 -> 40.
        assert_eq!(
            duration_stats(&[40, 10, 30, 20]),
            Some(DurationStats {
                count: 4,
                p50: 20,
                p95: 40,
                p99: 40,
                max: 40,
            })
        );
    }

    #[test]
    fn truncated_from_result_flag() {
        assert!(result_truncated(
            "vela_diff",
            Some(&json!({"diff": "x", "truncated": true})),
            false
        ));
        assert!(!result_truncated(
            "vela_diff",
            Some(&json!({"diff": "x", "truncated": false})),
            false
        ));
    }

    #[test]
    fn truncated_from_preview_cut() {
        assert!(result_truncated(
            "vela_tasks",
            Some(&json!({"tasks": []})),
            true
        ));
        // Error path: no result value, preview not cut.
        assert!(!result_truncated("read_file", None, false));
    }

    #[test]
    fn truncated_from_in_tool_caps() {
        let at_cap_text = "a".repeat(READ_FILE_TEXT_CAP_CHARS);
        assert!(result_truncated(
            "read_file",
            Some(&json!({"text": at_cap_text})),
            false
        ));
        assert!(!result_truncated(
            "read_file",
            Some(&json!({"text": "short"})),
            false
        ));
        let files: Vec<Value> = (0..LIST_CAP).map(|i| json!(format!("f{i}"))).collect();
        assert!(result_truncated(
            "glob",
            Some(&json!({"files": files})),
            false
        ));
        assert!(!result_truncated(
            "grep",
            Some(&json!({"matches": [{"path": "a", "hits": 1}]})),
            false
        ));
        // Same shape from an unrelated tool is not a known cap.
        let matches: Vec<Value> = (0..LIST_CAP).map(|_| json!({})).collect();
        assert!(!result_truncated(
            "mcp_call",
            Some(&json!({"matches": matches})),
            false
        ));
    }
}
