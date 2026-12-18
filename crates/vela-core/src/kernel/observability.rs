//! Tool-result observability for the existing `tool.call` / `tool.result`
//! events. No new event kind is introduced; payloads only gain additive
//! fields.
//!
//! Two distinct truncation signals, never conflated:
//!
//! - `truncated` is result-level only: the result the model received
//!   actually lost content to an in-tool cap. Exactly at a cap is not
//!   truncation.
//! - `previewTruncated` is event-level only: `outputPreview` was cut to
//!   fit the event payload while the model still received the complete
//!   result. A preview of exactly [`PREVIEW_CAP_CHARS`] chars is not cut.

use anyhow::Result;
use rusqlite::Connection;
use serde_json::{json, Value};

/// Most recent valid `tool.result` samples considered for `/status`
/// percentiles. Surfaced in the payload as `sampleCap`, with `sampled`
/// set when older samples exist beyond the cap.
pub(super) const DURATION_SAMPLE_CAP: i64 = 1000;

/// `outputPreview` length cap, in chars (not bytes).
pub(super) const PREVIEW_CAP_CHARS: usize = 1000;

/// Caliber of the `/status` duration percentiles, surfaced verbatim in the
/// payload: samples aggregate across all tools (not per-tool) and include
/// human approval wait for tools that request it (`write_file`,
/// `mcp_call`, ACP permission requests), because `durationMs` is measured
/// around the whole call and no approval-wait interval is recorded
/// separately. Missing or zero `durationMs` (e.g. an ACP result whose
/// start was never observed) is excluded from the samples.
pub(super) const DURATION_CALIBER: &str =
    "all tools aggregated; includes human approval wait; missing/zero durationMs excluded";

/// Result-level truncation: the tool itself reports `"truncated": true`
/// in its result. Every producer that can lose content sets that field at
/// the point of loss, so each source is genuinely reachable in production
/// and exactly-at-cap stays `false`:
///
/// - `read_file`: file text longer than 100_000 chars (`run_tool`),
/// - `glob`: more than 1000 matching files (`run_tool`),
/// - `grep`: more than 1000 matching files, or a scanned file with more
///   than 2000 lines so scanning stopped before EOF and further matches
///   are possible (`run_tool`),
/// - `vela_diff`: diff longer than 256 KiB (`Turn::vela_tool`).
///
/// Tools with no cap (`write_file`, `vela_tasks`, ...) and failed calls
/// report `false`. An external result (`mcp_call`) that carries its own
/// top-level `"truncated": true` is taken at face value.
pub(super) fn result_truncated(result: Option<&Value>) -> bool {
    result
        .and_then(|value| value.get("truncated"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// `outputPreview` for a successful result plus whether it was cut.
/// The preview is the serialized result capped at [`PREVIEW_CAP_CHARS`]
/// chars; a serialized result of exactly that length is complete.
pub(super) fn output_preview(result: &Value) -> (String, bool) {
    let serialized = result.to_string();
    let preview_truncated = serialized.chars().count() > PREVIEW_CAP_CHARS;
    (
        serialized.chars().take(PREVIEW_CAP_CHARS).collect(),
        preview_truncated,
    )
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

/// `toolDurations` value for `/status`: percentile stats over this task's
/// most recent valid `tool.result` durations (see [`DURATION_CALIBER`]
/// for the caliber and [`DURATION_SAMPLE_CAP`] for the sampling cap).
/// Always an object: with no samples, `count` is 0 and each percentile
/// field is `null`.
pub(super) fn tool_durations(db: &Connection, task_id: &str) -> Result<Value> {
    // Fetch one past the cap so `sampled` reports whether older valid
    // samples were left out; exactly at the cap is not sampled.
    // Missing/zero/negative durations are excluded in SQL so they neither
    // drag the percentiles nor consume cap slots.
    let mut stmt = db.prepare(
        "SELECT CAST(json_extract(payload_json,'$.durationMs') AS INTEGER)
         FROM events WHERE task_id=?1 AND kind='tool.result'
           AND CAST(json_extract(payload_json,'$.durationMs') AS INTEGER) > 0
         ORDER BY seq DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(
        rusqlite::params![task_id, DURATION_SAMPLE_CAP + 1],
        |row| row.get::<_, i64>(0),
    )?;
    let mut samples = rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|value| value as u64)
        .collect::<Vec<_>>();
    let sampled = samples.len() as i64 > DURATION_SAMPLE_CAP;
    samples.truncate(DURATION_SAMPLE_CAP as usize);
    let stats = duration_stats(&samples);
    let field = |pick: fn(&DurationStats) -> u64| match &stats {
        Some(stats) => json!(pick(stats)),
        None => Value::Null,
    };
    Ok(json!({
        "count": samples.len(),
        "p50Ms": field(|stats| stats.p50),
        "p95Ms": field(|stats| stats.p95),
        "p99Ms": field(|stats| stats.p99),
        "maxMs": field(|stats| stats.max),
        "sampleCap": DURATION_SAMPLE_CAP,
        "sampled": sampled,
        "caliber": DURATION_CALIBER,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
    fn truncated_is_result_level_only() {
        assert!(result_truncated(Some(
            &json!({"diff": "x", "truncated": true})
        )));
        assert!(!result_truncated(Some(
            &json!({"diff": "x", "truncated": false})
        )));
        // No self-report, no truncation — however large the result is.
        assert!(!result_truncated(Some(
            &json!({"text": "a".repeat(200_000)})
        )));
        // Error path: no result value.
        assert!(!result_truncated(None));
    }

    #[test]
    fn complete_2000_char_result_is_preview_truncated_not_truncated() {
        // A complete 2000-char read_file result: the model lost nothing,
        // only the event preview is cut.
        let result = json!({"text": "a".repeat(2000), "truncated": false});
        assert!(!result_truncated(Some(&result)));
        let (preview, preview_truncated) = output_preview(&result);
        assert!(preview_truncated);
        assert_eq!(preview.chars().count(), PREVIEW_CAP_CHARS);
    }

    #[test]
    fn preview_exactly_at_limit_is_not_cut() {
        // Serialized form of exactly PREVIEW_CAP_CHARS chars.
        let overhead = json!({"text": ""}).to_string().chars().count();
        let result = json!({"text": "a".repeat(PREVIEW_CAP_CHARS - overhead)});
        assert_eq!(result.to_string().chars().count(), PREVIEW_CAP_CHARS);
        let (preview, preview_truncated) = output_preview(&result);
        assert!(!preview_truncated);
        assert_eq!(preview, result.to_string());
        assert!(!result_truncated(Some(&result)));
    }

    #[test]
    fn preview_cut_is_char_based_for_multibyte() {
        let result = json!({"text": "月".repeat(PREVIEW_CAP_CHARS)});
        let (preview, preview_truncated) = output_preview(&result);
        assert!(preview_truncated);
        assert_eq!(preview.chars().count(), PREVIEW_CAP_CHARS);
        // Exactly at the cap in multibyte chars: not cut, not corrupted.
        let overhead = json!({"text": ""}).to_string().chars().count();
        let exact = json!({"text": "月".repeat(PREVIEW_CAP_CHARS - overhead)});
        let (preview, preview_truncated) = output_preview(&exact);
        assert!(!preview_truncated);
        assert_eq!(preview, exact.to_string());
    }

    #[test]
    fn read_file_cap_is_result_level_and_exactly_at_cap_is_complete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.txt");
        fs::write(&path, "a".repeat(100_000)).unwrap();
        let result = super::super::run_tool(dir.path(), "read_file", &json!({"path": "big.txt"}))
            .unwrap();
        assert_eq!(result["text"].as_str().unwrap().chars().count(), 100_000);
        assert_eq!(result["truncated"], false);
        assert!(!result_truncated(Some(&result)));

        fs::write(&path, "a".repeat(100_001)).unwrap();
        let result = super::super::run_tool(dir.path(), "read_file", &json!({"path": "big.txt"}))
            .unwrap();
        assert_eq!(result["text"].as_str().unwrap().chars().count(), 100_000);
        assert_eq!(result["truncated"], true);
        assert!(result_truncated(Some(&result)));
    }

    #[test]
    fn glob_and_grep_list_caps_are_result_level_and_exactly_at_cap_is_complete() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..=1000 {
            fs::write(dir.path().join(format!("f{i:04}.txt")), "probe\n").unwrap();
        }
        let glob =
            super::super::run_tool(dir.path(), "glob", &json!({"pattern": "*.txt"})).unwrap();
        assert_eq!(glob["files"].as_array().unwrap().len(), 1000);
        assert_eq!(glob["truncated"], true);
        assert!(result_truncated(Some(&glob)));
        let grep = super::super::run_tool(dir.path(), "grep", &json!({"query": "probe"})).unwrap();
        assert_eq!(grep["matches"].as_array().unwrap().len(), 1000);
        assert_eq!(grep["truncated"], true);
        assert!(result_truncated(Some(&grep)));

        fs::remove_file(dir.path().join("f1000.txt")).unwrap();
        let glob =
            super::super::run_tool(dir.path(), "glob", &json!({"pattern": "*.txt"})).unwrap();
        assert_eq!(glob["files"].as_array().unwrap().len(), 1000);
        assert_eq!(glob["truncated"], false);
        let grep = super::super::run_tool(dir.path(), "grep", &json!({"query": "probe"})).unwrap();
        assert_eq!(grep["matches"].as_array().unwrap().len(), 1000);
        assert_eq!(grep["truncated"], false);
    }

    #[test]
    fn grep_line_limit_reports_result_truncation() {
        let dir = tempfile::tempdir().unwrap();
        // Match only past the 2000-line scan limit: missed, so truncated.
        let mut lines = vec!["filler"; 2000];
        lines.push("probe");
        fs::write(dir.path().join("long.txt"), lines.join("\n")).unwrap();
        let grep = super::super::run_tool(dir.path(), "grep", &json!({"query": "probe"})).unwrap();
        assert_eq!(grep["matches"], json!([]));
        assert_eq!(grep["truncated"], true);
        assert!(result_truncated(Some(&grep)));

        // Scanning stopped before EOF: further matches are possible even
        // when none exist past the limit, so still truncated.
        fs::write(dir.path().join("long.txt"), vec!["filler"; 2001].join("\n")).unwrap();
        let grep = super::super::run_tool(dir.path(), "grep", &json!({"query": "probe"})).unwrap();
        assert_eq!(grep["truncated"], true);

        // Exactly 2000 lines is scanned in full: not truncated.
        let mut lines = vec!["filler"; 1999];
        lines.push("probe");
        fs::write(dir.path().join("long.txt"), lines.join("\n")).unwrap();
        let grep = super::super::run_tool(dir.path(), "grep", &json!({"query": "probe"})).unwrap();
        assert_eq!(grep["matches"][0]["hits"], 1);
        assert_eq!(grep["truncated"], false);
    }

    fn events_db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE events (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT,
                 task_id TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 payload_json TEXT NOT NULL
             );",
        )
        .unwrap();
        db
    }

    fn insert_result(db: &Connection, task: &str, payload: Value) {
        db.execute(
            "INSERT INTO events(task_id, kind, payload_json) VALUES (?1, 'tool.result', ?2)",
            rusqlite::params![task, payload.to_string()],
        )
        .unwrap();
    }

    #[test]
    fn tool_durations_empty_state_is_object_with_null_percentiles() {
        let db = events_db();
        let value = tool_durations(&db, "task").unwrap();
        assert_eq!(value["count"], 0);
        assert_eq!(value["p50Ms"], Value::Null);
        assert_eq!(value["p95Ms"], Value::Null);
        assert_eq!(value["p99Ms"], Value::Null);
        assert_eq!(value["maxMs"], Value::Null);
        assert_eq!(value["sampleCap"], DURATION_SAMPLE_CAP);
        assert_eq!(value["sampled"], false);
        assert_eq!(value["caliber"], DURATION_CALIBER);
    }

    #[test]
    fn tool_durations_excludes_missing_and_zero_durations() {
        let db = events_db();
        insert_result(&db, "task", json!({"status": "completed"}));
        insert_result(&db, "task", json!({"durationMs": 0}));
        insert_result(&db, "task", json!({"durationMs": -5}));
        insert_result(&db, "task", json!({"durationMs": 10}));
        insert_result(&db, "task", json!({"durationMs": 30}));
        insert_result(&db, "other", json!({"durationMs": 999}));
        let value = tool_durations(&db, "task").unwrap();
        assert_eq!(value["count"], 2);
        assert_eq!(value["p50Ms"], 10);
        assert_eq!(value["maxMs"], 30);
        assert_eq!(value["sampled"], false);
    }

    #[test]
    fn tool_durations_sample_cap_boundary_1000_and_1001() {
        let db = events_db();
        // Oldest sample is an outlier; once past the cap it must drop out.
        insert_result(&db, "task", json!({"durationMs": 999_999}));
        for _ in 1..DURATION_SAMPLE_CAP {
            insert_result(&db, "task", json!({"durationMs": 10}));
        }
        // Exactly at the cap: all samples counted, not sampled.
        let value = tool_durations(&db, "task").unwrap();
        assert_eq!(value["count"], DURATION_SAMPLE_CAP);
        assert_eq!(value["maxMs"], 999_999);
        assert_eq!(value["sampled"], false);

        // One more: count stays at the cap, oldest drops, sampled is set.
        insert_result(&db, "task", json!({"durationMs": 10}));
        let value = tool_durations(&db, "task").unwrap();
        assert_eq!(value["count"], DURATION_SAMPLE_CAP);
        assert_eq!(value["maxMs"], 10);
        assert_eq!(value["sampled"], true);
    }
}
