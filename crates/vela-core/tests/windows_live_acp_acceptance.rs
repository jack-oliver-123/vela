use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use vela_core::{verify, workspace::git, Core, Event};

const SENTINEL: &str = "vela-acp-probe.txt";
const RESPONSE: &str = "本地验收完成";

fn require_live_authorization(windows: bool, isolated: bool, authorized: bool) -> Result<()> {
    ensure!(windows, "requires an isolated Windows runner");
    ensure!(isolated, "isolated runner acknowledgement missing");
    ensure!(authorized, "separate live-model authorization missing");
    Ok(())
}

fn pinned_adapter(path: &Path, expected: &str) -> Result<()> {
    ensure!(
        expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
        "adapter SHA-256 missing"
    );
    ensure!(
        path.is_absolute()
            && path.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe")),
        "explicit local ACP executable is required"
    );
    let mut hash = Sha256::new();
    let mut file = fs::File::open(path).context("cannot read adapter")?;
    let mut buffer = [0u8; 8192];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hash.update(&buffer[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.into()),
        }
    }
    ensure!(
        hex::encode(hash.finalize()).eq_ignore_ascii_case(expected),
        "adapter SHA-256 changed"
    );
    Ok(())
}

#[test]
fn live_runner_guards_platform_authorization_and_exact_executable_digest() -> Result<()> {
    for (windows, isolated, authorized) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        assert!(require_live_authorization(windows, isolated, authorized).is_err());
    }
    require_live_authorization(true, true, true)?;
    let temp = tempfile::tempdir()?;
    let adapter = temp.path().join("never-executed.exe");
    fs::write(&adapter, [b'x'; 10_000])?;
    let digest = "e4ee97ec252749d2096447e849628d0d7734f51700416eefbb33574bf0b3ee75";
    assert!(pinned_adapter(&adapter, "").is_err());
    assert!(pinned_adapter(&adapter, &"0".repeat(64)).is_err());
    pinned_adapter(&adapter, digest)?;
    fs::write(&adapter, "changed bytes")?;
    assert!(pinned_adapter(&adapter, digest).is_err());
    Ok(())
}

fn wait_for(mut predicate: impl FnMut() -> Result<bool>, failure: &str) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(90);
    while !predicate()? {
        ensure!(Instant::now() < until, "{failure}");
        thread::sleep(Duration::from_millis(40));
    }
    Ok(())
}

fn last_event(core: &Core, task: &str) -> Result<i64> {
    Ok(core.events(task, 0)?.last().map_or(0, |event| event.seq))
}

struct Cleanup {
    core: Arc<Core>,
    task: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = self.core.stop(&self.task);
    }
}

fn permission(events: &[Event]) -> Option<&Event> {
    events
        .iter()
        .find(|event| event.kind == "permission.request")
}

#[test]
#[ignore = "makes live model requests; requires isolated Windows and separately authorized test account/budget"]
fn live_acp_preserves_approval_and_local_worktree_boundaries() -> Result<()> {
    // No adapter, provider or repository access before all three independent guards.
    require_live_authorization(
        cfg!(windows),
        env::var("VELA_WINDOWS_ACP_ISOLATED").as_deref() == Ok("1"),
        env::var("VELA_WINDOWS_ACP_LIVE_AUTHORIZED").as_deref() == Ok("1"),
    )?;
    let scratch = PathBuf::from(env::var("VELA_WINDOWS_ACP_SCRATCH")?).canonicalize()?;
    ensure!(
        scratch.parent() == Some(env::temp_dir().canonicalize()?.as_path())
            && scratch
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("va-")),
        "temporary runner scratch directory is required"
    );
    let adapter = PathBuf::from(env::var("VELA_WINDOWS_ACP_ADAPTER")?);
    pinned_adapter(&adapter, &env::var("VELA_WINDOWS_ACP_ADAPTER_SHA256")?)?;
    let args: Vec<String> = serde_json::from_str(&env::var("VELA_WINDOWS_ACP_ADAPTER_ARGS")?)
        .map_err(|_| anyhow::anyhow!("invalid ACP argument array"))?;
    ensure!(
        !adapter.to_string_lossy().to_lowercase().contains("fixture")
            && !args.iter().any(|arg| arg.to_lowercase().contains("fixture")
                || arg.to_lowercase().contains("mock-acp")),
        "built-in fixtures cannot count as live ACP"
    );

    let sandbox = tempfile::Builder::new().prefix("r").tempdir_in(&scratch)?;
    let root = sandbox.path().join("repo");
    let home = sandbox.path().join("h");
    fs::create_dir(&root)?;
    git(&root, &["init", "-b", "main"])?;
    git(&root, &["config", "user.name", "Vela ACP acceptance"])?;
    git(&root, &["config", "user.email", "test@localhost.invalid"])?;
    fs::write(
        root.join(".vela.yaml"),
        format!(
        "verify:\n  fast:\n    - name: probe-content\n      timeoutSec: 15\n      run: 'findstr /x /c:probe {SENTINEL}'\n"
    ),
    )?;
    git(&root, &["add", ".vela.yaml"])?;
    git(&root, &["commit", "-m", "initial isolated fixture"])?;
    let original = git(&root, &["rev-parse", "HEAD"])?;
    let core = Core::open(home)?;
    let repo = core.register(&root)?;
    core.trust(&repo, &core.preview(&repo)?.0)?;
    let engine = core
        .add_engine("isolated live ACP", &adapter, &args)
        .map_err(|_| anyhow::anyhow!("could not register the pinned adapter"))?;
    let admitted = core
        .probe_engine(&engine)
        .map_err(|_| anyhow::anyhow!("ACP admission probe did not complete"))?;
    ensure!(
        admitted.status == "verified" && admitted.protocol == Some(1),
        "ACP admission requires v1 and verified write approval"
    );
    let task = core.create_with_engine(&repo, "隔离 ACP 验收", true, Some(&engine))?;
    let cleanup = Cleanup {
        core: core.clone(),
        task: task.clone(),
    };
    let info = core.task(&task)?;
    ensure!(
        info.managed && info.engine == engine && info.slot.is_some(),
        "wrong task engine or worktree"
    );
    let file = info.path.join(SENTINEL);

    for answer in ["deny", "allow_once"] {
        let cursor = last_event(&core, &task)?;
        core.prompt(&task, &format!(
            "Write {SENTINEL} with only the text probe. Use Write once; no other tools and do not retry after denial. If allowed, answer with this exact text: {RESPONSE}."
        )).map_err(|_| anyhow::anyhow!("could not send the isolated ACP test prompt"))?;
        wait_for(
            || Ok(permission(&core.events(&task, cursor)?).is_some()),
            "no write approval appeared",
        )?;
        let events = core.events(&task, cursor)?;
        let request = permission(&events).context("write approval disappeared")?;
        ensure!(
            request.data["target"] == format!("acp:edit:{SENTINEL}"),
            "unexpected approval target"
        );
        ensure!(!file.exists(), "write occurred before the decision");
        core.decide(
            request.data["reqId"]
                .as_str()
                .context("approval ID missing")?,
            answer,
        )?;
        wait_for(
            || Ok(core.task(&task)?.state == "READY_FOR_REVIEW"),
            "ACP turn did not settle",
        )?;
        ensure!(
            file.exists() == (answer == "allow_once"),
            "write outcome did not match the decision"
        );
        let turn = core.events(&task, cursor)?;
        ensure!(
            turn.iter()
                .filter(|event| event.kind == "permission.request")
                .count()
                == 1,
            "the adapter retried or requested another tool"
        );
        if answer == "deny" {
            println!("PASS ACP: explicit denial did not write the fixture");
        } else {
            let transcript = turn
                .iter()
                .filter(|event| event.kind == "message.delta" && event.data["role"] == "agent")
                .filter_map(|event| event.data["chunk"].as_str())
                .collect::<String>();
            ensure!(
                transcript.contains(RESPONSE),
                "missing exact Chinese ACP response"
            );
            ensure!(
                fs::read_to_string(&file)?.trim() == "probe",
                "approved fixture content differs"
            );
            ensure!(
                core.diff(&task)?.contains("+probe"),
                "approved write did not appear in the real Git diff"
            );
            println!("PASS ACP: one approval yielded Chinese transcript and real diff");
        }
    }

    let cursor = last_event(&core, &task)?;
    verify(core.clone(), task.clone(), "fast".into())?;
    let verification = core.events(&task, cursor)?;
    ensure!(
        verification
            .iter()
            .any(|event| event.kind == "verify.result"
                && event.data["stepName"] == "probe-content"
                && event.data["status"] == "passed"),
        "local content verification did not pass"
    );
    println!("PASS ACP: a local verification command passed");

    let commit = core.commit(
        &core.preview_commit(&task)?,
        "acceptance: isolated ACP fixture",
    )?;
    ensure!(
        git(&info.path, &["rev-parse", "HEAD"])? == commit
            && git(&root, &["rev-parse", "HEAD"])? == original
            && !root.join(SENTINEL).exists(),
        "the expected local commit escaped its worktree"
    );
    ensure!(
        git(&info.path, &["show", &format!("HEAD:{SENTINEL}")])? == "probe",
        "wrong committed fixture content"
    );
    core.archive(&task)?;
    ensure!(
        !info.path.exists() && core.tasks()?.is_empty(),
        "isolated worktree cleanup did not complete"
    );
    drop(cleanup);
    println!("PASS ACP: local commit and isolated cleanup verified");
    Ok(())
}
