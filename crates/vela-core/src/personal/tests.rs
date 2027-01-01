use super::*;
use crate::{Active, Core};
use anyhow::Result;
use serde_json::json;
use std::{
    fs,
    path::Path,
    sync::{Arc, Barrier},
    thread,
};

struct Fixture {
    home: tempfile::TempDir,
    core: Arc<Core>,
    repo: String,
    task: String,
}

impl Fixture {
    fn new() -> Result<Self> {
        let home = tempfile::tempdir()?;
        let core = Core::open(home.path().to_owned())?;
        let task = "task-1".to_owned();
        seed_task(&core, &home.path().join("repo-root"), &task)?;
        core.set_memory(&task, true)?;
        Ok(Self {
            home,
            core,
            repo: "repo-1".into(),
            task,
        })
    }

    fn add_task(&self, task: &str) -> Result<String> {
        seed_task(&self.core, &self.home.path().join("repo-root"), task)?;
        self.core.set_memory(task, true)?;
        Ok(task.into())
    }

    fn project_location(&self) -> String {
        format!("projects/{}/memory/INDEX.md", self.repo)
    }

    fn write(&self, location: &str, bytes: impl AsRef<[u8]>) -> Result<()> {
        let path = self.home.path().join(location);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
        Ok(())
    }

    fn activate(&self, task: &str, turn: &str) {
        self.core.active().unwrap().insert(
            task.into(),
            Active {
                turn: turn.into(),
                ..Default::default()
            },
        );
    }
}

fn seed_task(core: &Core, root: &Path, task: &str) -> Result<()> {
    fs::create_dir_all(root)?;
    let repo = "repo-1";
    let db = core.db()?;
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM repositories WHERE id=?1)",
        [repo],
        |row| row.get(0),
    )?;
    if !exists {
        db.execute(
            "INSERT INTO repositories(id,name,root_path,env_kind,default_base_ref,created_at)
             VALUES(?1,'repo',?2,?3,'HEAD',0)",
            (
                repo,
                root.to_string_lossy().into_owned(),
                if cfg!(windows) { "windows" } else { "wsl" },
            ),
        )?;
    }
    db.execute(
        "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,
         branch_name,base_ref,worktree_path,owns_worktree,slot,ports_json,state,
         created_at,updated_at)
         VALUES(?1,?2,'vela','local','workspaceWrite',?3,?4,'main','HEAD',?5,
         0,NULL,'{}','READY_FOR_REVIEW',0,0)",
        (
            task,
            repo,
            crate::kernel::ENGINE_ID,
            task,
            root.to_string_lossy().into_owned(),
        ),
    )?;
    db.execute(
        "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES(?1,?2,?3,0)",
        (format!("session-{task}"), task, crate::kernel::ENGINE_ID),
    )?;
    Ok(())
}

#[test]
fn v1011_memory_status_boundaries_and_invalid_files() -> Result<()> {
    let fx = Fixture::new()?;
    let location = "memory/INDEX.md";

    let status = fx.core.memory_status(&fx.task, false)?;
    assert_eq!(status.location, location);
    assert_eq!(status.bytes, 0);
    assert_eq!(status.entries, Some(0));
    assert!(!status.warning && !status.oversized);
    assert_eq!(fx.core.memory(&fx.task, false)?, "");
    let project = fx.core.memory_status(&fx.task, true)?;
    assert_eq!(project.location, fx.project_location());
    assert_eq!((project.bytes, project.entries), (0, Some(0)));

    for (bytes, warning) in [(12287, false), (12288, true), (16384, true)] {
        fx.write(location, vec![b'a'; bytes])?;
        let status = fx.core.memory_status(&fx.task, false)?;
        assert_eq!(status.bytes, bytes as u64);
        assert_eq!(status.entries, Some(1));
        assert_eq!(status.warning, warning);
        assert!(!status.oversized);
    }

    // Chinese text is counted by UTF-8 bytes, not characters.
    fx.write(location, "中".repeat(4096))?;
    let status = fx.core.memory_status(&fx.task, false)?;
    assert_eq!((status.bytes, status.entries), (12288, Some(1)));
    assert!(status.warning && !status.oversized);

    // Over the hard limit the body is not decoded or counted.
    fx.write(location, vec![0xffu8; 16385])?;
    let status = fx.core.memory_status(&fx.task, false)?;
    assert_eq!(status.bytes, 16385);
    assert_eq!(status.entries, None);
    assert!(status.warning && status.oversized);
    let error = fx.core.memory(&fx.task, false).unwrap_err().to_string();
    assert!(error.contains("16 KiB"), "{error}");

    // A small invalid index is a real error, never an empty state.
    fx.write(location, [0xffu8, 0xfe, 0xfd])?;
    let error = fx
        .core
        .memory_status(&fx.task, false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("UTF-8"), "{error}");

    let path = fx.home.path().join(location);
    fs::remove_file(&path)?;
    fs::create_dir_all(&path)?;
    let error = fx
        .core
        .memory_status(&fx.task, false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("普通文件"), "{error}");
    Ok(())
}

#[test]
fn v1011_memory_context_ranking_sources_and_disabled() -> Result<()> {
    let fx = Fixture::new()?;
    let project_location = fx.project_location();
    let project_text =
        "发布用 xtask\n编译用 cargo\n\n编译优化 cargo\n编译测试\n编译指南\n编译用 cargo\n";
    let personal_text = "编译调优\n邮件偏好\n";
    fx.write(&project_location, project_text)?;
    fx.write("memory/INDEX.md", personal_text)?;

    let output = fx.core.memory_context(&fx.task, "t1", "编译 cargo")?;
    assert!(
        output.starts_with("\n\nMemory (reference only):"),
        "{output}"
    );
    assert!(output.contains(&format!("\n{project_location}:2 编译用 cargo")));
    assert!(output.contains(&format!("\n{project_location}:4 编译优化 cargo")));
    assert!(output.contains(&format!("\n{project_location}:5 编译测试")));
    assert!(!output.contains("编译指南"), "only three lines: {output}");
    assert!(
        !output.contains("编译调优"),
        "project hit skips personal: {output}"
    );
    assert_eq!(output.matches("编译用 cargo").count(), 1, "{output}");

    let output = fx.core.memory_context(&fx.task, "t1", "邮件")?;
    assert!(output.contains("\nmemory/INDEX.md:2 邮件偏好"), "{output}");
    assert!(!output.contains(&project_location), "{output}");

    assert_eq!(fx.core.memory_context(&fx.task, "t1", "不存在")?, "");
    for query in ["", "   ", "编", "a", "!!"] {
        assert_eq!(fx.core.memory_context(&fx.task, "t1", query)?, "");
    }
    assert!(!fx.core.memory_context(&fx.task, "t1", "编译!!")?.is_empty());

    // Project zero hits and missing project both fall back to personal.
    fx.write(&project_location, "发布用 xtask\n")?;
    let output = fx.core.memory_context(&fx.task, "t1", "编译")?;
    assert!(output.contains("\nmemory/INDEX.md:1 编译调优"), "{output}");
    assert!(!output.contains(&project_location), "{output}");
    fs::remove_file(fx.home.path().join(&project_location))?;
    let output = fx.core.memory_context(&fx.task, "t1", "编译")?;
    assert!(output.contains("\nmemory/INDEX.md:1 编译调优"), "{output}");

    // ASCII tokens fold case and keep underscores as one token.
    fx.write(&project_location, "Use Cargo_Build 2\n")?;
    for query in ["cargo_build", "CARGO_BUILD"] {
        let output = fx.core.memory_context(&fx.task, "t1", query)?;
        assert!(output.contains(&format!("\n{project_location}:1 Use Cargo_Build 2")));
    }
    assert_eq!(fx.core.memory_context(&fx.task, "t1", "cargo_buil")?, "");

    fx.core.set_memory(&fx.task, false)?;
    assert_eq!(fx.core.memory_context(&fx.task, "t1", "cargo_build")?, "");
    fx.core.set_memory(&fx.task, true)?;
    assert_eq!(
        fs::read_to_string(fx.home.path().join(&project_location))?,
        "Use Cargo_Build 2\n"
    );
    Ok(())
}

#[test]
fn v1011_memory_context_warns_oversized_layers_once_per_turn() -> Result<()> {
    let fx = Fixture::new()?;
    let project_location = fx.project_location();
    let secret = "SECRET_MEMORY_BODY".repeat(1000);
    let oversized = format!("{secret}编译");
    fx.write(&project_location, &oversized)?;
    fx.write("memory/INDEX.md", "邮件偏好\n")?;

    fx.activate(&fx.task, "turn-1");
    let output = fx.core.memory_context(&fx.task, "turn-1", "邮件")?;
    assert!(output.contains("\nmemory/INDEX.md:1 邮件偏好"), "{output}");
    assert!(!output.contains("SECRET_MEMORY_BODY"), "{output}");
    let warnings = || -> Result<Vec<_>> {
        Ok(fx
            .core
            .events(&fx.task, 0)?
            .into_iter()
            .filter(|event| event.kind == "memory.warning")
            .collect())
    };
    let events = warnings()?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].data["turnId"], "turn-1");
    assert_eq!(events[0].data["location"], project_location);
    assert_eq!(events[0].data["bytes"], oversized.len() as u64);
    assert!(!events[0].data.to_string().contains("SECRET_MEMORY_BODY"));

    // Same turn and layer warns once, and an invalid oversized body is skipped.
    fx.write(&project_location, vec![0xffu8; 16385])?;
    let output = fx.core.memory_context(&fx.task, "turn-1", "邮件")?;
    assert!(output.contains("\nmemory/INDEX.md:1 邮件偏好"), "{output}");
    assert_eq!(warnings()?.len(), 1);

    // A later turn gets its own warning for an oversized personal layer.
    fx.write(&project_location, "发布用 xtask\n")?;
    fx.write("memory/INDEX.md", vec![0xffu8; 16385])?;
    fx.activate(&fx.task, "turn-2");
    assert_eq!(fx.core.memory_context(&fx.task, "turn-2", "邮件")?, "");
    assert_eq!(fx.core.memory_context(&fx.task, "turn-2", "邮件")?, "");
    let events = warnings()?;
    assert_eq!(events.len(), 2);
    let personal = events
        .iter()
        .find(|event| event.data["turnId"] == "turn-2")
        .unwrap();
    assert_eq!(personal.data["location"], "memory/INDEX.md");
    assert_eq!(personal.data["bytes"], 16385);

    // Even a query without valid terms surfaces an oversized layer.
    fx.write("memory/INDEX.md", "邮件偏好\n")?;
    fx.write(&project_location, &oversized)?;
    fx.activate(&fx.task, "turn-3");
    assert_eq!(fx.core.memory_context(&fx.task, "turn-3", "")?, "");
    assert_eq!(warnings()?.len(), 3);

    // Disabled memory neither reads nor warns.
    fx.activate(&fx.task, "turn-4");
    fx.core.set_memory(&fx.task, false)?;
    assert_eq!(fx.core.memory_context(&fx.task, "turn-4", "邮件")?, "");
    assert_eq!(warnings()?.len(), 3);
    Ok(())
}

#[test]
fn v1011_memory_context_bounds_output_and_preserves_utf8() -> Result<()> {
    let fx = Fixture::new()?;
    let location = fx.project_location();
    let line1 = format!("关键字{}", "汉".repeat(1500));
    let line2 = format!("{}{}", "\"\\".repeat(1200), "关键字");
    let line3 = format!("前缀关键字{}", "尾".repeat(1500));
    let original = format!("{line1}\n{line2}\n{line3}\n");
    assert!(
        original.len() < 16384,
        "fixture must stay inside the index limit"
    );
    fx.write(&location, &original)?;
    assert!(!fx.core.memory_status(&fx.task, true)?.oversized);

    let output = fx.core.memory_context(&fx.task, "t1", "关键字")?;
    assert!(!output.is_empty());
    assert!(output.len() <= 4096, "{}", output.len());
    assert!(serde_json::to_vec(&output)?.len() <= 4096);
    assert!(output.contains('…'));
    assert!(output.contains("关键字"));
    for line in 1..=3 {
        assert!(
            output.contains(&format!("\n{location}:{line} ")),
            "{output}"
        );
    }
    assert_eq!(
        fs::read_to_string(fx.home.path().join(&location))?,
        original
    );
    Ok(())
}

#[test]
fn v1011_memory_save_conflicts_limits_and_disabled() -> Result<()> {
    let fx = Fixture::new()?;
    let location = "memory/INDEX.md";
    let path = fx.home.path().join(location);

    fx.core.save_memory(&fx.task, false, "", "一\n")?;
    assert_eq!(fx.core.memory(&fx.task, false)?, "一\n");
    let error = fx
        .core
        .save_memory(&fx.task, false, "一", "二\n")
        .unwrap_err()
        .to_string();
    assert!(error.contains("重新加载"), "{error}");
    assert_eq!(fs::read_to_string(&path)?, "一\n");

    let too_large = "x".repeat(16385);
    let error = fx
        .core
        .save_memory(&fx.task, false, "一\n", &too_large)
        .unwrap_err()
        .to_string();
    assert!(error.contains("16 KiB"), "{error}");
    assert_eq!(fs::read_to_string(&path)?, "一\n");

    let full = "x".repeat(16384);
    fx.core.save_memory(&fx.task, false, "一\n", &full)?;
    let status = fx.core.memory_status(&fx.task, false)?;
    assert_eq!((status.bytes, status.entries), (16384, Some(1)));
    assert!(status.warning && !status.oversized);
    fx.core.save_memory(&fx.task, false, &full, "一\n")?;

    fx.core.set_memory(&fx.task, false)?;
    let error = fx
        .core
        .save_memory(&fx.task, false, "一\n", "二\n")
        .unwrap_err()
        .to_string();
    assert!(error.contains("已关闭"), "{error}");
    assert_eq!(fs::read_to_string(&path)?, "一\n");

    fx.core.set_memory(&fx.task, true)?;
    fs::write(&path, "z".repeat(16385))?;
    let error = fx
        .core
        .save_memory(&fx.task, false, "一\n", "二\n")
        .unwrap_err()
        .to_string();
    assert!(error.contains("16 KiB"), "{error}");
    assert_eq!(fs::read(&path)?.len(), 16385);

    fs::remove_file(&path)?;
    let error = fx
        .core
        .save_memory(&fx.task, false, "一\n", "二\n")
        .unwrap_err()
        .to_string();
    assert!(error.contains("重新加载"), "{error}");
    Ok(())
}

#[test]
fn v1011_memory_candidates_validation_and_isolation() -> Result<()> {
    let fx = Fixture::new()?;
    let other = fx.add_task("task-2")?;
    fx.activate(&fx.task, "t1");

    assert!(fx.core.suggest_memory(&fx.task, "t1", "  \n").is_err());
    let too_long = "a".repeat(4097);
    assert!(fx.core.suggest_memory(&fx.task, "t1", &too_long).is_err());
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, None);
    assert!(!fx
        .core
        .events(&fx.task, 0)?
        .iter()
        .any(|event| event.kind == "memory.suggested"));

    let max = "a".repeat(4096);
    fx.core.suggest_memory(&fx.task, "t1", &max)?;
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, Some(max.clone()));
    assert!(fx.core.suggest_memory(&fx.task, "t1", "again").is_err());
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, Some(max.clone()));
    assert_eq!(fx.core.memory_candidate(&other, "t1")?, None);

    // Switching turns keeps the earlier candidate available.
    fx.activate(&fx.task, "t2");
    fx.core.suggest_memory(&fx.task, "t2", "第二条")?;
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, Some(max.clone()));
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t2")?,
        Some("第二条".into())
    );

    // Closing one task clears only its candidates.
    fx.activate(&other, "t1");
    fx.core.suggest_memory(&other, "t1", "B候选")?;
    fx.core.set_memory(&other, false)?;
    assert_eq!(fx.core.memory_candidate(&other, "t1")?, None);
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t2")?,
        Some("第二条".into())
    );
    assert!(fx.core.suggest_memory(&other, "t1", "再试").is_err());

    fx.core.resolve_memory_candidate(&fx.task, "t1", None)?;
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, None);
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t2")?,
        Some("第二条".into())
    );
    let error = fx
        .core
        .resolve_memory_candidate(&fx.task, "t1", None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("记忆建议已失效"), "{error}");
    assert!(fx.core.suggest_memory(&fx.task, "t1", "重提").is_err());

    let events = fx.core.events(&fx.task, 0)?;
    let suggested: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "memory.suggested")
        .collect();
    assert_eq!(suggested.len(), 2);
    for event in suggested {
        assert_eq!(event.data, json!({"turnId": event.data["turnId"]}));
        assert_eq!(event.data.as_object().unwrap().len(), 1);
        assert!(!event.data.to_string().contains(&max));
        assert!(!event.data.to_string().contains("第二条"));
    }
    let resolved: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "memory.resolved")
        .collect();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].data, json!({"turnId":"t1","saved":false}));
    Ok(())
}

#[test]
fn v1011_memory_candidate_resolution_conflicts_and_append() -> Result<()> {
    let fx = Fixture::new()?;
    fx.activate(&fx.task, "t1");
    fx.core.suggest_memory(&fx.task, "t1", "原始建议")?;
    let save = |project, expected: &str, text: &str| {
        Some(MemorySave {
            project,
            expected: expected.into(),
            text: text.into(),
        })
    };

    let error = fx
        .core
        .resolve_memory_candidate(&fx.task, "t1", save(true, "过期", "记录"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("重新加载"), "{error}");
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t1")?,
        Some("原始建议".into())
    );
    assert!(!fx.home.path().join(fx.project_location()).exists());
    assert!(!fx
        .core
        .events(&fx.task, 0)?
        .iter()
        .any(|event| event.kind == "memory.resolved"));

    let too_long = "x".repeat(16385);
    let error = fx
        .core
        .resolve_memory_candidate(&fx.task, "t1", save(true, "", &too_long))
        .unwrap_err()
        .to_string();
    assert!(error.contains("16 KiB"), "{error}");
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t1")?,
        Some("原始建议".into())
    );

    let error = fx
        .core
        .resolve_memory_candidate(&fx.task, "t1", save(true, "", " \n"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("不能为空"), "{error}");
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t1")?,
        Some("原始建议".into())
    );

    fx.core
        .resolve_memory_candidate(&fx.task, "t1", save(true, "", "记录一"))?;
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, None);
    assert_eq!(fx.core.memory(&fx.task, true)?, "记录一");
    let events = fx.core.events(&fx.task, 0)?;
    let resolved: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "memory.resolved")
        .collect();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].data, json!({"turnId":"t1","saved":true}));
    let error = fx
        .core
        .resolve_memory_candidate(&fx.task, "t1", None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("记忆建议已失效"), "{error}");
    assert_eq!(fx.core.memory(&fx.task, true)?, "记录一");

    // Appending inserts exactly one newline when expected lacks one.
    fx.activate(&fx.task, "t2");
    fx.core.suggest_memory(&fx.task, "t2", "记录二")?;
    fx.core
        .resolve_memory_candidate(&fx.task, "t2", save(true, "记录一", "记录二"))?;
    assert_eq!(fx.core.memory(&fx.task, true)?, "记录一\n记录二");

    fx.core
        .save_memory(&fx.task, true, "记录一\n记录二", "记录一\n记录二\n")?;
    fx.activate(&fx.task, "t3");
    fx.core.suggest_memory(&fx.task, "t3", "记录三")?;
    fx.core
        .resolve_memory_candidate(&fx.task, "t3", save(true, "记录一\n记录二\n", "记录三"))?;
    assert_eq!(fx.core.memory(&fx.task, true)?, "记录一\n记录二\n记录三");

    // The chosen layer receives the candidate; the other layer is untouched.
    fx.activate(&fx.task, "t4");
    fx.core.suggest_memory(&fx.task, "t4", "个人记录")?;
    fx.core
        .resolve_memory_candidate(&fx.task, "t4", save(false, "", "个人记录"))?;
    assert_eq!(fx.core.memory(&fx.task, false)?, "个人记录");
    assert_eq!(fx.core.memory(&fx.task, true)?, "记录一\n记录二\n记录三");
    assert_eq!(
        fx.core
            .events(&fx.task, 0)?
            .iter()
            .filter(|event| event.kind == "memory.resolved" && event.data["saved"] == true)
            .count(),
        4
    );
    Ok(())
}

#[test]
fn v1011_memory_candidates_are_serialized_under_concurrency() -> Result<()> {
    let fx = Fixture::new()?;
    fx.activate(&fx.task, "t1");

    let barrier = Arc::new(Barrier::new(4));
    let handles: Vec<_> = (0..4)
        .map(|index| {
            let core = fx.core.clone();
            let task = fx.task.clone();
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                core.suggest_memory(&task, "t1", &format!("候选{index}"))
            })
        })
        .collect();
    let outcomes: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    let candidate = fx.core.memory_candidate(&fx.task, "t1")?.unwrap();
    assert!(candidate.starts_with("候选"), "{candidate}");
    assert_eq!(
        fx.core
            .events(&fx.task, 0)?
            .iter()
            .filter(|event| event.kind == "memory.suggested")
            .count(),
        1
    );

    let barrier = Arc::new(Barrier::new(2));
    let saver = {
        let core = fx.core.clone();
        let task = fx.task.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            barrier.wait();
            core.resolve_memory_candidate(
                &task,
                "t1",
                Some(MemorySave {
                    project: true,
                    expected: String::new(),
                    text: "并发保存".into(),
                }),
            )
        })
    };
    let discarder = {
        let core = fx.core.clone();
        let task = fx.task.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            barrier.wait();
            core.resolve_memory_candidate(&task, "t1", None)
        })
    };
    let results = [saver.join().unwrap(), discarder.join().unwrap()];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, None);
    let events = fx.core.events(&fx.task, 0)?;
    let resolved: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "memory.resolved")
        .collect();
    assert_eq!(resolved.len(), 1);
    if resolved[0].data["saved"] == true {
        assert_eq!(fx.core.memory(&fx.task, true)?, "并发保存");
    } else {
        assert_eq!(fx.core.memory(&fx.task, true)?, "");
    }

    // Closing memory races with proposing: either the proposal is rejected or
    // closing clears it before returning.
    fx.activate(&fx.task, "t2");
    let barrier = Arc::new(Barrier::new(2));
    let suggester = {
        let core = fx.core.clone();
        let task = fx.task.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            barrier.wait();
            core.suggest_memory(&task, "t2", "关闭竞争")
        })
    };
    let closer = {
        let core = fx.core.clone();
        let task = fx.task.clone();
        let barrier = barrier.clone();
        thread::spawn(move || {
            barrier.wait();
            core.set_memory(&task, false)
        })
    };
    let _ = suggester.join().unwrap();
    closer.join().unwrap()?;
    assert!(!fx.core.memory_enabled(&fx.task)?);
    assert_eq!(fx.core.memory_candidate(&fx.task, "t2")?, None);
    Ok(())
}

#[test]
fn v1011_memory_candidates_do_not_survive_restart() -> Result<()> {
    let home = tempfile::tempdir()?;
    let task = "task-restart".to_owned();
    {
        let core = Core::open(home.path().to_owned())?;
        seed_task(&core, &home.path().join("repo-root"), &task)?;
        core.set_memory(&task, true)?;
        core.active()?.insert(
            task.clone(),
            Active {
                turn: "t1".into(),
                ..Default::default()
            },
        );
        core.suggest_memory(&task, "t1", "重启前的候选")?;
        assert_eq!(
            core.memory_candidate(&task, "t1")?,
            Some("重启前的候选".into())
        );
    }
    let core = Core::open(home.path().to_owned())?;
    assert_eq!(core.memory_candidate(&task, "t1")?, None);
    let error = core
        .resolve_memory_candidate(&task, "t1", None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("记忆建议已失效"), "{error}");
    let suggested: Vec<_> = core
        .events(&task, 0)?
        .into_iter()
        .filter(|event| event.kind == "memory.suggested")
        .collect();
    assert_eq!(suggested.len(), 1);
    assert_eq!(suggested[0].data.as_object().unwrap().len(), 1);
    assert!(!suggested[0].data.to_string().contains("重启前的候选"));
    Ok(())
}

#[cfg(all(test, windows))]
fn wait_task(core: &Core, task: &str) -> Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let current = core.task(task)?;
        if current.state == "READY_FOR_REVIEW" {
            return Ok(());
        }
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "任务未完成：{}",
            current.state
        );
        thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[cfg(all(test, windows))]
#[test]
fn v1011_acp_failed_load_uses_only_current_prompt_for_memory() -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let fixture = crate::workspace::desktop()?;
    let args = vec!["--acp-fixture".into(), "--fail-load".into()];
    let engine = core.add_engine("fixture", &fixture, &args)?;
    core.probe_engine(&engine)?;
    let task = core.create_with_engine(&repo_id, "记忆恢复", false, Some(&engine))?;

    // The first turn records history mentioning 编译 while memory is still off.
    core.prompt(&task, "上一轮讨论编译")?;
    wait_task(&core, &task)?;
    let original = core.external_session(&task)?.unwrap();
    let cursor = core.events(&task, 0)?.last().map_or(0, |event| event.seq);

    core.set_memory(&task, true)?;
    core.save_memory(&task, true, "", "编译用 cargo\n")?;
    core.save_memory(&task, false, "", "\n邮件偏好\n")?;
    core.prompt(&task, "本轮问邮件")?;
    wait_task(&core, &task)?;

    let events = core.events(&task, cursor)?;
    let recovered = events
        .iter()
        .find(|event| event.kind == "acp.recovered")
        .expect("session/load should fall back to rebuilt history");
    assert_eq!(recovered.data["previousSession"], original);
    let session = events
        .iter()
        .find(|event| event.kind == "acp.session")
        .expect("rebuilt session should be recorded");
    assert_eq!(session.data["restored"], false);
    let reply: String = events
        .iter()
        .filter(|event| event.data["role"] == "agent")
        .filter_map(|event| event.data["chunk"].as_str())
        .collect();
    assert!(reply.contains("上一轮讨论编译"), "{reply}");
    assert!(reply.contains("本轮问邮件"), "{reply}");
    assert!(reply.contains("\nmemory/INDEX.md:2 邮件偏好"), "{reply}");
    assert!(!reply.contains("编译用 cargo"), "{reply}");
    assert!(!reply.contains("projects/"), "{reply}");
    Ok(())
}

#[test]
fn budget_without_prices_fails_closed() -> Result<()> {
    let fixture = Fixture::new()?;
    let db = fixture.core.db()?;
    let task = &fixture.task;
    // No budget: missing prices only mean unknown cost, not an error.
    check_budget_with(&db, task, None, None)?;
    // Budget without prices could never trigger; it must fail loudly.
    let err = check_budget_with(&db, task, Some("1.0"), None).unwrap_err();
    assert!(err.to_string().contains("未配置"), "{err}");
    // Malformed prices are rejected at dispatch, not after spending.
    assert!(check_budget_with(&db, task, Some("1.0"), Some("oops")).is_err());
    assert!(check_budget_with(&db, task, Some("1.0"), Some("[-1,0,0]")).is_err());
    // Budget with valid prices and no usage passes.
    check_budget_with(&db, task, Some("1.0"), Some("[3,0.3,15]"))?;
    // A zero-token turn costs nothing even when its price was unknown.
    crate::event_log::append(
        &db,
        task,
        "kernel.usage",
        json!({"input":0,"output":0,"estimatedCostUsd":null}),
    )?;
    check_budget_with(&db, task, Some("1.0"), Some("[3,0.3,15]"))?;
    // Local builtin estimates never called a model and cost nothing, so a
    // null cost there must not poison a correctly configured budget (#250).
    crate::event_log::append(
        &db,
        task,
        "kernel.usage",
        json!({"source":"vela-builtin-estimate","input":100,"output":10,"estimatedCostUsd":null}),
    )?;
    check_budget_with(&db, task, Some("1.0"), Some("[3,0.3,15]"))?;
    // Past model usage with unknown cost was recorded as 0, so the budget
    // total cannot be trusted for this task even after prices are configured.
    crate::event_log::append(
        &db,
        task,
        "kernel.usage",
        json!({"source":"model-jsonl","input":100,"output":10,"estimatedCostUsd":null}),
    )?;
    let err = check_budget_with(&db, task, Some("1.0"), Some("[3,0.3,15]")).unwrap_err();
    assert!(err.to_string().contains("费用未知"), "{err}");
    Ok(())
}

#[test]
fn budget_unknown_compact_cost_still_blocks() -> Result<()> {
    // Compact summaries are real model calls: unknown cost there still
    // blocks, unlike zero-cost local estimates.
    let fixture = Fixture::new()?;
    let db = fixture.core.db()?;
    crate::event_log::append(
        &db,
        &fixture.task,
        "kernel.usage",
        json!({"source":"compact-summary","input":100,"output":10,"estimatedCostUsd":null}),
    )?;
    let err = check_budget_with(&db, &fixture.task, Some("1.0"), Some("[3,0.3,15]")).unwrap_err();
    assert!(err.to_string().contains("费用未知"), "{err}");
    Ok(())
}

#[test]
fn budget_with_known_cost_still_triggers() -> Result<()> {
    let fixture = Fixture::new()?;
    let db = fixture.core.db()?;
    db.execute(
        "INSERT INTO usage_ledger(task_id,session_id,engine_id,model_id,\
         fresh_input_tokens,cached_input_tokens,output_tokens,created_at,estimated_cost_usd) \
         VALUES(?1,'session-'||?1,'kernel','model-jsonl',100,0,10,0,1.5)",
        [&fixture.task],
    )?;
    let err = check_budget_with(&db, &fixture.task, Some("1.0"), Some("[3,0.3,15]")).unwrap_err();
    assert!(err.to_string().contains("达到任务预算"), "{err}");
    check_budget_with(&db, &fixture.task, Some("2.0"), Some("[3,0.3,15]"))?;
    Ok(())
}

#[test]
fn memory_save_retry_after_landed_write_does_not_duplicate() -> Result<()> {
    // Simulates persist succeeding but the event commit failing: the file
    // already holds the appended candidate, no memory.saved/resolved event
    // exists, and the candidate is still open.
    let fx = Fixture::new()?;
    let save = |expected: &str, text: &str| {
        Some(MemorySave {
            project: true,
            expected: expected.into(),
            text: text.into(),
        })
    };
    let resolved_saved = |fx: &Fixture| -> Result<usize> {
        Ok(fx
            .core
            .events(&fx.task, 0)?
            .iter()
            .filter(|event| event.kind == "memory.resolved" && event.data["saved"] == true)
            .count())
    };

    // Retry with the original baseline: only the events are recorded.
    fx.activate(&fx.task, "t1");
    fx.core.suggest_memory(&fx.task, "t1", "记录一")?;
    fx.write(&fx.project_location(), "旧记录\n记录一")?;
    fx.core
        .resolve_memory_candidate(&fx.task, "t1", save("旧记录", "记录一"))?;
    assert_eq!(fx.core.memory(&fx.task, true)?, "旧记录\n记录一");
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, None);
    assert_eq!(resolved_saved(&fx)?, 1);

    // Reload first, then retry with the landed content as the baseline: the
    // landed marker keeps the retry from appending the text again.
    fx.activate(&fx.task, "t2");
    fx.core.suggest_memory(&fx.task, "t2", "记录二")?;
    fx.write(&fx.project_location(), "旧记录\n记录一\n记录二")?;
    {
        let mut candidates = fx.core.candidates()?;
        let key = (fx.task.clone(), "t2".to_owned());
        let mut candidate = decode_candidate(candidates.get(&key).unwrap()).unwrap();
        candidate.landed = Some(LandedMemory {
            project: true,
            text: "记录二".into(),
            content: "旧记录\n记录一\n记录二".into(),
        });
        candidates.insert(key, encode_candidate(&candidate));
    }
    // A landed candidate can no longer be ignored away.
    let error = fx
        .core
        .resolve_memory_candidate(&fx.task, "t2", None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("已写入文件"), "{error}");
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t2")?,
        Some("记录二".into())
    );
    fx.core
        .resolve_memory_candidate(&fx.task, "t2", save("旧记录\n记录一\n记录二", "记录二"))?;
    assert_eq!(fx.core.memory(&fx.task, true)?, "旧记录\n记录一\n记录二");
    assert_eq!(resolved_saved(&fx)?, 2);

    // Whole-file save retry with the old baseline is likewise idempotent.
    fx.core
        .save_memory(&fx.task, true, "旧记录", "旧记录\n记录一\n记录二")?;
    assert_eq!(fx.core.memory(&fx.task, true)?, "旧记录\n记录一\n记录二");
    Ok(())
}

#[test]
fn landed_candidate_of_deleted_bot_only_records_events() -> Result<()> {
    // issue #477：候选文本在 Bot 删除前已落盘（landed 标记）、
    // 事件未提交时，删除后重试只补记事件，不写共享记忆；
    // 改成新文本则拒绝，不能借 landed 通道写新内容。
    let fx = Fixture::new()?;
    let save = |text: &str| {
        Some(MemorySave {
            project: true,
            expected: "旧记录".into(),
            text: text.into(),
        })
    };
    fx.activate(&fx.task, "t1");
    fx.core.suggest_memory(&fx.task, "t1", "记录一")?;
    let bot_location = format!("bots/bot-1/projects/{}/memory/INDEX.md", fx.repo);
    fx.write(&bot_location, "旧记录\n记录一")?;
    {
        let mut candidates = fx.core.candidates()?;
        let key = (fx.task.clone(), "t1".to_owned());
        let mut candidate = decode_candidate(candidates.get(&key).unwrap()).unwrap();
        candidate.landed = Some(LandedMemory {
            project: true,
            text: "记录一".into(),
            content: "旧记录\n记录一".into(),
        });
        candidates.insert(key, encode_candidate(&candidate));
    }
    fx.core.db()?.execute(
        "INSERT INTO bot_task_tombstones(task_id,bot_id,bot_name,deleted_at)
         VALUES(?1,'bot-1','Matcha',0)",
        [&fx.task],
    )?;

    let error = fx
        .core
        .resolve_memory_candidate(&fx.task, "t1", save("别的记录"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("已删除"), "{error}");
    assert_eq!(
        fx.core.memory_candidate(&fx.task, "t1")?,
        Some("记录一".into())
    );

    fx.core
        .resolve_memory_candidate(&fx.task, "t1", save("记录一"))?;
    assert_eq!(fx.core.memory_candidate(&fx.task, "t1")?, None);
    assert_eq!(
        fs::read_to_string(fx.home.path().join(&bot_location))?,
        "旧记录\n记录一"
    );
    assert!(!fx.home.path().join(fx.project_location()).exists());
    assert!(!fx.home.path().join("memory/INDEX.md").exists());
    assert_eq!(
        fx.core
            .events(&fx.task, 0)?
            .iter()
            .filter(|event| event.kind == "memory.resolved" && event.data["saved"] == true)
            .count(),
        1
    );
    Ok(())
}
