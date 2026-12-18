use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub struct Check {
    name: String,
    state: String,
}

#[derive(Serialize)]
pub struct PullChecks {
    number: u32,
    title: String,
    state: &'static str,
    head: String,
    checks: Vec<Check>,
    truncated: bool,
}

#[derive(Deserialize)]
struct Pull {
    title: String,
    state: String,
    draft: bool,
    merged: bool,
    head: Head,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

#[derive(Deserialize)]
struct Runs {
    total_count: usize,
    check_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    name: String,
    status: String,
    conclusion: Option<String>,
}

#[derive(Deserialize)]
struct Statuses {
    total_count: usize,
    statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
}

fn target(url: &str) -> Result<(&str, &str, u32), String> {
    const INVALID: &str = "请输入标准 GitHub PR 链接：https://github.com/owner/repo/pull/123";
    fn slug(value: &str, dot: bool) -> bool {
        !value.is_empty()
            && value.len() <= 100
            && !matches!(value, "." | "..")
            && value.bytes().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_') || (dot && c == b'.')
            })
    }
    let url = url
        .trim()
        .strip_prefix("https://github.com/")
        .ok_or(INVALID)?;
    let parts: Vec<_> = url.strip_suffix('/').unwrap_or(url).split('/').collect();
    match parts.as_slice() {
        [owner, repo, "pull", number]
            if slug(owner, false)
                && slug(repo, true)
                && !number.is_empty()
                && number.bytes().all(|c| c.is_ascii_digit()) =>
        {
            let number = number
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(INVALID)?;
            Ok((owner, repo, number))
        }
        _ => Err(INVALID.to_string()),
    }
}

fn decode<T: serde::de::DeserializeOwned>(body: &str) -> Result<T, String> {
    serde_json::from_str(body).map_err(|_| "GitHub 返回了无法识别的数据。".to_string())
}

fn query(
    url: &str,
    mut get: impl FnMut(&str) -> Result<String, String>,
) -> Result<PullChecks, String> {
    let (owner, repo, number) = target(url)?;
    let root = format!("https://api.github.com/repos/{owner}/{repo}");
    let pull: Pull =
        decode(&get(&format!("{root}/pulls/{number}")).map_err(|err| format!("PR：{err}"))?)?;
    let head = pull.head.sha;
    if head.len() != 40 || !head.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("GitHub 未返回有效的 PR 提交。".into());
    }
    let state = match (pull.merged, pull.state.as_str(), pull.draft) {
        (true, _, _) => "merged",
        (_, "closed", _) => "closed",
        (_, "open", true) => "draft",
        (_, "open", false) => "open",
        _ => return Err("GitHub 未返回可识别的 PR 状态。".into()),
    };
    let runs: Runs = decode(&get(&format!(
        "{root}/commits/{head}/check-runs?per_page=100"
    ))?)?;
    let statuses: Statuses = decode(&get(&format!("{root}/commits/{head}/status?per_page=100"))?)?;
    let truncated =
        runs.total_count > runs.check_runs.len() || statuses.total_count > statuses.statuses.len();
    let mut checks: Vec<_> = runs
        .check_runs
        .into_iter()
        .map(|run| Check {
            name: run.name,
            state: run.conclusion.unwrap_or(run.status),
        })
        .collect();
    checks.extend(statuses.statuses.into_iter().map(|status| Check {
        name: status.context,
        state: status.state,
    }));
    Ok(PullChecks {
        number,
        title: pull.title,
        state,
        head,
        checks,
        truncated,
    })
}

#[cfg(target_os = "windows")]
fn get_public(url: &str) -> Result<String, String> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, process::CommandExt},
        path::PathBuf,
        process::Command,
    };

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    let mut buffer = [0u16; 1024];
    // Windows owns this path; do not trust PATH or a repository-provided executable.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err("无法定位 Windows 系统 curl。".into());
    }
    let curl = PathBuf::from(OsString::from_wide(&buffer[..length])).join("curl.exe");
    let result = Command::new(curl)
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .env_clear()
        // -q must come first: never read curlrc or implicitly use tokens or proxies.
        .args([
            "-q",
            "--silent",
            "--proto",
            "=https",
            "--connect-timeout",
            "4",
            "--max-time",
            "8",
            "--max-filesize",
            "2097152",
            "--globoff",
            "--header",
            "Accept: application/vnd.github+json",
            "--header",
            "X-GitHub-Api-Version: 2022-11-28",
            "--user-agent",
            "Vela",
            "--write-out",
            "\n%{http_code}",
            "--url",
            url,
        ])
        .output()
        .map_err(|_| "无法启动 Windows 系统 curl。".to_string())?;
    if !result.status.success() {
        return Err("无法连接 GitHub，或响应超出限制。请稍后重试。".into());
    }
    decode_response(&String::from_utf8_lossy(&result.stdout)).map(str::to_owned)
}

#[cfg(any(target_os = "windows", test))]
fn decode_response(raw: &str) -> Result<&str, String> {
    match raw.rsplit_once('\n') {
        Some((body, "200")) => Ok(body),
        Some((_, "404")) => Err("未找到公开记录；请确认链接和仓库可见性。".into()),
        Some((_, "403" | "429")) => Err("GitHub 拒绝了查询或已达到公开查询频率限制。".into()),
        _ => Err("GitHub 查询失败，请稍后重试。".into()),
    }
}

#[cfg(not(target_os = "windows"))]
fn get_public(_url: &str) -> Result<String, String> {
    Err("当前系统不支持此 GitHub 查询。".into())
}

#[tauri::command]
pub async fn vela_github_pr_checks(url: String) -> Result<PullChecks, String> {
    tauri::async_runtime::spawn_blocking(move || query(&url, get_public))
        .await
        .map_err(|_| "GitHub 查询未完成。".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_noncanonical_urls_without_requesting_anything() {
        for url in [
            "https://example.com/org/repo/pull/1",
            "https://github.com@evil.test/org/repo/pull/1",
            "https://github.com/org/repo/pull/1?token=private",
            "https://github.com/org/repo/pull/1#secret",
            "https://github.com/org/%2e%2e/pull/1",
            "https://github.com/org/repo/pull/0",
        ] {
            assert!(query(url, |_| panic!("invalid URL must not reach transport")).is_err());
        }
    }

    #[test]
    fn queries_both_ci_sources_for_the_exact_pr_head() {
        let sha = "a".repeat(40);
        let mut requests = Vec::new();
        let result = query("https://github.com/Org/Repo.js/pull/1", |url| {
            requests.push(url.to_string());
            Ok(match requests.len() {
                1 => format!(r#"{{"title":"test","state":"open","draft":true,"merged":false,"head":{{"sha":"{sha}"}}}}"#),
                2 => r#"{"total_count":2,"check_runs":[{"name":"Build","status":"completed","conclusion":"success"}]}"#.into(),
                3 => r#"{"total_count":1,"statuses":[{"context":"Legacy","state":"pending"}]}"#.into(),
                _ => panic!("unexpected request"),
            })
        }).unwrap();
        let root = "https://api.github.com/repos/Org/Repo.js";
        assert_eq!(
            requests,
            [
                format!("{root}/pulls/1"),
                format!("{root}/commits/{sha}/check-runs?per_page=100"),
                format!("{root}/commits/{sha}/status?per_page=100"),
            ]
        );
        assert_eq!(result.state, "draft");
        assert_eq!(result.checks[0].state, "success");
        assert_eq!(result.checks[1].state, "pending");
        assert!(result.truncated);
    }

    #[test]
    fn empty_checks_are_not_a_pass_and_http_failures_are_explicit() {
        let sha = "a".repeat(40);
        let result = query("https://github.com/org/repo/pull/1", |url| {
            Ok(if url.ends_with("/pulls/1") {
                format!(r#"{{"title":"test","state":"closed","draft":false,"merged":true,"head":{{"sha":"{sha}"}}}}"#)
            } else if url.contains("/check-runs") {
                r#"{"total_count":0,"check_runs":[]}"#.into()
            } else {
                r#"{"total_count":0,"statuses":[]}"#.into()
            })
        }).unwrap();
        assert!(result.checks.is_empty());
        assert!(!result.truncated);
        assert_eq!(result.state, "merged");
        assert!(decode_response("private body\n404")
            .unwrap_err()
            .contains("未找到"));
        assert!(decode_response("private body\n429")
            .unwrap_err()
            .contains("频率限制"));
        assert!(decode_response("private body\n302").is_err());
    }
}
