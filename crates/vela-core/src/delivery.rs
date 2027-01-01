use crate::workspace::git;
use crate::{
    jobs, kernel,
    turn_lifecycle::{cancel_channel, CancelSignal},
    workspace, Core, Task,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{fs, sync::Arc, time::Duration};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightWorkingTree {
    Clean,
    Dirty,
    Unknown,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightWorkingTreeReason {
    FilterConfiguration,
    Submodule,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationPreflight {
    pub task: String,
    pub worktree_branch: String,
    pub target_branch: Option<String>,
    pub working_tree: PreflightWorkingTree,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_tree_reason: Option<PreflightWorkingTreeReason>,
    pub independent_commits: Option<bool>,
    pub verification_configured: bool,
    pub ready: bool,
}

pub(crate) fn integration_steps(config: &workspace::Config) -> Result<&[workspace::Step]> {
    let steps = config
        .verify
        .get("integration")
        .context("请配置 verify.integration 的 build、test 两步")?;
    ensure!(
        steps.len() == 2 && steps[0].name == "build" && steps[1].name == "test",
        "集成区必须依次配置 build、test"
    );
    Ok(steps)
}

fn preflight_working_tree(
    task: &Task,
) -> Result<(PreflightWorkingTree, Option<PreflightWorkingTreeReason>)> {
    let local = |args: &[&str]| workspace::git_local_readonly(&task.path, args);
    // Git may consult clean/process filters when refreshing a file status,
    // or run subprocesses for Git links. Do not run status in those cases.
    let config_names = local(&["config", "--null", "--name-only", "--list"])?;
    let entries = local(&["ls-files", "--stage", "-z"])?;
    if config_names
        .split_terminator('\0')
        .any(|name| name.starts_with("filter."))
    {
        return Ok((
            PreflightWorkingTree::Unknown,
            Some(PreflightWorkingTreeReason::FilterConfiguration),
        ));
    }
    if entries
        .split_terminator('\0')
        .any(|entry| entry.starts_with("160000 "))
    {
        return Ok((
            PreflightWorkingTree::Unknown,
            Some(PreflightWorkingTreeReason::Submodule),
        ));
    }
    let status = local(&[
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=all",
    ])?;
    let working_tree = if status.is_empty() {
        PreflightWorkingTree::Clean
    } else {
        PreflightWorkingTree::Dirty
    };
    Ok((working_tree, None))
}

impl Core {
    pub fn integration_preflight(&self, key: &str) -> Result<IntegrationPreflight> {
        let _guard = self.workspace_lock()?;
        let (task, config) = self
            .commit_task_with_config(key)
            .map_err(|_| anyhow!("无法确认任务可预检，请检查工作树状态和仓库信任。"))?;
        let checked = || -> Result<IntegrationPreflight> {
            let root = self.repo(&task.repo)?.root;
            let source = |args: &[&str]| workspace::git_local_readonly(&task.path, args);
            let local_target = |args: &[&str]| workspace::git_local_readonly(&root, args);
            let branch = local_target(&["branch", "--show-current"])?;
            let target_branch =
                (!branch.is_empty() && !branch.starts_with('-') && branch != task.branch)
                    .then_some(branch);
            let head = source(&["rev-parse", "HEAD"])?;
            let verification_configured = integration_steps(&config)
                .is_ok_and(|steps| steps.iter().all(|step| !step.run.trim().is_empty()));
            let (working_tree, working_tree_reason) = preflight_working_tree(&task)?;

            let independent_commits = if let Some(branch) = &target_branch {
                let target = local_target(&["rev-parse", "HEAD"])?;
                let count = source(&["rev-list", "--count", &format!("{target}..{head}")])?
                    .parse::<u64>()?;
                ensure!(
                    local_target(&["branch", "--show-current"])? == *branch
                        && local_target(&["rev-parse", "HEAD"])? == target,
                    "集成目标已改变"
                );
                Some(head != task.base && count > 0)
            } else {
                None
            };
            ensure!(
                source(&["branch", "--show-current"])? == task.branch
                    && source(&["rev-parse", "HEAD"])? == head,
                "任务工作树已改变"
            );
            let ready = matches!(working_tree, PreflightWorkingTree::Clean)
                && independent_commits == Some(true)
                && verification_configured;
            Ok(IntegrationPreflight {
                task: task.id,
                worktree_branch: task.branch,
                target_branch,
                working_tree,
                working_tree_reason,
                independent_commits,
                verification_configured,
                ready,
            })
        };
        // Git/parse errors may include local paths or configuration contents.
        checked().map_err(|_| anyhow!("暂无法读取本地集成条件。"))
    }

    pub fn review_action(self: &Arc<Self>, key: &str, action: &str) -> Result<()> {
        ensure!(
            matches!(action, "review" | "integrate" | "deliver"),
            "未知审查操作"
        );
        let _guard = self.workspace_lock()?;
        let task = self.commit_task(key)?;
        let (work, cancelled, done) = cancel_channel();
        let turn = crate::id();
        self.begin_turn(key, Box::new(work), turn.clone(), false)?;
        let core = self.clone();
        let action = action.to_owned();
        std::thread::spawn(move || {
            let result = core.review_work(&task, &action, &turn, &cancelled);
            drop(done);
            let report = match &result {
                Ok(text) => text.clone(),
                Err(error) => format!("操作失败，保留本地分支，可重试：{error:#}"),
            };
            // 结算收尾走回合状态机（issue #239）：仅当前回合写结果
            // 事件与状态，已被取消/取代时不做任何事。
            let finish = || -> Result<()> {
                core.settle_turn(&task.id, &turn, |core| {
                    core.event(
                        &task.id,
                        "review.result",
                        json!({"action":action,"ok":result.is_ok(),"report":report}),
                    )?;
                    core.state(
                        &task.id,
                        if result.is_ok() {
                            "READY_FOR_REVIEW"
                        } else {
                            "NEEDS_YOU"
                        },
                        "审查操作结束",
                    )
                })?;
                Ok(())
            };
            if let Err(error) = finish() {
                eprintln!("审查结果保存失败：{error:#}");
            }
        });
        Ok(())
    }

    fn review_work(
        &self,
        task: &Task,
        action: &str,
        turn: &str,
        cancel: &CancelSignal,
    ) -> Result<String> {
        let key = &task.id;
        let approve = |target: &str| -> Result<()> {
            let decision = self
                // 用户本人发起的审查/交付操作，不受 Bot「仅讨论」
                // 权限限制（issue #475 只约束 agent 自行写操作）。
                .request_approval(key, Some(turn), &crate::id(), target, false)?
                .blocking_recv()
                .context("审批取消")?;
            ensure!(
                matches!(decision.as_str(), "allow_once" | "allow_session"),
                "操作未获批准"
            );
            ensure!(!cancel.is_cancelled(), "操作已取消");
            Ok(())
        };
        if action == "review" {
            // Issue #98: refuse protected files before anything is sent,
            // list the files on the approval card, and bind the approval
            // (including any session grant) to this exact diff via its hash.
            let review = workspace::review_diff(&task.path, &task.base)?;
            ensure!(!review.diff.is_empty(), "无待审查的变更");
            const LISTED: usize = 50;
            let mut listing = review.files[..review.files.len().min(LISTED)].join("、");
            if review.files.len() > LISTED {
                listing.push_str(&format!(" 等 {} 个文件", review.files.len()));
            }
            approve(&format!(
                "review:发送 {} 字节 Diff（sha256:{}）和 AGENTS.md 到已配置模型（禁用工具）；文件：{listing}",
                review.diff.len(),
                review.sha256
            ))?;
            return kernel::review(&task.path, &review.diff);
        }
        ensure!(
            git(&task.path, &["status", "--porcelain"])?.is_empty(),
            "请先提交任务变更"
        );
        let root = self.repo(&task.repo)?.root;
        let base = git(&root, &["branch", "--show-current"])?;
        ensure!(
            !base.is_empty() && base != task.branch && !base.starts_with('-'),
            "请在主仓库检出目标分支"
        );
        let target = git(&root, &["rev-parse", "HEAD"])?;
        let head = git(&task.path, &["rev-parse", "HEAD"])?;
        ensure!(head != target && head != task.base, "任务没有独立提交");
        if action == "integrate" {
            approve(&format!(
                "integration:{} → {base}@{target}：临时 rebase + build + test",
                task.branch
            ))?;
            return self.integration(task, &head, &target, cancel);
        }
        // Issue #426: read the push destination in the task worktree,
        // where `push` runs, not in the main repository. With
        // extensions.worktreeConfig a per-worktree
        // remote.origin.pushurl/url in config.worktree is invisible
        // from the root, so a root read could put one remote on the
        // approval card while the push goes to another.
        let url = origin_push_url(task)?;
        let (host, repo) = provider(&url)?;
        approve(&format!(
            "delivery:Push {head} → {host}/{repo}:{}，创建指向 {base} 的草稿 PR/MR（已有则复用）",
            task.branch
        ))?;
        self.check_worktree(task)?;
        ensure!(
            git(&task.path, &["rev-parse", "HEAD"])? == head
                && git(&root, &["rev-parse", "HEAD"])? == target
                && git(&root, &["branch", "--show-current"])? == base
                && origin_push_url(task)? == url,
            "审批后分支或远端已变化，请重新确认"
        );
        push(task, &head)?;
        self.event(
            key,
            "git.pushed",
            json!({"branch":task.branch,"commit":head,"host":host,"repository":repo}),
        )?;
        ensure!(!cancel.is_cancelled(), "分支已推送，取消创建 PR/MR");
        let reference = if host == "github.com" {
            format!("https://{host}/{repo}/pull/")
        } else {
            format!("https://{host}/{repo}/-/merge_requests/")
        };
        // Issue #172: deliver must be idempotent. Reuse an already-open
        // PR/MR for this head/base instead of failing on a duplicate
        // create, and reconcile after a failed create in case it actually
        // succeeded remotely but its response was lost or unparseable.
        let reused = |link: &str| {
            format!(
                "已推送 {} @ {head}\n{link}（复用已有 PR/MR，未重复创建）",
                task.branch
            )
        };
        let mut lookup_error = None;
        match find_existing_reference(task, host, repo, &base, &reference) {
            Ok(Some(link)) => return Ok(reused(&link)),
            Ok(None) => {}
            // A failed lookup must not block delivery; remember it and
            // fall through to the create path as before.
            Err(error) => lookup_error = Some(error),
        }
        match create_draft(task, host, repo, &base, &reference) {
            Ok(link) => Ok(format!("已推送 {} @ {head}\n{link}", task.branch)),
            Err(create_error) => {
                match find_existing_reference(task, host, repo, &base, &reference) {
                    Ok(Some(link)) => Ok(reused(&link)),
                    Ok(None) => Err(match lookup_error {
                        Some(error) => {
                            anyhow!("{create_error:#}（创建前查询已有 PR/MR 亦失败：{error:#}）")
                        }
                        None => create_error,
                    }),
                    Err(error) => Err(anyhow!(
                        "{create_error:#}；复查已有 PR/MR 也失败：{error:#}"
                    )),
                }
            }
        }
    }

    fn integration(
        &self,
        task: &Task,
        head: &str,
        target: &str,
        cancel: &CancelSignal,
    ) -> Result<String> {
        let config = self.trusted_config(&task.repo)?;
        let steps = integration_steps(&config)?;
        let folder = workspace::safe_path(&self.home, "wt")?;
        let path = folder.join(&crate::id()[..8]);
        ensure!(!path.try_exists()?, "临时集成区已存在");
        let directory = path.to_str().context("集成区路径无效")?;
        git(
            &task.path,
            &["worktree", "add", "--detach", directory, head],
        )?;
        let result = (|| -> Result<String> {
            git(&path, &["rebase", target]).context("Git rebase 冲突或执行失败")?;
            for step in steps {
                ensure!(!cancel.is_cancelled(), "集成检查已停止");
                let cwd = match step.cwd.as_deref() {
                    None | Some(".") => path.clone(),
                    Some(cwd) => workspace::safe_path(&path, cwd)?,
                };
                let logs = tempfile::tempdir()?;
                // Verify/integration script: Build tier (toolchain
                // homes, no credential/session handles, issue #274).
                let mut command =
                    workspace::job_with_tier(&cwd, "shell", workspace::ChildEnvTier::Build)?;
                command.envs(config.environment(task)).arg(&step.run);
                let (status, tail, code) = jobs::run(
                    &mut command,
                    Duration::from_secs(step.timeout_sec.unwrap_or(300)),
                    cancel,
                    logs.path(),
                )?;
                ensure!(
                    status == "passed",
                    "Git 合并无冲突，但 {} {status} ({code:?})，请检查接口、迁移和环境：\n{tail}",
                    step.name
                );
            }
            Ok(format!("{head} → {target}：临时 rebase、build、test 通过"))
        })();
        ensure!(
            path.parent() == Some(folder.as_path())
                && !workspace::linked(&path.symlink_metadata()?)
                && fs::canonicalize(&path)?.parent() == Some(fs::canonicalize(&folder)?.as_path()),
            "无法确认集成区归属：{directory}"
        );
        git(&task.path, &["worktree", "remove", "--force", directory])
            .with_context(|| format!("临时集成区清理失败：{directory}，结果：{result:?}"))?;
        result
    }
}

/// The `origin` push destination exactly as `git push origin` in the
/// task worktree resolves it, per-worktree config included (issue
/// #426). Approval text and the post-approval recheck both read it
/// here so they cannot diverge from where the push actually goes.
fn origin_push_url(task: &Task) -> Result<String> {
    git(
        &task.path,
        &["remote", "get-url", "--push", "--all", "origin"],
    )
}

fn push(task: &Task, head: &str) -> Result<()> {
    let reference = format!("{head}:refs/heads/{}", task.branch);
    git(
        &task.path,
        &[
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "origin",
            &reference,
        ],
    )
    .context("Push 未通过，请检查权限或远端分支")?;
    Ok(())
}

/// Extract a verifiable PR/MR link (`<reference><digits>`) from free-form
/// CLI output such as `gh pr create` / `glab mr create` stdout.
fn extract_reference_link(text: &str, reference: &str) -> Option<String> {
    text.split_whitespace()
        .find(|token| {
            token
                .strip_prefix(reference)
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .map(str::to_owned)
}

/// Parse `gh pr list --json url,isCrossRepository` output. `--head` only
/// filters by branch name, so a same-named branch from a fork can match;
/// cross-repository entries are not the pushed branch and are skipped. An
/// entry whose url does not match the expected repository reference makes
/// the whole result untrustworthy, so it is an error and the caller falls
/// back to creating.
fn parse_gh_pr_list(stdout: &str, reference: &str) -> Result<Option<String>> {
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(stdout).context("查询已有 PR 的输出无法解析")?;
    for entry in &entries {
        let cross = entry
            .get("isCrossRepository")
            .and_then(serde_json::Value::as_bool)
            .context("查询已有 PR 的输出缺少 isCrossRepository")?;
        if cross {
            continue;
        }
        let url = entry
            .get("url")
            .and_then(serde_json::Value::as_str)
            .context("查询已有 PR 的输出缺少 url")?;
        ensure!(
            url.strip_prefix(reference).is_some_and(|id| {
                !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
            }),
            "查询已有 PR 返回的链接不可信：{url}"
        );
        return Ok(Some(url.to_owned()));
    }
    Ok(None)
}

/// Parse `glab mr list --output json` output. The default text table does
/// not contain the MR link, so the lookup must use JSON and read `web_url`.
/// `--source-branch` only filters by branch name, so a same-named branch
/// from a fork can match, and a fork MR's `web_url` still belongs to the
/// target project, so the link prefix alone cannot tell it apart from the
/// pushed branch. Mirror the gh path: walk every entry, skip fork entries
/// (`source_project_id != target_project_id`), and only reuse a
/// same-project entry. Project ids must be present positive integers —
/// a missing, null, or non-integer id on either side makes the entry
/// unverifiable, so it is an error (fail-closed, like a missing
/// `isCrossRepository`) and the caller falls back to creating. A
/// same-project link outside the expected repository reference is likewise
/// untrustworthy and an error.
fn parse_glab_mr_list(stdout: &str, reference: &str) -> Result<Option<String>> {
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(stdout).context("查询已有 MR 的输出无法解析")?;
    for entry in &entries {
        let project_id = |field: &str| {
            entry
                .get(field)
                .and_then(serde_json::Value::as_u64)
                .filter(|id| *id > 0)
                .with_context(|| format!("查询已有 MR 的输出缺少有效的 {field}"))
        };
        if project_id("source_project_id")? != project_id("target_project_id")? {
            continue;
        }
        let url = entry
            .get("web_url")
            .and_then(serde_json::Value::as_str)
            .context("查询已有 MR 的输出缺少 web_url")?;
        ensure!(
            url.strip_prefix(reference).is_some_and(|id| {
                !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
            }),
            "查询已有 MR 返回的链接不可信：{url}"
        );
        return Ok(Some(url.to_owned()));
    }
    Ok(None)
}

/// Look up an already-open PR/MR for this head branch and base, returning
/// its verifiable link if one exists.
fn find_existing_reference(
    task: &Task,
    host: &str,
    repo: &str,
    base: &str,
    reference: &str,
) -> Result<Option<String>> {
    // Vela's own gh/glab: Trusted so it finds the user's stored
    // gh/glab config (issue #274).
    let mut command =
        workspace::job_with_tier(&task.path, "run", workspace::ChildEnvTier::Trusted)?;
    if host == "github.com" {
        command
            .args([
                "gh",
                "pr",
                "list",
                "--repo",
                repo,
                "--head",
                task.branch.as_str(),
                "--base",
                base,
                "--state",
                "open",
                "--limit",
                "10",
                "--json",
                "url,isCrossRepository",
            ])
            .env("GH_HOST", host);
    } else {
        // `glab mr list` lists opened merge requests by default; its text
        // table has no MR link, so request JSON for `web_url`.
        command
            .args([
                "glab",
                "mr",
                "list",
                "--repo",
                repo,
                "--source-branch",
                task.branch.as_str(),
                "--target-branch",
                base,
                "--output",
                "json",
            ])
            .env("GITLAB_HOST", host);
    }
    command.env("GH_PROMPT_DISABLED", "1");
    // Bounded run, same caps as create: gh/glab talks to the network and
    // must not hang (holding `workspace_lock`) or buffer without limit.
    let output = workspace::run_bounded(
        &mut command,
        Duration::from_secs(60),
        1024 * 1024,
        256 * 1024,
    )
    .context("查询已有 PR/MR 失败")?;
    ensure!(
        output.status.success(),
        "查询已有 PR/MR 失败：{}",
        String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(500)
            .collect::<String>()
    );
    let stdout = String::from_utf8(output.stdout).context("查询已有 PR/MR 的输出不是 UTF-8")?;
    if host == "github.com" {
        parse_gh_pr_list(&stdout, reference)
    } else {
        parse_glab_mr_list(&stdout, reference)
    }
}

/// Create the draft PR/MR and return its verifiable link.
fn create_draft(
    task: &Task,
    host: &str,
    repo: &str,
    base: &str,
    reference: &str,
) -> Result<String> {
    // Vela's own gh/glab: Trusted so it finds the user's stored
    // gh/glab config (issue #274).
    let mut command =
        workspace::job_with_tier(&task.path, "run", workspace::ChildEnvTier::Trusted)?;
    if host == "github.com" {
        command
            .args([
                "gh",
                "pr",
                "create",
                "--draft",
                "--repo",
                repo,
                "--base",
                base,
                "--head",
                task.branch.as_str(),
                "--title",
                task.title.as_str(),
                "--body",
                "Created with Vela",
            ])
            .env("GH_HOST", host);
    } else {
        command
            .args([
                "glab",
                "mr",
                "create",
                "--draft",
                "--yes",
                "--repo",
                repo,
                "--target-branch",
                base,
                "--source-branch",
                task.branch.as_str(),
                "--title",
                task.title.as_str(),
                "--description",
                "Created with Vela",
            ])
            .env("GITLAB_HOST", host);
    }
    command.env("GH_PROMPT_DISABLED", "1");
    // Bounded run: gh/glab talks to the network and must not hang
    // (holding `workspace_lock`) or buffer output without limit.
    let output = workspace::run_bounded(
        &mut command,
        Duration::from_secs(180),
        1024 * 1024,
        256 * 1024,
    )
    .context("已推送，创建草稿失败")?;
    ensure!(
        output.status.success(),
        "已推送，创建草稿失败：{}",
        String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(500)
            .collect::<String>()
    );
    let stdout = String::from_utf8(output.stdout)?;
    extract_reference_link(&stdout, reference)
        .context("已推送，但未取得可验证的 PR/MR 链接，请检查远端")
}

#[cfg(all(test, windows))]
#[test]
fn push_retries_to_local_bare_repo_without_changing_main() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let origin = temp.path().join("remote.git");
    let repo = temp.path().join("repo");
    fs::create_dir(&repo)?;
    git(&repo, &["init", "-b", "main"])?;
    git(&repo, &["config", "user.name", "Vela Test"])?;
    git(&repo, &["config", "user.email", "test@localhost"])?;
    git(&repo, &["commit", "--allow-empty", "-m", "initial"])?;
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    )?;
    let core = Core::open(temp.path().join("profile"))?;
    let registered = core.register(&repo)?;
    core.trust(&registered, &core.preview(&registered)?.0)?;
    let key = core.create(&registered, "push", true)?;
    let task = core.task(&key)?;
    fs::write(task.path.join("sample"), "sample")?;
    let head = core.commit(&core.preview_commit(&key)?, "test")?;
    assert!(push(&task, &head).is_err());
    assert_eq!(git(&task.path, &["rev-parse", "HEAD"])?, head);
    fs::create_dir(&origin)?;
    git(&origin, &["init", "--bare"])?;
    push(&task, &head)?;
    assert_eq!(git(&origin, &["rev-parse", &task.branch])?, head);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"])?, task.base);
    Ok(())
}

#[cfg(all(test, windows))]
#[test]
fn origin_push_url_reads_per_worktree_config() -> Result<()> {
    // Issue #426: with extensions.worktreeConfig, the task worktree's
    // config.worktree can point origin at a different remote than the
    // main repository sees. The approval URL must be the one the push
    // in the task worktree will use, not the root's.
    let temp = tempfile::tempdir()?;
    let repo = temp.path().join("repo");
    fs::create_dir(&repo)?;
    git(&repo, &["init", "-b", "main"])?;
    git(&repo, &["config", "user.name", "Vela Test"])?;
    git(&repo, &["config", "user.email", "test@localhost"])?;
    git(&repo, &["commit", "--allow-empty", "-m", "initial"])?;
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/team/project.git",
        ],
    )?;
    let core = Core::open(temp.path().join("profile"))?;
    let registered = core.register(&repo)?;
    core.trust(&registered, &core.preview(&registered)?.0)?;
    let key = core.create(&registered, "push-url", true)?;
    let task = core.task(&key)?;
    assert_eq!(
        origin_push_url(&task)?,
        "https://github.com/team/project.git"
    );
    git(&repo, &["config", "extensions.worktreeConfig", "true"])?;
    git(
        &task.path,
        &[
            "config",
            "--worktree",
            "remote.origin.pushurl",
            "https://github.com/other/project.git",
        ],
    )?;
    // The root still resolves the shared remote; only a read in the
    // task worktree sees where its push will actually go.
    assert_eq!(
        git(&repo, &["remote", "get-url", "--push", "--all", "origin"])?,
        "https://github.com/team/project.git"
    );
    assert_eq!(
        origin_push_url(&task)?,
        "https://github.com/other/project.git"
    );
    // A per-worktree url does not replace the shared one: Git
    // accumulates both, so the task worktree resolves two push
    // destinations and `provider` refuses the multi-line result
    // before approval instead of approving one and pushing to both.
    git(
        &task.path,
        &["config", "--worktree", "--unset", "remote.origin.pushurl"],
    )?;
    git(
        &task.path,
        &[
            "config",
            "--worktree",
            "remote.origin.url",
            "https://github.com/third/project.git",
        ],
    )?;
    let both = origin_push_url(&task)?;
    assert_eq!(
        both,
        "https://github.com/team/project.git\nhttps://github.com/third/project.git"
    );
    assert!(provider(&both).is_err());
    Ok(())
}

fn provider(url: &str) -> Result<(&str, &str)> {
    let url = url.strip_suffix(".git").unwrap_or(url);
    for host in ["github.com", "gitlab.com"] {
        if let Some(repo) = url
            .strip_prefix(&format!("https://{host}/"))
            .or_else(|| url.strip_prefix(&format!("git@{host}:")))
        {
            let parts = repo.split('/').collect::<Vec<_>>();
            ensure!(
                parts.len() >= 2
                    && (host != "github.com" || parts.len() == 2)
                    && parts.iter().all(|part| !part.is_empty()
                        && !part.starts_with(['-', '.'])
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))),
                "远端仓库名称无效"
            );
            return Ok((host, repo));
        }
    }
    bail!("只支持不含凭据的 GitHub/GitLab.com HTTPS 或 SSH origin")
}

#[test]
fn provider_rejects_ambiguous_or_credentialed_remotes() {
    assert_eq!(
        provider("git@github.com:team/project.git").unwrap(),
        ("github.com", "team/project")
    );
    assert_eq!(
        provider("https://gitlab.com/team/sub/project").unwrap().1,
        "team/sub/project"
    );
    for url in [
        "https://user@github.com/a/b",
        "https://github.com/a/../b",
        "git@github.com:a/b\nother",
        "https://other/a/b",
    ] {
        assert!(provider(url).is_err());
    }
}

#[test]
fn existing_reference_lookup_parses_gh_and_glab_output() {
    let reference = "https://github.com/team/project/pull/";
    assert_eq!(parse_gh_pr_list("[]", reference).unwrap(), None);
    assert_eq!(
        parse_gh_pr_list(
            r#"[{"url":"https://github.com/team/project/pull/42","isCrossRepository":false}]"#,
            reference
        )
        .unwrap()
        .as_deref(),
        Some("https://github.com/team/project/pull/42")
    );
    // A url outside the expected repository, or with a non-numeric tail,
    // is untrustworthy rather than silently reused.
    assert!(parse_gh_pr_list(
        r#"[{"url":"https://github.com/other/project/pull/42","isCrossRepository":false}]"#,
        reference
    )
    .is_err());
    assert!(parse_gh_pr_list(
        r#"[{"url":"https://github.com/team/project/pull/42x","isCrossRepository":false}]"#,
        reference
    )
    .is_err());
    assert!(parse_gh_pr_list("not json", reference).is_err());
    assert!(parse_gh_pr_list("[{}]", reference).is_err());
    // A same-named branch from a fork is not the pushed branch: it must not
    // be reused, and must not hide a later same-repository entry.
    assert_eq!(
        parse_gh_pr_list(
            r#"[{"url":"https://github.com/team/project/pull/41","isCrossRepository":true}]"#,
            reference
        )
        .unwrap(),
        None
    );
    assert_eq!(
        parse_gh_pr_list(
            r#"[{"url":"https://github.com/team/project/pull/41","isCrossRepository":true},{"url":"https://github.com/team/project/pull/42","isCrossRepository":false}]"#,
            reference
        )
        .unwrap()
        .as_deref(),
        Some("https://github.com/team/project/pull/42")
    );

    let reference = "https://gitlab.com/team/sub/project/-/merge_requests/";
    assert_eq!(parse_glab_mr_list("[]", reference).unwrap(), None);
    assert_eq!(
        parse_glab_mr_list(
            r#"[{"iid":7,"source_project_id":10,"target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
            reference
        )
        .unwrap()
        .as_deref(),
        Some("https://gitlab.com/team/sub/project/-/merge_requests/7")
    );
    assert!(parse_glab_mr_list(
        r#"[{"source_project_id":10,"target_project_id":10,"web_url":"https://gitlab.com/other/project/-/merge_requests/7"}]"#,
        reference
    )
    .is_err());
    assert!(parse_glab_mr_list("not json", reference).is_err());
    assert!(parse_glab_mr_list("[{}]", reference).is_err());
    // A same-named branch from a fork is not the pushed branch: its
    // web_url still belongs to the target project, so only the project
    // ids tell it apart. It must not be reused, and must not hide a
    // later same-project entry.
    assert_eq!(
        parse_glab_mr_list(
            r#"[{"source_project_id":99,"target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/6"}]"#,
            reference
        )
        .unwrap(),
        None
    );
    assert_eq!(
        parse_glab_mr_list(
            r#"[{"source_project_id":99,"target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/6"},{"source_project_id":10,"target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
            reference
        )
        .unwrap()
        .as_deref(),
        Some("https://gitlab.com/team/sub/project/-/merge_requests/7")
    );
    // Project ids that are missing on either side, null, non-integer, or
    // non-positive cannot prove the entry is same-project: fail closed
    // instead of trusting the link, even if a valid entry follows.
    for stdout in [
        r#"[{"target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":null,"target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":10,"target_project_id":null,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":"10","target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":10,"target_project_id":"10","web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":10.0,"target_project_id":10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":0,"target_project_id":0,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[{"source_project_id":-10,"target_project_id":-10,"web_url":"https://gitlab.com/team/sub/project/-/merge_requests/7"}]"#,
        r#"[7]"#,
        r#"[{"source_project_id":10,"target_project_id":10}]"#,
    ] {
        assert!(parse_glab_mr_list(stdout, reference).is_err(), "{stdout}");
    }
    assert_eq!(
        extract_reference_link(
            "!7  Created with Vela\nhttps://gitlab.com/team/sub/project/-/merge_requests/7\n",
            reference
        )
        .as_deref(),
        Some("https://gitlab.com/team/sub/project/-/merge_requests/7")
    );
    assert_eq!(
        extract_reference_link("No open merge requests.", reference),
        None
    );
    assert_eq!(
        extract_reference_link(
            "https://gitlab.com/team/sub/project/-/merge_requests/7x",
            reference
        ),
        None
    );
}
