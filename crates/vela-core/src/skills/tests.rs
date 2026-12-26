use super::{valid_name, SkillStatus};
use crate::{append, workspace, Active, Core};
use rusqlite::params;
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

fn env_kind() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        "wsl"
    }
}

fn add_repo(core: &Core, root: &Path, id: &str) -> String {
    fs::create_dir_all(root).unwrap();
    let (_, hash) = workspace::load(root).unwrap();
    core.db()
        .unwrap()
        .execute(
            "INSERT INTO repositories(id,name,root_path,env_kind,trusted_config_hash,trusted_at,created_at) VALUES(?1,?1,?2,?3,?4,1,1)",
            params![id, root.to_string_lossy(), env_kind(), hash],
        )
        .unwrap();
    hash
}

fn add_task(core: &Core, id: &str, repo: &str) {
    let engine = crate::kernel::ENGINE_ID;
    let db = core.db().unwrap();
    db.execute(
        "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,state,created_at,updated_at) VALUES(?1,?2,'vela','local','workspaceWrite',?3,?1,'READY_FOR_REVIEW',1,1)",
        params![id, repo, engine],
    )
    .unwrap();
    db.execute(
        "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES(?1,?2,?3,1)",
        params![format!("session-{id}"), id, engine],
    )
    .unwrap();
}

fn setup() -> (tempfile::TempDir, Arc<Core>, String) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let core = Core::open(home).unwrap();
    let repo = dir.path().join("repo");
    add_repo(&core, &repo, "r1");
    add_task(&core, "t1", "r1");
    (dir, core, "t1".into())
}

fn write_skill(home: &Path, name: &str, extra: &str, body: &str) {
    let dir = home.join("skills").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: 审查改动\n{extra}---\n{body}"),
    )
    .unwrap();
}

fn write_raw(home: &Path, dirname: &str, header: &str, body: &str) {
    let dir = home.join("skills").join(dirname);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), format!("---\n{header}---\n{body}")).unwrap();
}

fn status(core: &Core, task: Option<&str>, name: &str) -> SkillStatus {
    core.skills(task)
        .unwrap()
        .into_iter()
        .find(|item| item.name == name)
        .unwrap()
}

fn trust_review(core: &Core, task: &str) -> String {
    let preview = core.preview_skill("review").unwrap();
    core.trust_skill(task, "review", Some(&preview.digest))
        .unwrap();
    preview.digest
}

fn active_pending(core: &Core, task: &str, turn: &str, name: &str) {
    core.active().unwrap().insert(
        task.to_owned(),
        Active {
            turn: turn.to_owned(),
            pending_skill: Some(name.to_owned()),
            ..Default::default()
        },
    );
}

fn active(core: &Core, task: &str, turn: &str, name: &str, digest: &str) {
    core.active().unwrap().insert(
        task.to_owned(),
        Active {
            turn: turn.to_owned(),
            skills: BTreeMap::from([(name.to_owned(), digest.to_owned())]),
            ..Default::default()
        },
    );
}

#[test]
fn v1011_skill_discovery_validates_headers_and_preview() {
    let (dir, core, task) = setup();
    let home = &core.home;
    assert!(core.skills(None).unwrap().is_empty());
    fs::create_dir_all(home.join("skills")).unwrap();
    fs::write(home.join("skills/README.md"), "ignored").unwrap();
    fs::create_dir_all(home.join("skills/empty")).unwrap();

    write_skill(
        home,
        "review",
        "version: 1.2.3\nsource: team\nmetadata:\n  version: '9.9'\nallowed-tools: shell:*\n",
        "BODY_ONLY\n",
    );
    let dir_review = home.join("skills/review");
    fs::create_dir_all(dir_review.join("references")).unwrap();
    fs::write(dir_review.join("references/check.md"), "REF_ONLY\n").unwrap();
    fs::write(dir_review.join("notes.txt"), "not authorized").unwrap();
    write_skill(
        home,
        "meta",
        "metadata:\n  version: '2.0'\ndisable-model-invocation: true\n",
        "META\n",
    );
    core.refresh_skills().unwrap();
    let items = core.skills(Some(&task)).unwrap();
    assert_eq!(
        items.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["meta", "review"]
    );
    let review = status(&core, Some(&task), "review");
    assert!(review.valid && !review.trusted && review.enabled);
    assert_eq!(review.version, "1.2.3");
    assert_eq!(review.source, "team");
    assert_eq!(review.path, "skills/review/SKILL.md");
    assert!(review.reason.as_deref().unwrap().contains("尚未信任"));
    assert!(review.digest.is_none());
    assert!(review.triggers == 0 && review.feedback_count == 0 && review.useful_count == 0);
    let meta = status(&core, Some(&task), "meta");
    assert_eq!(meta.version, "2.0");
    assert_eq!(meta.source, "local");
    assert!(meta.disable_model_invocation);
    let serialized = serde_json::to_value(&meta).unwrap();
    assert!(serialized.get("digest").is_none());
    assert_eq!(serialized["globalEnabled"], true);
    assert_eq!(serialized["disableModelInvocation"], true);
    let preview = core.preview_skill("review").unwrap();
    assert_eq!(preview.files, ["SKILL.md", "references/check.md"]);
    assert_eq!(preview.version, "1.2.3");
    assert_eq!(preview.source, "team");
    assert_eq!(preview.digest.len(), 64);
    assert!(preview
        .digest
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));

    // Unversioned skills are visible; invalid items stay isolated from good ones.
    write_skill(home, "plain", "", "PLAIN\n");
    write_raw(
        home,
        "bad-desc",
        "name: bad-desc\ndescription: [SECRET_VALUE]\n",
        "X\n",
    );
    write_raw(home, "wrong-name", "name: other\ndescription: d\n", "X\n");
    write_skill(home, "Bad", "", "X\n");
    write_skill(
        home,
        "too-long",
        &format!("compatibility: {}\n", "x".repeat(501)),
        "X\n",
    );
    write_raw(
        home,
        "too-many",
        &format!("name: too-many\ndescription: {}\n", "x".repeat(1025)),
        "X\n",
    );
    write_raw(
        home,
        "dup-key",
        "name: dup-key\ndescription: 重复\ndescription: 重复\n",
        "X\n",
    );
    write_skill(
        home,
        "bad-bool",
        "disable-model-invocation: yes-please\n",
        "X\n",
    );
    write_skill(home, "bad-meta", "metadata:\n  version: 2\n", "X\n");
    core.refresh_skills().unwrap();
    let plain = status(&core, Some(&task), "plain");
    assert!(plain.valid);
    assert_eq!(plain.version, "未标版本");
    for name in [
        "bad-desc",
        "wrong-name",
        "Bad",
        "too-long",
        "too-many",
        "dup-key",
        "bad-bool",
        "bad-meta",
    ] {
        let item = status(&core, Some(&task), name);
        assert!(!item.valid, "{name} should be invalid");
        assert!(item.reason.is_some(), "{name} needs a reason");
        assert!(!item.reason.as_deref().unwrap().contains("SECRET_VALUE"));
    }
    // A normal subdirectory without SKILL.md is ignored.
    assert!(core
        .skills(Some(&task))
        .unwrap()
        .iter()
        .all(|item| item.name != "empty"));
    let _ = dir;
}

#[test]
fn v1011_skill_header_limits_and_crlf_boundaries() {
    let (dir, core, task) = setup();
    let home = &core.home;
    assert!(valid_name(&"a".repeat(64)));
    assert!(!valid_name(&"a".repeat(65)));
    assert!(!valid_name("a--b"));
    assert!(!valid_name("-a"));
    assert!(!valid_name("a-"));
    assert!(!valid_name("A"));
    assert!(!valid_name("a_b"));
    assert!(valid_name("review-2"));
    let fields = "name: exact\ndescription: d\n";
    // Unknown fields are ignored, so padding can place the header exactly at 16 KiB.
    let pad_len =
        16 * 1024 - "---\n".len() - fields.len() - "padding: \"\"\n".len() - "---\n".len();
    write_raw(
        home,
        "exact",
        &format!("{fields}padding: \"{}\"\n", "x".repeat(pad_len)),
        "BODY\n",
    );
    core.refresh_skills().unwrap();
    let exact = status(&core, Some(&task), "exact");
    assert!(exact.valid, "{:?}", exact.reason);
    assert!(fs::read(home.join("skills/exact/SKILL.md")).unwrap().len() > 16 * 1024);
    let over_fields = "name: over\ndescription: d\n";
    let over_pad =
        16 * 1024 + 1 - "---\n".len() - over_fields.len() - "padding: \"\"\n".len() - "---\n".len();
    write_raw(
        home,
        "over",
        &format!("{over_fields}padding: \"{}\"\n", "x".repeat(over_pad)),
        "BODY\n",
    );
    core.refresh_skills().unwrap();
    let over = status(&core, Some(&task), "over");
    assert!(!over.valid);
    assert!(over.reason.as_deref().unwrap().contains("16 KiB"));

    write_raw(
        home,
        "desc-1024",
        &format!("name: desc-1024\ndescription: {}\n", "x".repeat(1024)),
        "BODY\n",
    );
    write_skill(
        home,
        "compat-500",
        &format!("compatibility: {}\n", "x".repeat(500)),
        "BODY\n",
    );
    let crlf = home.join("skills/crlf");
    fs::create_dir_all(&crlf).unwrap();
    fs::write(
        crlf.join("SKILL.md"),
        "---\r\nname: crlf\r\ndescription: d\r\n---\r\nBODY\r\n",
    )
    .unwrap();
    core.refresh_skills().unwrap();
    assert!(status(&core, Some(&task), "desc-1024").valid);
    assert!(status(&core, Some(&task), "compat-500").valid);
    let preview = core.preview_skill("crlf").unwrap();
    core.trust_skill(&task, "crlf", Some(&preview.digest))
        .unwrap();
    let crlf_item = status(&core, Some(&task), "crlf");
    assert!(crlf_item.valid && crlf_item.trusted);
    let body = core
        .skill_content(&task, "crlf", &preview.digest, None)
        .unwrap();
    assert_eq!(body, json!({"text": "BODY\r\n"}));
    let _ = dir;
}

#[test]
fn v1011_skill_trust_content_and_resource_limits() {
    let (dir, core, task) = setup();
    let home = &core.home;
    write_skill(home, "review", "", "BODY_ONLY\n");
    let root = home.join("skills/review");
    fs::create_dir_all(root.join("references")).unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("references/check.md"), "REF_ONLY\n").unwrap();
    fs::write(root.join("assets/bin.dat"), [0u8, 1, 2, 255]).unwrap();
    fs::write(root.join("references/big.txt"), "a".repeat(64 * 1024 + 1)).unwrap();
    fs::write(root.join("assets/big.bin"), vec![0u8; 64 * 1024 + 7]).unwrap();
    core.refresh_skills().unwrap();
    let preview = core.preview_skill("review").unwrap();
    assert_eq!(
        preview.files,
        [
            "SKILL.md",
            "assets/big.bin",
            "assets/bin.dat",
            "references/big.txt",
            "references/check.md"
        ]
    );
    assert!(core
        .check_skill(&task, "review", &preview.digest, true)
        .is_err());
    assert!(core
        .trust_skill(&task, "review", Some("0".repeat(64).as_str()))
        .is_err());
    core.trust_skill(&task, "review", Some(&preview.digest))
        .unwrap();
    let item = status(&core, Some(&task), "review");
    assert!(item.valid && item.trusted && item.enabled);
    assert_eq!(item.digest.as_deref(), Some(preview.digest.as_str()));
    core.check_skill(&task, "review", &preview.digest, true)
        .unwrap();
    let body = core
        .skill_content(&task, "review", &preview.digest, None)
        .unwrap();
    assert_eq!(body, json!({"text": "BODY_ONLY\n"}));
    let reference = core
        .skill_content(
            &task,
            "review",
            &preview.digest,
            Some("references/check.md"),
        )
        .unwrap();
    assert_eq!(reference, json!({"text": "REF_ONLY\n"}));
    let binary = core
        .skill_content(&task, "review", &preview.digest, Some("assets/bin.dat"))
        .unwrap();
    assert_eq!(
        binary,
        json!({"path": "assets/bin.dat", "bytes": 4, "binary": true})
    );
    let big_bin = core
        .skill_content(&task, "review", &preview.digest, Some("assets/big.bin"))
        .unwrap();
    assert_eq!(
        big_bin,
        json!({"path": "assets/big.bin", "bytes": 65543, "binary": true})
    );
    for path in [
        "references/big.txt",
        "SKILL.md",
        "../SKILL.md",
        "references\\check.md",
        "references/missing.md",
        "notes.txt",
        "/abs",
    ] {
        let error = core
            .skill_content(&task, "review", &preview.digest, Some(path))
            .unwrap_err();
        let text = format!("{error:#}");
        assert!(
            text.contains("64 KiB") || text.contains("授权清单"),
            "{path}: {text}"
        );
    }

    // Any authorized file change invalidates the snapshot even at equal length.
    fs::write(root.join("references/check.md"), "REF_XXXX\n").unwrap();
    let error = core
        .check_skill(&task, "review", &preview.digest, true)
        .unwrap_err();
    assert!(format!("{error:#}").contains("授权已失效"));
    assert!(core
        .skill_content(
            &task,
            "review",
            &preview.digest,
            Some("references/check.md")
        )
        .is_err());
    fs::write(root.join("references/check.md"), "REF_ONLY\n").unwrap();
    core.check_skill(&task, "review", &preview.digest, true)
        .unwrap();
    fs::write(root.join("assets/extra.txt"), "extra").unwrap();
    assert!(core
        .check_skill(&task, "review", &preview.digest, false)
        .is_err());
    fs::remove_file(root.join("assets/extra.txt")).unwrap();
    fs::remove_file(root.join("references/check.md")).unwrap();
    assert!(core
        .check_skill(&task, "review", &preview.digest, true)
        .is_err());
    let _ = dir;
}

#[test]
fn v1011_skill_body_errors_are_explicit() {
    let (dir, core, task) = setup();
    let home = &core.home;
    write_skill(home, "blank", "", "  \n\t\n");
    write_skill(home, "big", "", &"x".repeat(64 * 1024 + 1));
    let raw = home.join("skills/raw");
    fs::create_dir_all(&raw).unwrap();
    fs::write(
        raw.join("SKILL.md"),
        b"---\nname: raw\ndescription: d\n---\n\xff\xfe",
    )
    .unwrap();
    core.refresh_skills().unwrap();
    for name in ["blank", "big", "raw"] {
        let preview = core.preview_skill(name).unwrap();
        core.trust_skill(&task, name, Some(&preview.digest))
            .unwrap();
        let error = core
            .skill_content(&task, name, &preview.digest, None)
            .unwrap_err();
        let text = format!("{error:#}");
        match name {
            "blank" => assert!(text.contains("正文为空"), "{text}"),
            "big" => assert!(text.contains("64 KiB"), "{text}"),
            _ => assert!(text.contains("UTF-8"), "{text}"),
        }
    }
    let _ = dir;
}

#[test]
fn v1011_skill_disable_override_and_repo_trust_scope() {
    let (dir, core, task) = setup();
    let home = &core.home;
    let repo2 = dir.path().join("repo2");
    add_repo(&core, &repo2, "r2");
    add_task(&core, "t2", "r1");
    add_task(&core, "t3", "r2");
    write_skill(home, "review", "", "BODY\n");
    core.refresh_skills().unwrap();
    let digest = trust_review(&core, &task);
    core.check_skill("t2", "review", &digest, true).unwrap();
    assert!(core.check_skill("t3", "review", &digest, true).is_err());
    assert!(!status(&core, Some("t3"), "review").trusted);

    core.set_skill_enabled(None, "review", Some(false)).unwrap();
    assert!(!status(&core, Some(&task), "review").enabled);
    assert!(core.check_skill(&task, "review", &digest, true).is_err());
    core.set_skill_enabled(Some(&task), "review", Some(true))
        .unwrap();
    let item = status(&core, Some(&task), "review");
    assert!(item.enabled && !item.global_enabled && item.override_enabled == Some(true));
    core.check_skill(&task, "review", &digest, true).unwrap();
    core.set_skill_enabled(Some(&task), "review", None).unwrap();
    assert!(!status(&core, Some(&task), "review").enabled);
    assert!(core.check_skill(&task, "review", &digest, true).is_err());

    // Disabling does not revoke trust.
    let item = status(&core, Some(&task), "review");
    assert!(item.trusted);
    core.set_skill_enabled(None, "review", None).unwrap();
    core.check_skill(&task, "review", &digest, true).unwrap();
    core.trust_skill(&task, "review", None).unwrap();
    let item = status(&core, Some(&task), "review");
    assert!(!item.trusted && item.enabled);
    assert!(item.reason.as_deref().unwrap().contains("尚未信任"));
    assert!(core.check_skill(&task, "review", &digest, true).is_err());

    // Disabling an invalidated repository trust disables both repo actions and use.
    let preview = core.preview_skill("review").unwrap();
    core.trust_skill(&task, "review", Some(&preview.digest))
        .unwrap();
    core.db()
        .unwrap()
        .execute(
            "UPDATE repositories SET trusted_config_hash=NULL WHERE id='r1'",
            [],
        )
        .unwrap();
    let item = status(&core, Some(&task), "review");
    assert!(!item.trusted);
    assert!(item.reason.as_deref().unwrap().contains("仓库未信任"));
    assert!(core
        .check_skill(&task, "review", &preview.digest, true)
        .is_err());
    assert!(core.trust_skill(&task, "review", None).is_err());
    assert!(core
        .set_skill_enabled(Some(&task), "review", Some(false))
        .is_err());
    let _ = dir;
}

#[test]
fn v1011_skill_feedback_statistics_and_replay() {
    let (dir, core, task) = setup();
    let home = &core.home;
    let repo2 = dir.path().join("repo2");
    add_repo(&core, &repo2, "r2");
    add_task(&core, "t3", "r2");
    write_skill(home, "review", "", "BODY\n");
    core.refresh_skills().unwrap();
    let digest = trust_review(&core, &task);
    let mut seqs = Vec::new();
    {
        let db = core.db().unwrap();
        for (task, turn) in [
            ("t1", "turn1"),
            ("t1", "turn2"),
            ("t1", "turn3"),
            ("t1", "turn1"),
            ("t3", "turn1"),
        ] {
            append(
                &db,
                task,
                "skill.activated",
                json!({"turnId": turn, "name": "review", "digest": digest, "version": "1", "source": "local", "trigger": "explicit"}),
            )
            .unwrap();
            seqs.push(db.last_insert_rowid());
        }
    }
    assert!(core.skill_feedback("t1", seqs[0], true).is_ok());
    assert!(core.skill_feedback("t1", seqs[1], false).is_ok());
    assert!(core
        .skill_feedback("t1", seqs[0], true)
        .unwrap_err()
        .to_string()
        .contains("已提交"));
    assert!(core
        .skill_feedback("t3", seqs[0], true)
        .unwrap_err()
        .to_string()
        .contains("不存在"));
    assert!(core
        .skill_feedback("t1", 999_999, true)
        .unwrap_err()
        .to_string()
        .contains("不存在"));
    // A duplicated event in the stream must not double-count feedback.
    append(
        &core.db().unwrap(),
        "t1",
        "skill.feedback",
        json!({"activation": seqs[0], "useful": false}),
    )
    .unwrap();
    let item = status(&core, Some(&task), "review");
    assert_eq!(item.triggers, 3);
    assert_eq!(item.feedback_count, 2);
    assert_eq!(item.useful_count, 1);
    let other = status(&core, Some("t3"), "review");
    assert_eq!(other.triggers, 1);
    assert_eq!(other.feedback_count, 0);
    let _ = dir;
}

#[test]
fn v1011_skill_settings_interrupt_only_affected_repo_turns() {
    let (dir, core, task) = setup();
    let home = &core.home;
    let repo2 = dir.path().join("repo2");
    add_repo(&core, &repo2, "r2");
    add_task(&core, "t2", "r1");
    add_task(&core, "t3", "r2");
    write_skill(home, "review", "", "BODY\n");
    core.refresh_skills().unwrap();
    let digest = trust_review(&core, &task);
    core.trust_skill("t3", "review", Some(&digest)).unwrap();
    active(&core, "t1", "turn1", "review", &digest);
    active(&core, "t2", "turn1", "review", &digest);
    active(&core, "t3", "turn1", "review", &digest);
    core.trust_skill(&task, "review", None).unwrap();
    let active_tasks = core.active().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(active_tasks, ["t3"]);
    for task_id in ["t1", "t2"] {
        let interrupt = core
            .events(task_id, 0)
            .unwrap()
            .into_iter()
            .find(|event| event.kind == "kernel.interrupt")
            .unwrap();
        assert_eq!(interrupt.data["kind"], "skill_invalidated");
        assert!(interrupt.data["reason"]
            .as_str()
            .unwrap()
            .contains("技能 review 已失效：已撤销信任"));
    }

    // Repo-scoped disable interrupts every active turn in that repo only.
    let digest = trust_review(&core, &task);
    core.trust_skill("t3", "review", Some(&digest)).unwrap();
    active(&core, "t1", "turn2", "review", &digest);
    active(&core, "t2", "turn2", "review", &digest);
    core.set_skill_enabled(Some("t2"), "review", Some(false))
        .unwrap();
    let active_tasks = core.active().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(active_tasks, ["t3"]);
    let interrupt = core
        .events("t1", 0)
        .unwrap()
        .into_iter()
        .rfind(|event| event.kind == "kernel.interrupt")
        .unwrap();
    assert!(interrupt.data["reason"]
        .as_str()
        .unwrap()
        .contains("已禁用"));

    // A repo override survives a global disable, so that turn stays live.
    core.set_skill_enabled(Some("t1"), "review", Some(true))
        .unwrap();
    active(&core, "t1", "turn3", "review", &digest);
    core.set_skill_enabled(None, "review", Some(false)).unwrap();
    assert!(core.active().unwrap().contains_key("t1"));
    // Clearing the override makes the global disable effective and interrupts it.
    core.set_skill_enabled(Some("t1"), "review", None).unwrap();
    assert!(!core.active().unwrap().contains_key("t1"));
    let _ = dir;
}

#[test]
fn v1011_skill_pending_approval_is_interrupted() {
    let (dir, core, task) = setup();
    let home = &core.home;
    write_skill(home, "review", "", "BODY\n");
    core.refresh_skills().unwrap();
    let digest = trust_review(&core, &task);
    active_pending(&core, &task, "turn-pending", "review");
    core.set_skill_enabled(Some(&task), "review", Some(false))
        .unwrap();
    assert!(!core.active().unwrap().contains_key(&task));
    let interrupt = core
        .events(&task, 0)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == "kernel.interrupt")
        .unwrap();
    assert_eq!(interrupt.data["kind"], "skill_invalidated");
    assert!(interrupt.data["reason"]
        .as_str()
        .unwrap()
        .contains("已禁用"));

    core.set_skill_enabled(Some(&task), "review", Some(true))
        .unwrap();
    active_pending(&core, &task, "turn-pending-2", "review");
    core.trust_skill(&task, "review", None).unwrap();
    assert!(!core.active().unwrap().contains_key(&task));
    let interrupt = core
        .events(&task, 0)
        .unwrap()
        .into_iter()
        .rfind(|event| event.kind == "kernel.interrupt")
        .unwrap();
    assert!(interrupt.data["reason"]
        .as_str()
        .unwrap()
        .contains("已撤销信任"));
    assert_eq!(digest.len(), 64);
    let _ = dir;
}

#[test]
fn v1011_skill_install_source_and_vela_protection() {
    let (dir, core, task) = setup();
    let home = &core.home;
    write_skill(home, "review", "", "BODY\n");
    core.refresh_skills().unwrap();
    assert!(core.install_source(&task, "review").is_err());
    let preview = core.preview_skill("review").unwrap();
    core.trust_skill(&task, "review", Some(&preview.digest))
        .unwrap();
    let (root, source_preview, manifest) = core.install_source(&task, "review").unwrap();
    assert_eq!(root, home.join("skills/review"));
    assert_eq!(source_preview, preview);
    assert_eq!(
        manifest.files.keys().cloned().collect::<Vec<_>>(),
        ["SKILL.md"]
    );
    assert_eq!(manifest.digest().unwrap(), preview.digest);
    core.set_skill_enabled(Some(&task), "review", Some(false))
        .unwrap();
    assert!(core.install_source(&task, "review").is_err());
    core.set_skill_enabled(Some(&task), "review", None).unwrap();
    fs::write(
        home.join("skills/review/SKILL.md"),
        "---\nname: review\ndescription: 审查改动\n---\nCHANGED\n",
    )
    .unwrap();
    assert!(core.install_source(&task, "review").is_err());

    core.generate_skill().unwrap();
    let vela = status(&core, Some(&task), "vela");
    assert!(vela.valid && vela.trusted && vela.external_only && !vela.enabled);
    assert_eq!(vela.version, crate::VERSION);
    assert_eq!(vela.source, "generated");
    assert_eq!(
        vela.description,
        "查询 Vela 本机任务、事件、差异、验收证据及待审项"
    );
    let (_, vela_preview, vela_manifest) = core.install_source(&task, "vela").unwrap();
    assert_eq!(vela_preview.files, ["SKILL.md"]);
    assert_eq!(vela_preview.version, crate::VERSION);
    assert_eq!(vela_preview.source, "generated");
    assert_eq!(vela_manifest.digest().unwrap(), vela_preview.digest);
    assert!(core
        .skill_content(&task, "vela", &vela_preview.digest, None)
        .is_err());
    assert!(core
        .check_skill(&task, "vela", &vela_preview.digest, true)
        .is_err());
    assert!(core.set_skill_enabled(None, "vela", Some(false)).is_err());
    fs::write(
        home.join("skills/vela/SKILL.md"),
        "---\nname: vela\ndescription: d\n---\nFAKE\n",
    )
    .unwrap();
    core.refresh_skills().unwrap();
    let vela = status(&core, Some(&task), "vela");
    assert!(!vela.trusted);
    assert!(vela.reason.as_deref().unwrap().contains("内置 vela"));
    assert!(core.install_source(&task, "vela").is_err());
    fs::write(
        home.join("skills/vela/SKILL.md"),
        crate::mcp_server::skill_text(),
    )
    .unwrap();
    fs::create_dir_all(home.join("skills/vela/references")).unwrap();
    fs::write(home.join("skills/vela/references/extra.md"), "extra").unwrap();
    assert!(core.install_source(&task, "vela").is_err());
    let _ = dir;
}

#[test]
fn v1011_skill_paths_links_and_corrupt_policy_are_isolated() {
    let (dir, core, task) = setup();
    let home = &core.home;
    write_skill(home, "review", "", "BODY\n");
    let root = home.join("skills/review");
    fs::create_dir_all(root.join("references")).unwrap();
    fs::write(root.join("references/ok.md"), "OK").unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.md"), "OUTSIDE").unwrap();
    let link = root.join("assets");
    fs::create_dir_all(&link).unwrap();
    #[cfg(windows)]
    junction::create(&outside, link.join("linked")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, link.join("linked")).unwrap();
    core.refresh_skills().unwrap();
    assert!(core
        .preview_skill("review")
        .unwrap_err()
        .to_string()
        .contains("链接"));

    let bad = home.join("skills/bad-link");
    fs::create_dir_all(&bad).unwrap();
    fs::write(
        bad.join("SKILL.md"),
        "---\nname: bad-link\ndescription: d\n---\nX\n",
    )
    .unwrap();
    #[cfg(windows)]
    junction::create(&outside, home.join("skills/link-root")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, home.join("skills/link-root")).unwrap();
    core.refresh_skills().unwrap();
    let linked = status(&core, Some(&task), "link-root");
    assert!(!linked.valid);
    assert!(linked.reason.as_deref().unwrap().contains("链接"));
    assert_eq!(
        super::files::safe_file(&root, "references/ok.md").unwrap(),
        root.join("references").join("ok.md")
    );
    for path in [
        "",
        ".",
        "..",
        "../outside/secret.md",
        "/abs",
        "C:/x",
        "a\\b",
        ".git/config",
        ".ssh/id",
    ] {
        assert!(super::files::safe_file(&root, path).is_err(), "{path}");
    }

    // Corrupt a single policy row; other skills and management calls stay usable.
    write_skill(home, "other", "", "OTHER\n");
    core.db()
        .unwrap()
        .execute(
            "INSERT INTO skill_settings(scope,name,enabled) VALUES('global','review',5)",
            [],
        )
        .unwrap();
    core.refresh_skills().unwrap();
    let broken = status(&core, Some(&task), "review");
    assert!(broken.valid);
    assert!(!broken.trusted);
    assert!(broken.reason.as_deref().unwrap().contains("策略存储损坏"));
    assert!(core
        .check_skill(&task, "review", &"0".repeat(64), true)
        .is_err());
    assert!(status(&core, Some(&task), "other").valid);
    core.db()
        .unwrap()
        .execute(
            "DELETE FROM skill_settings WHERE scope='global' AND name='review'",
            [],
        )
        .unwrap();
    let _ = dir;
}

#[test]
fn skill_preview_reports_total_bytes_and_enumeration_is_bounded() {
    let (dir, core, _task) = setup();
    let home = &core.home;
    write_skill(home, "review", "", "BODY\n");
    let root = home.join("skills/review");
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("assets/data.bin"), [7u8; 100]).unwrap();
    core.refresh_skills().unwrap();
    let preview = core.preview_skill("review").unwrap();
    let skill_bytes = fs::metadata(root.join("SKILL.md")).unwrap().len();
    assert_eq!(preview.total_bytes, skill_bytes + 100);

    // 海量空目录也要在枚举阶段被条目上限截停，而不是先全量 collect+sort。
    for index in 0..513 {
        fs::create_dir(root.join(format!("assets/d{index:04}"))).unwrap();
    }
    let error = core.preview_skill("review").unwrap_err().to_string();
    assert!(error.contains("条目超过 512"), "{error}");
    let _ = dir;
}

#[test]
fn skill_catalog_refresh_is_bounded_by_entry_count() {
    let (dir, core, _task) = setup();
    let skills = core.home.join("skills");
    fs::create_dir_all(&skills).unwrap();
    for index in 0..1025 {
        fs::write(skills.join(format!("junk{index:04}")), "").unwrap();
    }
    let error = core.refresh_skills().unwrap_err().to_string();
    assert!(error.contains("技能目录条目超过 1024"), "{error}");
    let _ = dir;
}
