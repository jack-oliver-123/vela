use super::*;
use crate::kernel::ENGINE_ID;
use anyhow::{anyhow, Context, Result};
use std::sync::{atomic::Ordering, Mutex};

const REVIEW_SKILL: &str =
    "---\nname: review\ndescription: 审查改动\nversion: 1.2.3\nsource: local\n---\nBODY_ONLY\n";
const CHECK_REF: &str = "REF_ONLY\n";
const RUN_SCRIPT: &str = "echo SHOULD_NOT_RUN\n";

static FAULT_LOCK: Mutex<()> = Mutex::new(());

struct FaultGuard;

impl FaultGuard {
    fn after_support_files(count: usize) -> Self {
        super::FAIL_AFTER_SUPPORT_FILES.store(count, Ordering::SeqCst);
        Self
    }
}

impl Drop for FaultGuard {
    fn drop(&mut self) {
        super::FAIL_AFTER_SUPPORT_FILES.store(usize::MAX, Ordering::SeqCst);
    }
}

struct Fixture {
    home: tempfile::TempDir,
    user: tempfile::TempDir,
    _repo: tempfile::TempDir,
    core: std::sync::Arc<Core>,
    task: String,
    env: InstallEnvironment,
}

impl Fixture {
    fn new() -> Result<Self> {
        let home = tempfile::tempdir()?;
        let user = tempfile::tempdir()?;
        let repo = tempfile::tempdir()?;
        let core = Core::open(home.path().to_path_buf())?;
        let env_kind = if cfg!(windows) { "windows" } else { "wsl" };
        let worktree = repo.path().to_string_lossy().into_owned();
        {
            let db = core.db()?;
            db.execute(
                "INSERT INTO repositories(id,name,root_path,env_kind,default_base_ref,created_at)
                 VALUES('repo','repo',?1,?2,'HEAD',0)",
                rusqlite::params![worktree, env_kind],
            )?;
            db.execute(
                "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,branch_name,base_ref,worktree_path,owns_worktree,state,created_at,updated_at)
                 VALUES('task','repo','vela','worktree','workspaceWrite',?1,'安装测试','main','HEAD',?2,0,'READY_FOR_REVIEW',0,0)",
                rusqlite::params![ENGINE_ID, worktree],
            )?;
            db.execute(
                "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-task','task',?1,0)",
                [ENGINE_ID],
            )?;
        }
        let (hash, _) = core.preview("repo")?;
        core.trust("repo", &hash)?;
        Ok(Self {
            env: InstallEnvironment {
                user_root: user.path().to_path_buf(),
                codex_home: None,
            },
            home,
            user,
            _repo: repo,
            core,
            task: "task".into(),
        })
    }

    fn write_skill(&self, name: &str, files: &[(&str, &str)]) -> Result<()> {
        let root = self.home.path().join("skills").join(name);
        if root.exists() {
            fs::remove_dir_all(&root)?;
        }
        for (relative, content) in files {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, content)?;
        }
        Ok(())
    }

    fn trust(&self, name: &str) -> Result<()> {
        let preview = self.core.preview_skill(name)?;
        self.core
            .trust_skill(&self.task, name, Some(preview.digest.as_str()))
    }

    fn add_skill(&self, name: &str, files: &[(&str, &str)]) -> Result<()> {
        self.write_skill(name, files)?;
        self.trust(name)
    }

    fn add_vela(&self) -> Result<()> {
        self.core.generate_skill()?;
        Ok(())
    }

    fn preview(&self, name: &str, target: &str) -> Result<SkillInstallPreview> {
        preview_skill_install_in(&self.core, &self.task, name, target, &self.env)
    }

    fn install(&self, preview: SkillInstallPreview) -> Result<String> {
        install_skill_in(&self.core, &self.task, preview, &self.env)
    }

    fn installed(&self) -> Result<Vec<crate::Event>> {
        Ok(self
            .core
            .events(&self.task, 0)?
            .into_iter()
            .filter(|event| event.kind == "skill.installed")
            .collect())
    }
}

fn make_dir_link(link: &Path, target: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)?;
    }
    #[cfg(windows)]
    {
        junction::create(target, link).context("创建 junction 失败")?;
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (link, target);
        bail!("当前平台不支持测试链接");
    }
    Ok(())
}

fn remove_dir_link(link: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        fs::remove_dir(link).with_context(|| format!("移除 junction 失败：{}", link.display()))?;
    }
    #[cfg(not(windows))]
    {
        fs::remove_file(link).with_context(|| format!("移除链接失败：{}", link.display()))?;
    }
    Ok(())
}

#[test]
fn v1011_install_preview_does_not_write_and_two_targets_copy_exact_manifest() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_skill(
        "review",
        &[
            ("SKILL.md", REVIEW_SKILL),
            ("references/check.md", CHECK_REF),
            ("scripts/run.sh", RUN_SCRIPT),
        ],
    )?;

    let agents = fixture.preview("review", "agents")?;
    assert_eq!(agents.name, "review");
    assert_eq!(agents.version, "1.2.3");
    assert_eq!(agents.source, "local");
    assert_eq!(agents.target, "agents");
    assert_eq!(
        agents.files,
        vec![
            "SKILL.md".to_string(),
            "references/check.md".to_string(),
            "scripts/run.sh".to_string()
        ]
    );
    assert_eq!(agents.digest.len(), 64);
    let agents_dest = fixture.user.path().join(".agents/skills/review");
    assert_eq!(PathBuf::from(agents.destination.as_str()), agents_dest);
    assert!(!fixture.user.path().join(".agents").exists());
    assert!(!fixture.user.path().join(".claude").exists());

    let claude = fixture.preview("review", "claude")?;
    assert_eq!(
        PathBuf::from(claude.destination.as_str()),
        fixture.user.path().join(".claude/skills/review")
    );
    assert!(!fixture.user.path().join(".agents").exists());
    assert!(!fixture.user.path().join(".claude").exists());

    assert_eq!(fixture.install(agents.clone())?, "installed");
    assert_eq!(
        fs::read_to_string(agents_dest.join("SKILL.md"))?,
        REVIEW_SKILL
    );
    assert_eq!(
        fs::read_to_string(agents_dest.join("references/check.md"))?,
        CHECK_REF
    );
    assert_eq!(
        fs::read_to_string(agents_dest.join("scripts/run.sh"))?,
        RUN_SCRIPT
    );
    assert!(!fixture.user.path().join(".claude").exists());

    let events = fixture.installed()?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data.as_object().unwrap().len(), 5);
    assert_eq!(events[0].data["name"], "review");
    assert_eq!(events[0].data["version"], "1.2.3");
    assert_eq!(events[0].data["source"], "local");
    assert_eq!(events[0].data["digest"], agents.digest);
    assert_eq!(events[0].data["target"], "agents");
    let serialized = events[0].data.to_string();
    assert!(!serialized.contains(fixture.user.path().to_string_lossy().as_ref()));

    assert_eq!(fixture.install(claude.clone())?, "installed");
    let claude_dest = fixture.user.path().join(".claude/skills/review");
    assert_eq!(
        fs::read(claude_dest.join("SKILL.md"))?,
        REVIEW_SKILL.as_bytes()
    );
    assert_eq!(
        fs::read(claude_dest.join("references/check.md"))?,
        CHECK_REF.as_bytes()
    );
    assert_eq!(
        fs::read(claude_dest.join("scripts/run.sh"))?,
        RUN_SCRIPT.as_bytes()
    );
    assert_eq!(
        fs::read(agents_dest.join("SKILL.md"))?,
        REVIEW_SKILL.as_bytes()
    );
    assert_eq!(fixture.install(agents)?, "alreadyInstalled");
    assert_eq!(fixture.install(claude)?, "alreadyInstalled");
    assert_eq!(fixture.installed()?.len(), 2);
    Ok(())
}

#[test]
fn v1011_install_rejects_custom_target_and_claude_reserved_names() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_skill("review", &[("SKILL.md", REVIEW_SKILL)])?;
    let error = fixture.preview("review", "custom").unwrap_err();
    assert!(error.to_string().contains("agents 或 claude"), "{error}");

    for name in ["synced", "anthropic-skills"] {
        let content = format!("---\nname: {name}\ndescription: 保留名测试\n---\nBODY\n");
        fixture.add_skill(name, &[("SKILL.md", content.as_str())])?;
        let error = fixture.preview(name, "claude").unwrap_err();
        assert!(error.to_string().contains("保留名称"), "{name}: {error}");
        let agents = fixture.preview(name, "agents")?;
        assert_eq!(agents.name, name);
    }
    Ok(())
}

#[test]
fn v1011_install_vela_requires_exact_generated_content_without_resources() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_vela()?;
    let skill = fixture.home.path().join("skills/vela/SKILL.md");
    let original = fs::read(&skill)?;
    fixture.add_vela()?;
    assert_eq!(fs::read(&skill)?, original, "重复生成应幂等");

    let preview = fixture.preview("vela", "agents")?;
    assert_eq!(preview.name, "vela");
    assert_eq!(preview.source, "generated");
    assert_eq!(preview.version, crate::VERSION);
    assert_eq!(preview.files, vec!["SKILL.md".to_string()]);
    assert_eq!(fixture.install(preview)?, "installed");
    let agents_entry = fixture.user.path().join(".agents/skills/vela/SKILL.md");
    assert_eq!(
        fs::read(&agents_entry)?,
        crate::mcp_server::skill_text().as_bytes()
    );

    let mut changed = original.clone();
    changed.push(b'\n');
    fs::write(&skill, &changed)?;
    assert!(fixture.core.generate_skill().is_err(), "用户修改保护");
    let error = fixture.preview("vela", "claude").unwrap_err();
    assert!(error.to_string().contains("vela"), "{error}");
    fs::write(&skill, &original)?;

    let extra = fixture.home.path().join("skills/vela/references/extra.md");
    fs::create_dir_all(extra.parent().unwrap())?;
    fs::write(&extra, "EXTRA")?;
    let error = fixture.preview("vela", "claude").unwrap_err();
    assert!(
        error.to_string().contains("附加资源") || error.to_string().contains("资源"),
        "{error}"
    );
    fs::remove_dir_all(fixture.home.path().join("skills/vela/references"))?;

    let claude = fixture.preview("vela", "claude")?;
    assert_eq!(fixture.install(claude)?, "installed");
    assert_eq!(
        fs::read(fixture.user.path().join(".claude/skills/vela/SKILL.md"))?,
        crate::mcp_server::skill_text().as_bytes()
    );

    fixture.write_skill(
        "vela",
        &[(
            "SKILL.md",
            "---\nname: vela\ndescription: 伪造\n---\nFAKE\n",
        )],
    )?;
    let error = fixture.preview("vela", "agents").unwrap_err();
    assert!(error.to_string().contains("vela"), "{error}");
    Ok(())
}

#[test]
fn v1011_install_rejects_links_overlap_codex_home_and_cross_environment() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_skill("review", &[("SKILL.md", REVIEW_SKILL)])?;

    let missing = InstallEnvironment {
        user_root: fixture.user.path().join("missing"),
        codex_home: None,
    };
    let error =
        preview_skill_install_in(&fixture.core, &fixture.task, "review", "agents", &missing)
            .unwrap_err();
    assert!(error.to_string().contains("不存在"), "{error}");
    let relative = InstallEnvironment {
        user_root: PathBuf::from("relative-home"),
        codex_home: None,
    };
    let error =
        preview_skill_install_in(&fixture.core, &fixture.task, "review", "agents", &relative)
            .unwrap_err();
    assert!(error.to_string().contains("绝对路径"), "{error}");

    {
        let db = fixture.core.db()?;
        db.execute(
            "UPDATE repositories SET env_kind=?1 WHERE id='repo'",
            [if cfg!(windows) { "wsl" } else { "windows" }],
        )?;
    }
    let error = fixture.preview("review", "agents").unwrap_err();
    assert!(error.to_string().contains("跨环境"), "{error}");
    {
        let db = fixture.core.db()?;
        db.execute(
            "UPDATE repositories SET env_kind=?1 WHERE id='repo'",
            [if cfg!(windows) { "windows" } else { "wsl" }],
        )?;
    }

    let mut env = fixture.env.clone();
    env.codex_home = Some(fixture.user.path().join(".agents"));
    let error = preview_skill_install_in(&fixture.core, &fixture.task, "review", "agents", &env)
        .unwrap_err();
    assert!(error.to_string().contains("CODEX_HOME"), "{error}");
    let claude = preview_skill_install_in(&fixture.core, &fixture.task, "review", "claude", &env)?;
    assert_eq!(claude.target, "claude");

    let source_root = fixture.home.path().join("skills/review");
    let overlap = InstallEnvironment {
        user_root: source_root,
        codex_home: None,
    };
    let error =
        preview_skill_install_in(&fixture.core, &fixture.task, "review", "agents", &overlap)
            .unwrap_err();
    assert!(error.to_string().contains("重叠"), "{error}");

    let outside = tempfile::tempdir()?;
    let agents = fixture.user.path().join(".agents");
    make_dir_link(&agents, outside.path())?;
    let error = fixture.preview("review", "agents").unwrap_err();
    assert!(error.to_string().contains("链接"), "{error}");
    remove_dir_link(&agents)?;

    let skills = fixture.user.path().join(".agents/skills");
    fs::create_dir_all(&skills)?;
    let destination = skills.join("review");
    make_dir_link(&destination, outside.path())?;
    let error = fixture.preview("review", "agents").unwrap_err();
    assert!(error.to_string().contains("链接"), "{error}");
    remove_dir_link(&destination)?;
    fs::remove_dir_all(fixture.user.path().join(".agents"))?;
    Ok(())
}

#[test]
fn v1011_install_rejects_links_inside_existing_target() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_skill(
        "review",
        &[
            ("SKILL.md", REVIEW_SKILL),
            ("references/check.md", CHECK_REF),
        ],
    )?;
    let destination = fixture.user.path().join(".agents/skills/review");
    fs::create_dir_all(&destination)?;
    fs::write(destination.join("SKILL.md"), REVIEW_SKILL)?;
    let outside = tempfile::tempdir()?;
    let references = destination.join("references");
    make_dir_link(&references, outside.path())?;
    let preview = fixture.preview("review", "agents")?;
    let error = fixture.install(preview).unwrap_err();
    assert!(error.to_string().contains("链接"), "{error}");
    assert_eq!(
        fs::read_to_string(destination.join("SKILL.md"))?,
        REVIEW_SKILL
    );
    remove_dir_link(&references)?;
    Ok(())
}

#[test]
fn v1011_install_conflicts_preserve_existing_target_and_reject_source_changes() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_skill(
        "review",
        &[
            ("SKILL.md", REVIEW_SKILL),
            ("references/check.md", CHECK_REF),
        ],
    )?;
    let preview = fixture.preview("review", "agents")?;
    assert_eq!(fixture.install(preview.clone())?, "installed");
    let destination = fixture.user.path().join(".agents/skills/review");

    let modified = format!("{REVIEW_SKILL}modified\n");
    fs::write(destination.join("SKILL.md"), &modified)?;
    let error = fixture.install(preview.clone()).unwrap_err();
    assert!(error.to_string().contains("目标已存在，未覆盖"), "{error}");
    assert_eq!(fs::read_to_string(destination.join("SKILL.md"))?, modified);
    assert_eq!(fixture.installed()?.len(), 1);
    fs::write(destination.join("SKILL.md"), REVIEW_SKILL)?;

    let extra = destination.join("references/extra.md");
    fs::write(&extra, "EXTRA")?;
    let error = fixture.install(preview.clone()).unwrap_err();
    assert!(error.to_string().contains("目标已存在，未覆盖"), "{error}");
    assert_eq!(fs::read_to_string(&extra)?, "EXTRA");
    assert_eq!(
        fs::read_to_string(destination.join("SKILL.md"))?,
        REVIEW_SKILL
    );
    assert_eq!(fixture.installed()?.len(), 1);
    fs::remove_file(&extra)?;

    let claude_preview = fixture.preview("review", "claude")?;
    let claude_destination = fixture.user.path().join(".claude/skills/review");
    fs::create_dir_all(claude_destination.parent().unwrap())?;
    fs::write(&claude_destination, "not a directory")?;
    let error = fixture.install(claude_preview).unwrap_err();
    assert!(error.to_string().contains("目标已存在，未覆盖"), "{error}");
    assert_eq!(fs::read_to_string(&claude_destination)?, "not a directory");
    fs::remove_file(&claude_destination)?;

    let stale = fixture.preview("review", "claude")?;
    let changed = format!("{REVIEW_SKILL}changed\n");
    fixture.write_skill(
        "review",
        &[
            ("SKILL.md", changed.as_str()),
            ("references/check.md", CHECK_REF),
        ],
    )?;
    fixture.trust("review")?;
    let error = fixture.install(stale).unwrap_err();
    assert!(
        error.to_string().contains("预览已过期") || error.to_string().contains("源已变化"),
        "{error}"
    );
    assert!(!claude_destination.exists());

    let changed_agents = fixture.preview("review", "agents")?;
    let error = fixture.install(changed_agents).unwrap_err();
    assert!(error.to_string().contains("目标已存在，未覆盖"), "{error}");
    assert_eq!(
        fs::read_to_string(destination.join("SKILL.md"))?,
        REVIEW_SKILL
    );
    Ok(())
}

#[test]
fn v1011_install_rejects_tampered_preview_without_writing() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_skill("review", &[("SKILL.md", REVIEW_SKILL)])?;
    let mut preview = fixture.preview("review", "agents")?;
    preview.destination = fixture
        .user
        .path()
        .join("custom")
        .to_string_lossy()
        .into_owned();
    let error = fixture.install(preview).unwrap_err();
    assert!(
        error.to_string().contains("预览已过期") || error.to_string().contains("源已变化"),
        "{error}"
    );
    assert!(!fixture.user.path().join("custom").exists());
    assert!(!fixture.user.path().join(".agents").exists());
    Ok(())
}

#[test]
fn v1011_install_failure_reclaims_unmodified_files_and_empty_dirs() -> Result<()> {
    let _lock = FAULT_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new()?;
    fixture.add_skill(
        "review",
        &[
            ("SKILL.md", REVIEW_SKILL),
            ("references/check.md", CHECK_REF),
            ("scripts/run.sh", RUN_SCRIPT),
        ],
    )?;
    let preview = fixture.preview("review", "agents")?;

    {
        let _fault = FaultGuard::after_support_files(1);
        let error = fixture.install(preview.clone()).unwrap_err();
        assert!(error.to_string().contains("注入失败"), "{error}");
    }
    assert!(!fixture.user.path().join(".agents").exists());
    assert_eq!(fixture.installed()?.len(), 0);

    {
        let _fault = FaultGuard::after_support_files(2);
        let error = fixture.install(preview.clone()).unwrap_err();
        assert!(error.to_string().contains("注入失败"), "{error}");
    }
    assert!(!fixture.user.path().join(".agents").exists());
    assert_eq!(fixture.installed()?.len(), 0);

    let root = tempfile::tempdir()?;
    let dir = root.path().join("created");
    fs::create_dir(&dir)?;
    let file = dir.join("one.txt");
    fs::write(&file, "one")?;
    let mut tx = InstallTransaction::default();
    tx.dirs.push(dir.clone());
    tx.track_existing_file(&file);
    fs::write(&file, "modified")?;
    let error = cleanup_after_failure(anyhow!("安装失败"), &tx);
    let message = error.to_string();
    assert!(message.contains("残留位置"), "{message}");
    assert!(message.contains(&file.display().to_string()), "{message}");
    assert_eq!(fs::read_to_string(&file)?, "modified");
    assert!(dir.exists());
    Ok(())
}

#[test]
fn v1011_install_record_failure_keeps_files_and_retry_backfills_once() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.add_skill("review", &[("SKILL.md", REVIEW_SKILL)])?;
    let preview = fixture.preview("review", "agents")?;
    {
        let db = fixture.core.db()?;
        db.execute_batch(
            "CREATE TRIGGER v1011_fail_install BEFORE INSERT ON events
             WHEN NEW.kind='skill.installed'
             BEGIN SELECT RAISE(ABORT, 'injected record failure'); END;",
        )?;
    }
    let error = fixture.install(preview.clone()).unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains("文件已存在") && message.contains("记录失败"),
        "{message}"
    );
    let destination = fixture.user.path().join(".agents/skills/review");
    assert_eq!(
        fs::read_to_string(destination.join("SKILL.md"))?,
        REVIEW_SKILL
    );
    assert_eq!(fixture.installed()?.len(), 0);

    {
        let db = fixture.core.db()?;
        db.execute_batch("DROP TRIGGER v1011_fail_install;")?;
    }
    assert_eq!(fixture.install(preview.clone())?, "alreadyInstalled");
    assert_eq!(fixture.installed()?.len(), 1);
    assert_eq!(fixture.install(preview)?, "alreadyInstalled");
    assert_eq!(fixture.installed()?.len(), 1);
    Ok(())
}

#[test]
fn v1011_install_validates_names_and_manifest_paths() {
    for valid in ["a", "review", "a-b1"] {
        assert!(validate_skill_name(valid).is_ok(), "{valid}");
    }
    let long = "a".repeat(64);
    assert!(validate_skill_name(&long).is_ok());
    let too_long = "a".repeat(65);
    assert!(validate_skill_name(&too_long).is_err());
    for invalid in [
        "", "Review", "a_b", "-a", "a-", "a--b", "a/b", "a\\b", "..", "con", "com1",
    ] {
        assert!(validate_skill_name(invalid).is_err(), "{invalid}");
    }

    for valid in [
        "SKILL.md",
        "references/check.md",
        "scripts/run.sh",
        "assets/a-b.txt",
    ] {
        assert!(validate_relative_file(valid).is_ok(), "{valid}");
    }
    for invalid in [
        "",
        "/abs",
        "\\unc",
        "a\\b",
        "C:/x",
        "a//b",
        "a/./b",
        "a/../b",
        "a/",
        "a:b",
        "con.md",
        "a/.git/config",
        "a/b.",
        "a/b ",
    ] {
        assert!(validate_relative_file(invalid).is_err(), "{invalid}");
    }
    #[cfg(windows)]
    for invalid in ["a/b?.md", "a/b*.md", "a/b<c", "a/b>d", "a/b|e", "a/b\"f"] {
        assert!(validate_relative_file(invalid).is_err(), "{invalid}");
    }
}
