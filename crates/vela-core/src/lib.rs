mod agent;
mod jobs;
pub mod workspace;

use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::{self, File},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;
use workspace::{git, Config, Ports};

pub use agent::run_mock_agent;
pub use jobs::{verify, Work};
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn home() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("VELA_HOME").filter(|value| !value.is_empty()) {
        return Ok(std::path::absolute(path)?);
    }
    Ok(PathBuf::from(std::env::var_os("USERPROFILE").context("缺少 USERPROFILE")?).join(".vela"))
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[derive(Clone, Debug)]
pub struct Repository {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub trusted: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Task {
    pub id: String,
    pub repo: String,
    pub title: String,
    pub state: String,
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
    pub slot: u16,
    pub ports: Ports,
    pub managed: bool,
    pub engine: String,
    pub updated: i64,
}

#[derive(Clone, Debug)]
pub struct Event {
    pub seq: i64,
    pub task: String,
    pub kind: String,
    pub data: Value,
}

#[derive(Clone, Debug)]
pub struct Approval {
    pub task: String,
    pub request: String,
    pub target: String,
    pub rule: String,
    pub reason: String,
    pub session: bool,
}

struct Pending {
    info: Approval,
    reply: oneshot::Sender<String>,
}

#[derive(Default)]
struct Active {
    work: Option<Box<dyn Work>>,
    pending: Option<Pending>,
}

pub struct Core {
    _lock: File,
    home: PathBuf,
    db: Mutex<Connection>,
    active: Mutex<HashMap<String, Active>>,
    revision: AtomicU64,
    workspace_lock: Mutex<()>,
}

fn append(db: &Connection, task: &str, kind: &str, data: Value) -> Result<()> {
    db.execute("INSERT INTO events(task_id,session_id,kind,payload_json,created_at) VALUES(?1,'session-'||?1,?2,?3,?4)",params![task,kind,data.to_string(),now()])?;
    Ok(())
}

fn transition(db: &Connection, task: &str, state: &str, reason: &str) -> Result<()> {
    let prev: String = db.query_row("SELECT state FROM tasks WHERE id=?", [task], |row| {
        row.get(0)
    })?;
    db.execute(
        "UPDATE tasks SET state=?1,updated_at=?2,unread_attention=(?1='NEEDS_YOU') WHERE id=?3",
        params![state, now(), task],
    )?;
    append(
        db,
        task,
        "task.state_changed",
        json!({"prevState":prev,"nextState":state,"reason":reason,"unreadAttention":i32::from(state=="NEEDS_YOU")}),
    )
}

impl Core {
    pub fn open(home: PathBuf) -> Result<Arc<Self>> {
        fs::create_dir_all(&home)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(home.join("native.lock"))?;
        lock.try_lock().context("Vela 已在运行，请从托盘恢复")?;
        let mut db = Connection::open(home.join("native.db"))?;
        db.execute_batch(include_str!("../../../packages/velad/sql/001_init.sql"))?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM session_grants", [])?;
        let interrupted = tx.prepare("SELECT id FROM tasks WHERE slot IS NOT NULL AND state IN ('WORKING','VERIFYING','NEEDS_YOU')")?.query_map([],|row|row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for task in interrupted {
            let requests = tx.prepare("SELECT json_extract(payload_json,'$.reqId') FROM events WHERE task_id=?1 AND kind='permission.request' EXCEPT SELECT json_extract(payload_json,'$.reqId') FROM events WHERE task_id=?1 AND kind='permission.decision'")?.query_map([&task],|row|row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for request in requests {
                append(
                    &tx,
                    &task,
                    "permission.decision",
                    json!({"reqId":request,"decision":"deny","decidedBy":"timeout","note":"进程中断"}),
                )?;
            }
            append(
                &tx,
                &task,
                "message.delta",
                json!({"role":"system","chunk":"上次任务已中断，未重放写入或命令。","turnId":id()}),
            )?;
            transition(&tx, &task, "READY_FOR_REVIEW", "任务中断")?;
        }
        tx.commit()?;
        Ok(Arc::new(Self {
            _lock: lock,
            home,
            db: Mutex::new(db),
            active: Mutex::default(),
            revision: AtomicU64::new(1),
            workspace_lock: Mutex::new(()),
        }))
    }

    fn db(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db.lock().map_err(|_| anyhow::anyhow!("数据库锁异常"))
    }
    fn active(&self) -> Result<MutexGuard<'_, HashMap<String, Active>>> {
        self.active
            .lock()
            .map_err(|_| anyhow::anyhow!("运行时锁异常"))
    }
    fn workspace_lock(&self) -> Result<MutexGuard<'_, ()>> {
        self.workspace_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("工作区锁异常"))
    }
    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::Release);
    }
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn event(&self, task: &str, kind: &str, data: Value) -> Result<()> {
        let db = self.db()?;
        append(&db, task, kind, data)?;
        self.changed();
        Ok(())
    }

    fn state(&self, task: &str, state: &str, reason: &str) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, task, state, reason)?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub fn repositories(&self) -> Result<Vec<Repository>> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,name,root_path,trusted_config_hash FROM repositories ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Repository {
                id: row.get(0)?,
                name: row.get(1)?,
                root: PathBuf::from(row.get::<_, String>(2)?),
                trusted: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn repo(&self, repo: &str) -> Result<Repository> {
        self.repositories()?
            .into_iter()
            .find(|entry| entry.id == repo)
            .context("仓库不存在")
    }

    pub fn register(&self, path: &Path) -> Result<String> {
        let root = PathBuf::from(git(path, &["rev-parse", "--show-toplevel"])?);
        let name = root.file_name().context("无效 Git 目录")?.to_string_lossy();
        let repo: String = self.db()?.query_row("INSERT INTO repositories(id,name,root_path,env_kind,default_base_ref,created_at) VALUES(?1,?2,?3,'windows','HEAD',?4) ON CONFLICT(root_path) DO UPDATE SET name=excluded.name RETURNING id",params![id(),name,root.to_string_lossy(),now()],|row|row.get(0))?;
        self.changed();
        Ok(repo)
    }

    pub fn trust(&self, repo: &str, hash: &str) -> Result<()> {
        let root = self.repo(repo)?.root;
        ensure!(workspace::load(&root)?.1 == hash, "配置已变化，请重新核对");
        self.db()?.execute(
            "UPDATE repositories SET trusted_config_hash=?,trusted_at=? WHERE id=?",
            params![hash, now(), repo],
        )?;
        self.changed();
        Ok(())
    }

    fn trusted(&self, repo: &str) -> Result<Config> {
        let entry = self.repo(repo)?;
        let (config, hash) = workspace::load(&entry.root)?;
        ensure!(
            entry.trusted.as_deref() == Some(&hash),
            "仓库未信任或配置已变更，请核对 .vela.yaml 后重新信任"
        );
        Ok(config)
    }

    pub fn trusted_config(&self, repo: &str) -> Result<Config> {
        self.trusted(repo)
    }

    pub fn preview(&self, repo: &str) -> Result<(String, String)> {
        let entry = self.repo(repo)?;
        let (_, hash) = workspace::load(&entry.root)?;
        Ok((hash, entry.trusted.unwrap_or_default()))
    }

    pub fn start(self: &Arc<Self>, task: &str, work: Box<dyn Work>) -> Result<()> {
        let mut active = self.active()?;
        ensure!(!active.contains_key(task), "任务正在运行");
        active.insert(
            task.to_owned(),
            Active {
                work: Some(work),
                pending: None,
            },
        );
        if let Some(work) = active.get_mut(task).and_then(|entry| entry.work.as_mut()) {
            work.begin(self, task);
        }
        Ok(())
    }

    pub fn finish(&self, task: &str) {
        if let Ok(mut active) = self.active() {
            if let Some(mut work) = active.remove(task).and_then(|entry| entry.work) {
                work.cancel();
            }
            self.changed();
        }
    }

    pub fn stop(&self, task: &str) -> Result<()> {
        let work = self.active()?.remove(task);
        if let Some(mut work) = work.and_then(|entry| entry.work) {
            work.cancel();
        }
        self.state(task, "READY_FOR_REVIEW", "已停止")?;
        Ok(())
    }

    pub fn ask(&self, task: &str, request: &str, target: &str) -> Result<String> {
        let (reply, answer) = oneshot::channel();
        {
            let mut active = self.active()?;
            let entry = active.get_mut(task).context("任务未运行")?;
            ensure!(entry.pending.is_none(), "已有待处理审批");
            entry.pending = Some(Pending {
                info: Approval {
                    task: task.into(),
                    request: request.into(),
                    target: target.into(),
                    rule: "NATIVE_APPROVAL".into(),
                    reason: "需要确认后继续。".into(),
                    session: true,
                },
                reply,
            });
        }
        self.event(task, "permission.request", json!({"reqId":request,"riskLevel":"L2","ruleName":"NATIVE_APPROVAL","target":target,"reason":"需要确认后继续。","allowSessionOption":true,"options":["allow_once","allow_session","deny"]}))?;
        self.state(task, "NEEDS_YOU", "等待批准")?;
        match answer.blocking_recv() {
            Ok(decision) => Ok(decision),
            Err(_) => Ok("deny".into()),
        }
    }

    pub fn decide(&self, request: &str, choice: &str) -> Result<()> {
        ensure!(
            matches!(choice, "allow_once" | "allow_session" | "deny"),
            "无效审批选项"
        );
        let (task, pending) = {
            let mut active = self.active()?;
            let (task, entry) = active
                .iter_mut()
                .find(|(_, entry)| {
                    entry
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.info.request == request)
                })
                .context("审批已失效")?;
            (task.clone(), entry.pending.take().context("审批已处理")?)
        };
        let _ = pending.reply.send(choice.into());
        self.event(
            &task,
            "permission.decision",
            json!({"reqId":request,"decision":choice,"decidedBy":"user"}),
        )?;
        self.state(&task, "WORKING", "审批已处理")?;
        Ok(())
    }

    pub fn prompt(self: &Arc<Self>, task: &str, text: &str) -> Result<()> {
        ensure!(!text.trim().is_empty(), "消息不能为空");
        self.task(task)?;
        ensure!(!self.active()?.contains_key(task), "任务正在运行");
        self.state(task, "WORKING", "发送消息")?;
        self.event(
            task,
            "message.delta",
            json!({"role":"user","chunk":text,"turnId":id()}),
        )?;
        let mock = agent::Mock::spawn(text.to_owned(), &self.task(task)?.path)?;
        self.start(task, Box::new(mock))?;
        Ok(())
    }

    pub fn cancel(&self, task: &str) -> Result<()> {
        let work = self.active()?.remove(task);
        if let Some(mut work) = work.and_then(|entry| entry.work) {
            work.cancel();
        }
        self.event(
            task,
            "message.delta",
            json!({"role":"system","chunk":"已取消。","turnId":id()}),
        )?;
        self.state(task, "READY_FOR_REVIEW", "已取消")?;
        Ok(())
    }

    pub fn diff(&self, task: &str) -> Result<String> {
        let entry = self.task(task)?;
        workspace::diff(&entry.path, &entry.base)
    }

    pub fn tasks(&self) -> Result<Vec<Task>> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,repo_id,title,state,worktree_path,branch_name,base_ref,slot,ports_json,owns_worktree,engine_id,updated_at FROM tasks WHERE slot IS NOT NULL ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                Task {
                    id: row.get(0)?,
                    repo: row.get(1)?,
                    title: row.get(2)?,
                    state: row.get(3)?,
                    path: PathBuf::from(row.get::<_, String>(4)?),
                    branch: row.get(5)?,
                    base: row.get(6)?,
                    slot: row.get(7)?,
                    ports: Ports::new(),
                    managed: row.get(9)?,
                    engine: row.get(10)?,
                    updated: row.get(11)?,
                },
                row.get::<_, String>(8)?,
            ))
        })?;
        rows.map(|row| {
            let (mut task, ports) = row?;
            task.ports = serde_json::from_str(&ports)?;
            Ok(task)
        })
        .collect()
    }

    pub fn task(&self, key: &str) -> Result<Task> {
        self.tasks()?
            .into_iter()
            .find(|task| task.id == key)
            .context("任务不存在或已归档")
    }

    pub fn events(&self, task: &str, cursor: i64) -> Result<Vec<Event>> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT seq,kind,payload_json FROM events WHERE task_id=? AND seq>? ORDER BY seq",
        )?;
        let mut rows = stmt.query(params![task, cursor])?;
        let mut result = vec![];
        while let Some(row) = rows.next()? {
            result.push(Event {
                seq: row.get(0)?,
                task: task.to_string(),
                kind: row.get(1)?,
                data: serde_json::from_str(row.get_ref(2)?.as_str()?)?,
            });
        }
        Ok(result)
    }

    pub fn create(&self, repo: &str, title: &str, managed: bool) -> Result<String> {
        ensure!(!title.trim().is_empty(), "任务标题不能为空");
        let _guard = self.workspace_lock()?;
        let engine = agent::engine()?;
        let root = self.repo(repo)?.root;
        let config = if managed {
            self.trusted(repo)?
        } else {
            Config::default()
        };
        let tasks = self.tasks()?;
        let slot = (0..1000)
            .find(|slot| !tasks.iter().any(|task| task.slot == *slot))
            .context("无可用槽位")?;
        let ports = config.allocate(
            slot,
            tasks
                .iter()
                .flat_map(|task| task.ports.values().copied())
                .collect(),
        )?;
        let key = id()[..8].to_owned();
        let base = git(&root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
        let (path, branch, mode, exec) = if managed {
            let target = self.home.join("wt").join(&key);
            ensure!(
                !target.try_exists()? && target.to_string_lossy().len() < 100,
                "工作树路径过长或已存在"
            );
            fs::create_dir_all(target.parent().unwrap())?;
            let branch = format!("vela/task-{key}");
            git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-b",
                    &branch,
                    &target.to_string_lossy(),
                    &base,
                ],
            )?;
            (target, branch, "agents", "worktree")
        } else {
            let branch = git(&root, &["branch", "--show-current"])?;
            (root.clone(), branch, "vela", "local")
        };
        let result = (|| -> Result<()> {
            if managed {
                config.prepare(&root, &path)?;
            }
            let mut db = self.db()?;
            let tx = db.transaction()?;
            tx.execute("INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,branch_name,base_ref,worktree_path,owns_worktree,slot,ports_json,state,created_at,updated_at) VALUES(?1,?2,?3,?4,'workspaceWrite',?5,?6,?7,?8,?9,?10,?11,?12,'WORKING',?13,?13)",params![key,repo,mode,exec,engine,title,branch,base,path.to_string_lossy(),managed,slot,serde_json::to_string(&ports)?,now()])?;
            tx.execute("INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-'||?1,?1,?2,?3)",params![key,engine,now()])?;
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            if managed {
                git(&root, &["worktree", "remove", &path.to_string_lossy()]).with_context(
                    || format!("创建失败：{error}；请检查残留工作树 {}", path.display()),
                )?;
            }
            return Err(error);
        }
        self.changed();
        Ok(key)
    }

    pub fn archive(&self, key: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "请先停止任务");
        if task.managed {
            let root = self.repo(&task.repo)?.root;
            ensure!(
                task.path == self.home.join("wt").join(key)
                    && task.path.symlink_metadata()?.file_attributes() & 0x400 == 0,
                "无法确认工作树归属"
            );
            ensure!(
                git(&task.path, &["branch", "--show-current"])? == task.branch,
                "工作树分支已变更"
            );
            ensure!(
                git(
                    &task.path,
                    &["status", "--porcelain", "--untracked-files=all"]
                )?
                .is_empty(),
                "存在未提交更改，保留工作树"
            );
            for attempt in 0..=10 {
                if task
                    .ports
                    .values()
                    .all(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok())
                {
                    break;
                }
                if attempt == 10 {
                    bail!("任务端口仍被占用，未删除工作树");
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            git(&root, &["worktree", "remove", &task.path.to_string_lossy()])?;
            ensure!(!task.path.try_exists()?, "目录未释放");
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, key, "SLEEPING_DONE", "已归档")?;
        tx.execute(
            "UPDATE tasks SET slot=NULL,worktree_path=NULL WHERE id=?",
            [key],
        )?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub fn checkpoint(&self, key: &str, restore: bool) -> Result<String> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "运行中的工作区不可变更");
        self.trusted(&task.repo)?;
        let last: Option<String> = self
            .db()?
            .query_row(
                "SELECT git_ref FROM checkpoints WHERE task_id=? ORDER BY turn_index DESC LIMIT 1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        if restore {
            ensure!(last.is_some(), "没有检查点");
        }
        let turn: i64 = self.db()?.query_row(
            "SELECT COUNT(*)+1 FROM checkpoints WHERE task_id=?",
            [key],
            |row| row.get(0),
        )?;
        let reference = format!("refs/vela/checkpoints/{key}/{turn}");
        workspace::checkpoint(&task.path, &reference, false)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let checkpoint = id();
        append(
            &tx,
            key,
            "checkpoint.created",
            json!({"checkpointId":checkpoint,"gitRef":reference,"turnIndex":turn}),
        )?;
        tx.execute("INSERT INTO checkpoints(id,task_id,turn_index,git_ref,event_seq,created_at) VALUES(?,?,?,?,?,?)",params![checkpoint,key,turn,reference,tx.last_insert_rowid(),now()])?;
        tx.commit()?;
        drop(db);
        self.changed();
        if restore {
            workspace::checkpoint(&task.path, &last.context("缺少检查点")?, true)?;
        }
        Ok(reference)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, time::Instant};

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(dir.path())
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Vela"]);
        git(&["config", "user.email", "vela@localhost"]);
        fs::write(dir.path().join("README.md"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "base"]);
        dir
    }

    fn wait(core: &Core, task: &str) -> Task {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let current = core.task(task).unwrap();
            if current.state == "READY_FOR_REVIEW" {
                return current;
            }
            assert!(Instant::now() < deadline, "任务未完成：{}", current.state);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn local_prompt_uses_normalized_events_and_managed_tasks_require_trust_and_a_clean_tree() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let bin = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(profile);
        std::env::set_var("VELA_MOCK_AGENT_EXE", bin.join("vela.exe"));
        std::env::set_var("VELA_NATIVE_HELPER", bin.join("vela-native.exe"));
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let local = core.create(&repo_id, "local", false).unwrap();
        core.prompt(&local, "你好，Vela").unwrap();
        wait(&core, &local);
        let events = core.events(&local, 0).unwrap();
        assert!(events
            .iter()
            .any(|event| event.kind == "message.delta" && event.data["role"] == "user"));
        assert!(events
            .iter()
            .any(|event| event.kind == "message.delta" && event.data["role"] == "agent"));
        assert!(
            core.create(&repo_id, "managed", true).is_err(),
            "未信任配置不得创建受管任务"
        );
        let (hash, _) = core.preview(&repo_id).unwrap();
        core.trust(&repo_id, &hash).unwrap();
        let managed = core.create(&repo_id, "managed", true).unwrap();
        let task = core.task(&managed).unwrap();
        assert!(task.path.starts_with(home.path().join("wt")));
        fs::write(task.path.join("dirty.txt"), "uncommitted\n").unwrap();
        assert!(core.archive(&managed).is_err(), "脏工作树必须保留");
        fs::remove_file(task.path.join("dirty.txt")).unwrap();
        core.archive(&managed).unwrap();
        assert!(!task.path.exists());
        std::env::remove_var("VELA_MOCK_AGENT_EXE");
        std::env::remove_var("VELA_NATIVE_HELPER");
    }

    #[test]
    fn config_hash_changes_with_trusted_bytes_and_rejects_unsafe_paths() {
        let repo = repo();
        let (_, empty) = workspace::load(repo.path()).unwrap();
        fs::write(repo.path().join(".vela.yaml"), "version: 1\n").unwrap();
        let (_, changed) = workspace::load(repo.path()).unwrap();
        assert_ne!(empty, changed);
        assert!(workspace::safe_path(repo.path(), ".git/config").is_err());
        assert!(workspace::safe_path(repo.path(), "../outside").is_err());
        assert!(workspace::safe_path(repo.path(), "src/file").is_ok());
    }
}
