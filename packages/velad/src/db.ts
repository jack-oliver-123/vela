import { mkdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { DatabaseSync, type StatementSync } from 'node:sqlite';
import { fileURLToPath } from 'node:url';
import { WalCheckpoint } from './wal-checkpoint.js';
import type {
  Checkpoint,
  EventPayloadMap,
  NormalizedEvent,
  NormalizedEventKind,
  Repository,
  RiskLevel,
  SessionRecord,
  Task,
  TaskState,
  TypedNormalizedEvent,
} from '@vela/protocol';

type Row = Record<string, unknown>;

/**
 * Bundled builds have no `import.meta.url`; they point this at the shipped
 * `sql/001_init.sql` instead.
 */
const schemaPath =
  process.env.VELA_SCHEMA_PATH?.trim() ||
  fileURLToPath(new URL('../sql/001_init.sql', import.meta.url));

export interface StoredPolicy {
  id: string;
  scope: string;
  actionPattern: string;
  decision: 'Allow' | 'Ask' | 'Deny';
  reason: string;
  riskLevel: RiskLevel;
}

function text(row: Row, key: string): string {
  return String(row[key] ?? '');
}

function nullableText(row: Row, key: string): string | null {
  return row[key] === null || row[key] === undefined ? null : String(row[key]);
}

function number(row: Row, key: string): number {
  return Number(row[key] ?? 0);
}

function nullableNumber(row: Row, key: string): number | null {
  return row[key] === null || row[key] === undefined
    ? null
    : Number(row[key]);
}

function repositoryFromRow(row: Row): Repository {
  return {
    id: text(row, 'id'),
    name: text(row, 'name'),
    rootPath: text(row, 'root_path'),
    envKind: text(row, 'env_kind') === 'wsl' ? 'wsl' : 'windows',
    wslDistro: nullableText(row, 'wsl_distro'),
    defaultBaseRef: text(row, 'default_base_ref'),
    trustedConfigHash: nullableText(row, 'trusted_config_hash'),
    trustedAt: nullableNumber(row, 'trusted_at'),
    createdAt: number(row, 'created_at'),
  };
}

function taskFromRow(row: Row): Task {
  return {
    id: text(row, 'id'),
    repoId: text(row, 'repo_id'),
    mode: text(row, 'mode') === 'vela' ? 'vela' : 'agents',
    execMode: text(row, 'exec_mode') === 'local' ? 'local' : 'worktree',
    sandboxTier:
      text(row, 'sandbox_tier') as Task['sandboxTier'],
    engineId: text(row, 'engine_id'),
    title: text(row, 'title'),
    branchName: nullableText(row, 'branch_name'),
    baseRef: nullableText(row, 'base_ref'),
    worktreePath: nullableText(row, 'worktree_path'),
    ownsWorktree: number(row, 'owns_worktree') === 1 && row.worktree_path != null,
    slot: nullableNumber(row, 'slot'),
    ports: JSON.parse(text(row, 'ports_json') || '{}') as Record<
      string,
      number
    >,
    state: text(row, 'state') as TaskState,
    unreadAttention: number(row, 'unread_attention'),
    createdAt: number(row, 'created_at'),
    updatedAt: number(row, 'updated_at'),
  };
}

function sessionFromRow(row: Row): SessionRecord {
  return {
    id: text(row, 'id'),
    taskId: text(row, 'task_id'),
    engineId: text(row, 'engine_id'),
    externalSessionId: nullableText(row, 'external_session_id'),
    modelId: nullableText(row, 'model_id'),
    reasoningEffort: nullableText(row, 'reasoning_effort') as SessionRecord['reasoningEffort'],
    lastEventSeq: number(row, 'last_event_seq'),
    createdAt: number(row, 'created_at'),
  };
}

function checkpointFromRow(row: Row): Checkpoint {
  return {
    id: text(row, 'id'),
    taskId: text(row, 'task_id'),
    turnIndex: number(row, 'turn_index'),
    gitRef: text(row, 'git_ref'),
    eventSeq: number(row, 'event_seq'),
    summary: nullableText(row, 'summary'),
    createdAt: number(row, 'created_at'),
  };
}

export class VelaDatabase {
  readonly db: DatabaseSync;
  private readonly insertEvent: StatementSync;
  private readonly replayGlobal: StatementSync;
  private readonly replayTask: StatementSync;
  private readonly wal?: WalCheckpoint;

  constructor(path: string) {
    if (path !== ':memory:') {
      mkdirSync(dirname(path), { recursive: true });
    }
    this.db = new DatabaseSync(path);
    this.db.exec(readFileSync(schemaPath, 'utf8'));
    if (!this.db.prepare('PRAGMA table_info(tasks)').all().some((column) => column.name === 'owns_worktree')) {
      this.db.exec('ALTER TABLE tasks ADD COLUMN owns_worktree INTEGER NOT NULL DEFAULT 1');
    }
    this.seedPolicies();
    this.insertEvent = this.db.prepare(`INSERT INTO events (task_id, session_id, kind, payload_json, created_at)
      VALUES (?, ?, ?, ?, ?)`);
    this.replayGlobal = this.db.prepare('SELECT * FROM events WHERE seq > ? ORDER BY seq ASC LIMIT ?');
    this.replayTask = this.db.prepare('SELECT * FROM events WHERE seq > ? AND task_id = ? ORDER BY seq ASC LIMIT ?');
    if (path !== ':memory:') {
      this.db.exec('PRAGMA wal_autocheckpoint = 0');
      this.wal = new WalCheckpoint(resolve(path), (error) => {
        this.db.exec('PRAGMA wal_autocheckpoint = 1000');
        process.emitWarning(`Background WAL checkpoint failed; restored synchronous checkpoints: ${error.message}`);
      });
    }
  }

  async close(): Promise<void> {
    const stopping = this.wal?.close();
    this.db.close();
    await stopping;
  }

  private seedPolicies(): void {
    const count = this.db
      .prepare('SELECT COUNT(*) AS count FROM operator_policies')
      .get() as Row;
    if (number(count, 'count') > 0) return;
    const insert = this.db.prepare(
      `INSERT INTO operator_policies
        (id, scope, action_pattern, decision, reason, created_at)
       VALUES (?, 'global', ?, ?, ?, ?)`,
    );
    const now = Date.now();
    const policies: Array<[string, string, string, RiskLevel]> = [
      ['l3-force-push', 'shell:git push --force*', 'Deny', 'L3'],
      ['l3-force-push-short', 'shell:git push -f*', 'Deny', 'L3'],
      ['l3-git-config', 'fs:write:**/.git/config', 'Deny', 'L3'],
      ['l3-ssh-read', 'fs:read:**/.ssh/**', 'Deny', 'L3'],
      ['l3-rm-rf', 'shell:rm -rf *', 'Deny', 'L3'],
      ['l2-git-push', 'shell:git push*', 'Ask', 'L2'],
      ['l2-install', 'shell:* install*', 'Ask', 'L2'],
      ['l2-http', 'http:*', 'Ask', 'L2'],
    ];
    this.db.exec('BEGIN IMMEDIATE');
    try {
      for (const [id, pattern, decision, risk] of policies) {
        insert.run(
          id,
          pattern,
          decision,
          `${risk} policy: ${pattern}`,
          now,
        );
      }
      this.db.exec('COMMIT');
    } catch (error) {
      this.db.exec('ROLLBACK');
      throw error;
    }
    this.db
      .prepare(
        `CREATE TABLE IF NOT EXISTS operator_policy_risk (
           id TEXT PRIMARY KEY,
           risk_level TEXT NOT NULL
         )`,
      )
      .run();
    const riskInsert = this.db.prepare(
      'INSERT OR REPLACE INTO operator_policy_risk (id, risk_level) VALUES (?, ?)',
    );
    for (const [id, , , risk] of policies) riskInsert.run(id, risk);
  }

  listPolicies(): StoredPolicy[] {
    const rows = this.db
      .prepare(
        `SELECT p.*, COALESCE(r.risk_level, 'L2') AS risk_level
         FROM operator_policies p
         LEFT JOIN operator_policy_risk r ON r.id = p.id
         ORDER BY p.id`,
      )
      .all() as Row[];
    return rows.map((row) => ({
      id: text(row, 'id'),
      scope: text(row, 'scope'),
      actionPattern: text(row, 'action_pattern'),
      decision: text(row, 'decision') as StoredPolicy['decision'],
      reason: text(row, 'reason'),
      riskLevel: text(row, 'risk_level') as RiskLevel,
    }));
  }

  createRepository(input: {
    id: string;
    name: string;
    rootPath: string;
    defaultBaseRef: string;
  }): Repository {
    const now = Date.now();
    this.db
      .prepare(
        `INSERT INTO repositories
          (id, name, root_path, env_kind, default_base_ref, created_at)
         VALUES (?, ?, ?, 'windows', ?, ?)`,
      )
      .run(input.id, input.name, input.rootPath, input.defaultBaseRef, now);
    return this.getRepository(input.id)!;
  }

  getRepository(id: string): Repository | null {
    const row = this.db
      .prepare('SELECT * FROM repositories WHERE id = ?')
      .get(id) as Row | undefined;
    return row ? repositoryFromRow(row) : null;
  }

  setDefaultBase(id: string, baseRef: string): void {
    this.db.prepare('UPDATE repositories SET default_base_ref = ? WHERE id = ?').run(baseRef, id);
  }

  listRepositories(): Repository[] {
    return (
      this.db
        .prepare('SELECT * FROM repositories ORDER BY created_at DESC')
        .all() as Row[]
    ).map(repositoryFromRow);
  }

  trustRepository(id: string, hash: string): Repository | null {
    this.db
      .prepare(
        'UPDATE repositories SET trusted_config_hash = ?, trusted_at = ? WHERE id = ?',
      )
      .run(hash, Date.now(), id);
    return this.getRepository(id);
  }

  createTask(input: {
    id: string;
    repoId: string;
    mode: Task['mode'];
    execMode: Task['execMode'];
    sandboxTier: Task['sandboxTier'];
    engineId: string;
    title: string;
    branchName?: string | null;
    baseRef: string;
    worktreePath?: string | null;
    ownsWorktree?: boolean;
    slot: number;
    ports: Record<string, number>;
    state: TaskState;
  }): Task {
    const now = Date.now();
    this.db
      .prepare(
        `INSERT INTO tasks
          (id, repo_id, mode, exec_mode, sandbox_tier, engine_id, title,
           branch_name, base_ref, worktree_path, owns_worktree, slot, ports_json, state,
           unread_attention, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)`,
      )
      .run(
        input.id,
        input.repoId,
        input.mode,
        input.execMode,
        input.sandboxTier,
        input.engineId,
        input.title,
        input.branchName ?? null,
        input.baseRef,
        input.worktreePath ?? null,
        input.ownsWorktree ? 1 : 0,
        input.slot,
        JSON.stringify(input.ports),
        input.state,
        now,
        now,
      );
    return this.getTask(input.id)!;
  }

  getTask(id: string): Task | null {
    const row = this.db.prepare('SELECT * FROM tasks WHERE id = ?').get(id) as
      | Row
      | undefined;
    return row ? taskFromRow(row) : null;
  }

  listTasks(): Task[] {
    // A task row is retained as history after teardown. It stays listed while
    // it still owns a slot or a worktree that must be retried, and drops out of
    // the active list once both are released.
    return (
      this.db
        .prepare(
          `SELECT * FROM tasks
           WHERE slot IS NOT NULL OR worktree_path IS NOT NULL
           ORDER BY updated_at DESC`,
        )
        .all() as Row[]
    ).map(taskFromRow);
  }

  updateTaskState(
    id: string,
    state: TaskState,
    unreadAttention?: number,
  ): Task | null {
    this.db
      .prepare(
        `UPDATE tasks SET state = ?, updated_at = ?,
          unread_attention = COALESCE(?, unread_attention)
         WHERE id = ?`,
      )
      .run(state, Date.now(), unreadAttention ?? null, id);
    return this.getTask(id);
  }

  updateTaskBranch(id: string, branchName: string): void {
    this.db
      .prepare('UPDATE tasks SET branch_name = ?, updated_at = ? WHERE id = ?')
      .run(branchName, Date.now(), id);
  }

  /**
   * Teardown releases the active slot without deleting the task row, so the
   * events, audit trail and failure scene survive as history.
   */
  releaseTaskSlot(id: string): void {
    this.db
      .prepare('UPDATE tasks SET slot = NULL, updated_at = ? WHERE id = ?')
      .run(Date.now(), id);
  }

  clearTaskWorktree(id: string): void {
    this.db
      .prepare('UPDATE tasks SET worktree_path = NULL, updated_at = ? WHERE id = ?')
      .run(Date.now(), id);
  }

  createSession(input: {
    id: string;
    taskId: string;
    engineId: string;
  }): SessionRecord {
    this.db
      .prepare(
        `INSERT INTO sessions
          (id, task_id, engine_id, last_event_seq, created_at)
         VALUES (?, ?, ?, 0, ?)`,
      )
      .run(input.id, input.taskId, input.engineId, Date.now());
    return this.getSession(input.id)!;
  }

  getSession(id: string): SessionRecord | null {
    const row = this.db
      .prepare('SELECT * FROM sessions WHERE id = ?')
      .get(id) as Row | undefined;
    return row ? sessionFromRow(row) : null;
  }

  getSessionForTask(taskId: string): SessionRecord | null {
    const row = this.db
      .prepare(
        'SELECT * FROM sessions WHERE task_id = ? ORDER BY created_at DESC LIMIT 1',
      )
      .get(taskId) as Row | undefined;
    return row ? sessionFromRow(row) : null;
  }

  updateExternalSession(id: string, externalSessionId: string): void {
    this.db
      .prepare(
        'UPDATE sessions SET external_session_id = ? WHERE id = ?',
      )
      .run(externalSessionId, id);
  }

  appendEvent<K extends NormalizedEventKind>(
    input: {
      taskId: string;
      sessionId: string;
      kind: K;
      payload: EventPayloadMap[K];
    },
  ): NormalizedEvent<EventPayloadMap[K]> {
    const now = Date.now();
    const result = this.insertEvent.run(
      input.taskId,
      input.sessionId,
      input.kind,
      JSON.stringify(input.payload),
      now,
    );
    const seq = Number(result.lastInsertRowid);
    this.wal?.wrote();
    return {
      seq,
      taskId: input.taskId,
      sessionId: input.sessionId,
      kind: input.kind,
      payload: input.payload,
      createdAt: now,
    };
  }

  private eventFromRow(row: Row): TypedNormalizedEvent {
    return {
      seq: number(row, 'seq'),
      taskId: text(row, 'task_id'),
      sessionId: text(row, 'session_id'),
      kind: text(row, 'kind') as NormalizedEventKind,
      payload: JSON.parse(text(row, 'payload_json')),
      createdAt: number(row, 'created_at'),
    } as TypedNormalizedEvent;
  }

  listEvents(options: {
    afterSeq: number;
    taskId?: string;
    limit?: number;
  }): TypedNormalizedEvent[] {
    const limit = Math.max(1, Math.min(options.limit ?? 200, 200));
    const rows = options.taskId
      ? this.replayTask.all(options.afterSeq, options.taskId, limit)
      : this.replayGlobal.all(options.afterSeq, limit);
    return rows.map((row) => this.eventFromRow(row));
  }

  latestTurnIndex(taskId: string): number {
    const row = this.db.prepare(`SELECT COALESCE(MAX(turn_index), 0) AS turn_index FROM checkpoints WHERE task_id = ?`)
      .get(taskId) as Row;
    return number(row, 'turn_index');
  }

  unresolvedPermissions(taskId: string): string[] {
    return this.db.prepare(`SELECT json_extract(request.payload_json, '$.reqId') AS req_id FROM events request
      WHERE request.task_id = ? AND request.kind = 'permission.request' AND NOT EXISTS (
        SELECT 1 FROM events decision WHERE decision.task_id = request.task_id
          AND decision.kind = 'permission.decision'
          AND json_extract(decision.payload_json, '$.reqId') = json_extract(request.payload_json, '$.reqId')
      )`).all(taskId).map((row) => String(row.req_id));
  }

  unresolvedElicitations(taskId: string): EventPayloadMap['elicitation.request'][] {
    return this.db.prepare(`SELECT request.payload_json FROM events request WHERE request.task_id = ?
      AND request.kind = 'elicitation.request' AND json_extract(request.payload_json, '$.status') IS NULL
      AND NOT EXISTS (SELECT 1 FROM events result WHERE result.task_id = request.task_id
        AND result.kind = request.kind AND result.seq > request.seq
        AND json_extract(result.payload_json, '$.reqId') = json_extract(request.payload_json, '$.reqId'))`)
      .all(taskId).map((row) => JSON.parse(String(row.payload_json)) as EventPayloadMap['elicitation.request']);
  }

  latestSeq(): number {
    const row = this.db
      .prepare('SELECT COALESCE(MAX(seq), 0) AS seq FROM events')
      .get() as Row;
    return number(row, 'seq');
  }

  createCheckpoint(input: Omit<Checkpoint, 'createdAt'>): Checkpoint {
    const createdAt = Date.now();
    this.db
      .prepare(
        `INSERT INTO checkpoints
          (id, task_id, turn_index, git_ref, event_seq, summary, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        input.id,
        input.taskId,
        input.turnIndex,
        input.gitRef,
        input.eventSeq,
        input.summary ?? null,
        createdAt,
      );
    return { ...input, createdAt };
  }

  listCheckpoints(taskId: string): Checkpoint[] {
    return (
      this.db
        .prepare(
          'SELECT * FROM checkpoints WHERE task_id = ? ORDER BY turn_index DESC',
        )
        .all(taskId) as Row[]
    ).map(checkpointFromRow);
  }

  getCheckpoint(id: string): Checkpoint | null {
    const row = this.db
      .prepare('SELECT * FROM checkpoints WHERE id = ?')
      .get(id) as Row | undefined;
    return row ? checkpointFromRow(row) : null;
  }

  addSessionGrant(sessionId: string, actionPattern: string): void {
    this.db
      .prepare(
        `INSERT INTO session_grants (id, session_id, action_pattern, granted_at)
         VALUES (?, ?, ?, ?)`,
      )
      .run(
        `grant-${Date.now()}-${Math.random().toString(16).slice(2)}`,
        sessionId,
        actionPattern,
        Date.now(),
      );
  }

  hasSessionGrant(sessionId: string, actionPattern: string): boolean {
    const row = this.db
      .prepare(
        'SELECT 1 AS ok FROM session_grants WHERE session_id = ? AND action_pattern = ? LIMIT 1',
      )
      .get(sessionId, actionPattern) as Row | undefined;
    return Boolean(row);
  }

  clearSessionGrants(sessionId: string): void {
    this.db.prepare('DELETE FROM session_grants WHERE session_id = ?').run(sessionId);
  }

  addAudit(input: {
    taskId: string;
    sessionId: string;
    actionType: string;
    target: string;
    decision: string;
    exitCode?: number | null;
    durationMs?: number | null;
  }): void {
    this.db
      .prepare(
        `INSERT INTO audit_logs
          (task_id, session_id, action_type, command_or_target,
           policy_decision, exit_code, duration_ms, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        input.taskId,
        input.sessionId,
        input.actionType,
        input.target,
        input.decision,
        input.exitCode ?? null,
        input.durationMs ?? null,
        Date.now(),
      );
  }
}
