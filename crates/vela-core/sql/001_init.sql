PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;

CREATE TABLE IF NOT EXISTS repositories (
  id                  TEXT PRIMARY KEY,
  name                TEXT NOT NULL,
  root_path           TEXT NOT NULL UNIQUE,
  env_kind            TEXT NOT NULL CHECK (env_kind IN ('windows', 'wsl')),
  wsl_distro          TEXT,
  default_base_ref    TEXT NOT NULL DEFAULT 'origin/main',
  trusted_config_hash TEXT,
  trusted_at          INTEGER,
  is_git              INTEGER NOT NULL DEFAULT 1,
  created_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
  id                  TEXT PRIMARY KEY,
  repo_id             TEXT NOT NULL REFERENCES repositories(id),
  mode                TEXT NOT NULL CHECK (mode IN ('vela', 'agents')),
  exec_mode           TEXT NOT NULL CHECK (exec_mode IN ('worktree', 'local')),
  sandbox_tier        TEXT NOT NULL CHECK (sandbox_tier IN ('readOnly', 'workspaceWrite', 'externalSandbox')),
  engine_id           TEXT NOT NULL,
  title               TEXT NOT NULL,
  branch_name         TEXT,
  base_ref            TEXT,
  worktree_path       TEXT,
  owns_worktree       INTEGER NOT NULL DEFAULT 1,
  slot                INTEGER,
  ports_json          TEXT NOT NULL DEFAULT '{}',
  state               TEXT NOT NULL CHECK (state IN ('WORKING','NEEDS_YOU','VERIFYING','READY_FOR_REVIEW','SLEEPING_DONE')),
  unread_attention    INTEGER NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL,
  updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_tasks_state_updated ON tasks(state, updated_at DESC);
CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_active_slot ON tasks(slot) WHERE slot IS NOT NULL;

CREATE TABLE IF NOT EXISTS sessions (
  id                  TEXT PRIMARY KEY,
  task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  engine_id           TEXT NOT NULL,
  external_session_id TEXT,
  model_id            TEXT,
  reasoning_effort    TEXT CHECK (reasoning_effort IN ('low', 'medium', 'high')),
  memory_capture_on   INTEGER NOT NULL DEFAULT 1,
  last_event_seq      INTEGER NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS engine_profiles (
  id                  TEXT PRIMARY KEY,
  name                TEXT NOT NULL,
  command             TEXT NOT NULL,
  args_json           TEXT NOT NULL DEFAULT '[]',
  env_json            TEXT NOT NULL DEFAULT '{}',
  status              TEXT NOT NULL CHECK (status IN ('unverified','verified','failed')),
  protocol_version    INTEGER,
  adapter_version     TEXT,
  digest              TEXT NOT NULL,
  reason              TEXT NOT NULL DEFAULT '',
  updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_profiles (
  id                  TEXT PRIMARY KEY,
  name                TEXT NOT NULL,
  command             TEXT NOT NULL,
  args_json           TEXT NOT NULL DEFAULT '[]',
  preset              TEXT NOT NULL DEFAULT '',
  status              TEXT NOT NULL CHECK (status IN ('unverified','verified','failed')),
  protocol_version    TEXT,
  digest              TEXT NOT NULL,
  reason              TEXT NOT NULL DEFAULT '',
  updated_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS events (
  seq                 INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  kind                TEXT NOT NULL,
  payload_json        TEXT NOT NULL,
  created_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_task_seq ON events(task_id, seq);
-- Keep this predicate in sync with event_log::ACTIVITY_SQL.
CREATE INDEX IF NOT EXISTS idx_events_activity ON events(task_id, seq)
  WHERE kind IN ('tool.call','message.delta','permission.request','prompt.queued','prompt.dispatching');
CREATE TRIGGER IF NOT EXISTS advance_session_event_cursor AFTER INSERT ON events
BEGIN
  UPDATE sessions SET last_event_seq = NEW.seq WHERE id = NEW.session_id;
END;

CREATE TABLE IF NOT EXISTS checkpoints (
  id                  TEXT PRIMARY KEY,
  task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  turn_index          INTEGER NOT NULL,
  git_ref             TEXT NOT NULL,
  event_seq           INTEGER NOT NULL,
  summary             TEXT,
  created_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS operator_policies (
  id                  TEXT PRIMARY KEY,
  scope               TEXT NOT NULL DEFAULT 'global',
  action_pattern      TEXT NOT NULL,
  decision            TEXT NOT NULL CHECK (decision IN ('Allow', 'Ask', 'Deny')),
  reason              TEXT NOT NULL,
  created_at          INTEGER NOT NULL,
  -- 0 = 旧版 SQL LIKE 语法（%/_ 通配），启动时迁移；1 = * / ? 通配、其余字面
  pattern_syntax      INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS skill_settings (
  scope               TEXT NOT NULL,
  name                TEXT NOT NULL,
  enabled             INTEGER,
  trusted_digest      TEXT,
  trusted_manifest    TEXT,
  PRIMARY KEY(scope, name)
);

CREATE TABLE IF NOT EXISTS session_grants (
  id                  TEXT PRIMARY KEY,
  session_id          TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  action_pattern      TEXT NOT NULL,
  granted_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_logs (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id             TEXT NOT NULL,
  session_id          TEXT NOT NULL,
  action_type         TEXT NOT NULL,
  command_or_target   TEXT NOT NULL,
  policy_decision     TEXT NOT NULL,
  exit_code           INTEGER,
  duration_ms         INTEGER,
  created_at          INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS usage_ledger (
  id                  INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id             TEXT NOT NULL,
  session_id          TEXT NOT NULL,
  engine_id           TEXT NOT NULL,
  model_id            TEXT NOT NULL,
  cached_input_tokens INTEGER NOT NULL DEFAULT 0,
  fresh_input_tokens  INTEGER NOT NULL DEFAULT 0,
  output_tokens       INTEGER NOT NULL DEFAULT 0,
  estimated_cost_usd  REAL NOT NULL DEFAULT 0,
  created_at          INTEGER NOT NULL
);

-- Only the latest batch is actionable. Per-task attempt events retain history.
CREATE TABLE IF NOT EXISTS verification_batch (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  run_id TEXT NOT NULL,
  repo_id TEXT NOT NULL,
  config_hash TEXT NOT NULL,
  phase TEXT NOT NULL CHECK (phase IN ('running','settled','interrupted')),
  journal BLOB NOT NULL
);

CREATE TABLE IF NOT EXISTS bots (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  role TEXT NOT NULL DEFAULT '',
  model TEXT,
  permission TEXT NOT NULL DEFAULT 'ask' CHECK (permission IN ('discuss', 'ask')),
  enabled INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS bot_tasks (
  bot_id TEXT NOT NULL REFERENCES bots(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  repo_id TEXT NOT NULL REFERENCES repositories(id),
  created_at INTEGER NOT NULL,
  PRIMARY KEY (bot_id, task_id)
);
CREATE INDEX IF NOT EXISTS idx_bot_tasks_bot_repo ON bot_tasks(bot_id, repo_id);
-- 已删除 Bot 的历史私聊任务标记（issue #476）：bot_tasks 随 Bot
-- 删除而消失后，靠此表记住任务曾属 Bot，派发一律拒绝、记忆不
-- 回退个人共享/项目记忆。不引用 bots（Bot 已删），任务删除时级联。
CREATE TABLE IF NOT EXISTS bot_task_tombstones (
  task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  bot_id TEXT NOT NULL,
  bot_name TEXT NOT NULL DEFAULT '',
  deleted_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS merge_queue (
  repo_id TEXT NOT NULL,
  branch TEXT NOT NULL,
  position INTEGER NOT NULL,
  enqueued_at INTEGER NOT NULL,
  PRIMARY KEY (repo_id, branch)
);
