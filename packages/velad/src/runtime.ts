import { createHash, randomBytes } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { spawn } from 'node:child_process';
import type {
  Checkpoint,
  CommitRequest,
  CreateTaskRequest,
  DiffResponse,
  EventPayloadMap,
  JsonValue,
  McpServerConfig,
  NormalizedEventKind,
  PermissionChoice,
  SessionRecord,
  Task,
  TaskState,
  TypedNormalizedEvent,
  VerifyRequest,
} from '@vela/protocol';
import {
  allocatePorts,
  createCheckpoint,
  createWorktree,
  getDiff,
  gitRoot,
  isPortAvailable,
  listWorktrees,
  loadConfig,
  removeWorktree,
  rollbackCheckpoint,
  runGit,
  shortId,
  tryRunGit,
  type LoadedConfig,
  type VerifyCommand,
} from '@vela/worktree-win';
import { AcpAgent, type AgentLaunchConfig, type PermissionPrompt } from './acp-agent.js';
import { ApprovalBroker } from './broker.js';
import { VelaDatabase } from './db.js';
import {
  evaluatePolicy,
  type PolicyAction,
  type PolicyEvaluation,
} from './policy.js';
import { runVerification } from './verify.js';

interface LiveTask {
  task: Task;
  repoId: string;
  repoRoot: string;
  config: LoadedConfig['config'];
  session: SessionRecord;
  agent: AcpAgent | null;
  turnIndex: number;
  busy: boolean;
  cancelRequested: boolean;
}

export interface RuntimeOptions {
  databasePath: string;
  agentLaunch?: AgentLaunchConfig;
  mcpServers?: McpServerConfig[];
  onLog?: (line: string) => void;
}

export interface RepositoryRegistration {
  repoId: string;
  configHash: string;
  config: LoadedConfig['config'];
  configPaths: string[];
  needsTrust: boolean;
}

function md5Short(value: string): string {
  return createHash('sha256').update(value).digest('hex').slice(0, 12);
}

function taskId(): string {
  return randomBytes(4).toString('hex');
}

function preview(value: unknown): string {
  if (value === undefined || value === null) return '';
  const text = typeof value === 'string' ? value : JSON.stringify(value);
  return text.length > 800 ? `${text.slice(0, 800)}…` : text;
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function isTransientCleanupError(error: Error): boolean {
  return /EBUSY|EPERM|EACCES|ENOTEMPTY|resource busy|being used|locked|unable to remove/i.test(
    error.message,
  );
}

async function removeWorktreeWithRetry(
  options: { repoRoot: string; path: string },
  attempts = 3,
): Promise<void> {
  let lastError: Error | undefined;
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    try {
      await removeWorktree(options);
      return;
    } catch (error) {
      lastError = error as Error;
      if (!isTransientCleanupError(lastError) || attempt === attempts - 1) break;
      await delay(120 * (attempt + 1));
    }
  }
  throw lastError ?? new Error('Worktree removal failed');
}

function permissionAction(prompt: PermissionPrompt): PolicyAction {
  const raw = prompt.rawInput;
  let target = prompt.title;
  if (typeof raw === 'string') {
    target = raw;
  } else if (raw && typeof raw === 'object') {
    const record = raw as Record<string, unknown>;
    target =
      (typeof record.command === 'string' && record.command) ||
      (typeof record.path === 'string' && record.path) ||
      (typeof record.file_path === 'string' && record.file_path) ||
      preview(raw);
  }
  const kind =
    prompt.kind === 'read'
      ? 'fs.read'
      : prompt.kind === 'edit' || prompt.kind === 'delete' || prompt.kind === 'move'
        ? 'fs.write'
        : prompt.kind === 'fetch'
          ? 'http'
          : 'shell';
  return { kind, target };
}

function buildSystemPrompt(worktreePath: string): string {
  const agentsPath = resolve(worktreePath, 'AGENTS.md');
  const agents = existsSync(agentsPath)
    ? readFileSync(agentsPath, 'utf8')
    : '';
  return [
    'You are an ACP coding agent running inside a Vela managed workspace.',
    'All file paths are relative to the session cwd. Stay inside the workspace.',
    'Never run destructive commands or rewrite git history without explicit permission.',
    agents ? `\nRepository AGENTS.md:\n${agents}` : '',
  ].join('\n');
}

/** A task-level conflict such as a dirty cleanup or a prompt on a torn-down task. */
export class TaskConflictError extends Error {
  readonly statusCode = 409;
}

export class VelaRuntime {
  readonly db: VelaDatabase;
  private readonly broker = new ApprovalBroker();
  private readonly live = new Map<string, LiveTask>();
  private readonly listeners = new Set<(event: TypedNormalizedEvent) => void>();
  private readonly pendingPermissions = new Map<string, { taskId: string; evaluation: PolicyEvaluation }>();
  private readonly teardowns = new Map<string, Promise<void>>();
  private readonly workspaceWrites = new Set<string>();
  private createQueue = Promise.resolve();
  private closed = false;

  constructor(private readonly options: RuntimeOptions) {
    this.db = new VelaDatabase(options.databasePath);
  }

  private log(line: string): void {
    this.options.onLog?.(line);
  }

  onEvent(listener: (event: TypedNormalizedEvent) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit(event: TypedNormalizedEvent): void {
    for (const listener of this.listeners) listener(event);
  }

  appendEvent<K extends NormalizedEventKind>(
    taskId: string,
    sessionId: string,
    kind: K,
    payload: EventPayloadMap[K],
  ): TypedNormalizedEvent {
    const event = this.db.appendEvent({
      taskId,
      sessionId,
      kind,
      payload,
    }) as TypedNormalizedEvent;
    this.emit(event);
    return event;
  }

  private transition(
    live: LiveTask,
    nextState: TaskState,
    reason: string,
  ): void {
    if (live.task.state === nextState) return;
    const prevState = live.task.state;
    const unread = nextState === 'NEEDS_YOU' ? live.task.unreadAttention + 1 : 0;
    const updated = this.db.updateTaskState(live.task.id, nextState, unread);
    if (!updated) return;
    live.task = updated;
    this.appendEvent(live.task.id, live.session.id, 'task.state_changed', {
      prevState,
      nextState,
      reason,
    });
  }

  async registerRepository(options: {
    path: string;
    name?: string;
    defaultBaseRef?: string;
  }): Promise<RepositoryRegistration> {
    const root = await gitRoot(options.path);
    const loaded = loadConfig(root);
    const existing = this.db
      .listRepositories()
      .find((repo) => resolve(repo.rootPath).toLowerCase() === resolve(root).toLowerCase());
    const repo =
      existing ??
      this.db.createRepository({
        id: shortId(),
        name: options.name || root.split(/[\\/]/).pop() || 'repository',
        rootPath: root,
        defaultBaseRef: options.defaultBaseRef || 'origin/main',
      });
    return {
      repoId: repo.id,
      configHash: loaded.hash,
      config: loaded.config,
      configPaths: loaded.paths,
      needsTrust:
        loaded.paths.length > 0 && repo.trustedConfigHash !== loaded.hash,
    };
  }

  trustRepository(repoId: string, configHash: string) {
    const repo = this.db.getRepository(repoId);
    if (!repo) throw new Error('Repository not found');
    const loaded = loadConfig(repo.rootPath);
    if (configHash !== loaded.hash) throw new Error('Repository config changed. Review it again.');
    return this.db.trustRepository(repoId, loaded.hash);
  }

  private async startAgent(live: LiveTask): Promise<void> {
    if (live.agent) return;
    const launch = this.options.agentLaunch;
    if (!launch) throw new Error('No ACP agent configured');
    const callbacks = {
      onDelta: (chunk: string, turnId: string) => {
        this.appendEvent(live.task.id, live.session.id, 'message.delta', {
          role: 'agent',
          chunk,
          turnId,
        });
      },
      onToolCall: (event: {
        callId: string;
        name: string;
        summaryLabel: string;
        argsPreview?: string;
      }) => {
        this.appendEvent(live.task.id, live.session.id, 'tool.call', event);
      },
      onToolResult: (event: {
        callId: string;
        status: 'completed' | 'failed' | 'cancelled';
        durationMs: number;
        outputPreview: string;
      }) => {
        this.appendEvent(live.task.id, live.session.id, 'tool.result', {
          ...event,
          truncated: event.outputPreview.includes('[已截断]'),
        });
      },
      onPermission: (prompt: PermissionPrompt) =>
        this.handlePermission(live, prompt),
      onElicitation: (prompt: {
        reqId: string;
        message: string;
        schema: JsonValue;
        sessionId: string;
        toolCallId?: string | null;
      }) => this.handleElicitation(live, prompt),
      onLog: (line: string) => this.log(`[${live.task.id}] ${line}`),
      onExit: (error: Error | null) => {
        if (!error || this.closed) return;
        const liveNow = this.live.get(live.task.id);
        if (!liveNow) return;
        liveNow.agent = null;
        this.appendEvent(liveNow.task.id, liveNow.session.id, 'message.delta', {
          role: 'system',
          chunk: `\nACP Agent 已退出：${error.message}`,
          turnId: 'system',
        });
        this.transition(liveNow, 'NEEDS_YOU', 'ACP agent exited unexpectedly');
      },
    };
    const agent = new AcpAgent(launch, callbacks);
    live.agent = agent;
    let started;
    try {
      started = await agent.start({
        cwd: live.task.worktreePath || live.repoRoot,
        additionalDirectories: [],
        mcpServers: this.options.mcpServers,
        systemPrompt: buildSystemPrompt(live.task.worktreePath || live.repoRoot),
      });
    } catch (error) {
      if (agent.pid === null) live.agent = null;
      throw error;
    }
    this.db.updateExternalSession(live.session.id, started.sessionId);
    live.session = {
      ...live.session,
      externalSessionId: started.sessionId,
    };
    if (started.systemPromptApplied) {
      this.log(
        `[${live.task.id}] ACP systemPrompt applied (v${started.protocolVersion})`,
      );
    }
  }

  createTask(request: CreateTaskRequest): Promise<Task> {
    const result = this.createQueue.then(() => this.createWorkspace(request));
    this.createQueue = result.then(() => undefined, () => undefined);
    return result;
  }

  private async createWorkspace(request: CreateTaskRequest): Promise<Task> {
    const repo = this.db.getRepository(request.repoId);
    if (!repo) throw new Error('Repository not found');
    const loaded = loadConfig(repo.rootPath);
    if (
      loaded.paths.length > 0 &&
      repo.trustedConfigHash !== loaded.hash
    ) {
      throw new Error(
        'Repository config is not trusted. Review .vela.yaml and trust it before creating tasks.',
      );
    }
    const requestedRef = request.baseRef || repo.defaultBaseRef;
    const verifyBase = await tryRunGit(repo.rootPath, [
      'rev-parse',
      '--verify',
      '--end-of-options',
      `${requestedRef}^{commit}`,
    ]);
    if (!verifyBase.ok && request.baseRef) throw new Error(`Base ref not found: ${requestedRef}`);
    const baseRef = (verifyBase.result ?? await runGit(repo.rootPath, ['rev-parse', '--verify', 'HEAD'])).stdout.trim();
    const id = taskId();
    const active = this.db.listTasks().filter((task) => task.slot != null);
    const usedSlots = new Set(active.map((task) => task.slot));
    const slot = Array.from({ length: 1000 }, (_, index) => index).find((index) => !usedSlots.has(index));
    if (slot === undefined) throw new Error('No task slot available');
    const ports = await allocatePorts(loaded.config.isolation.ports, slot,
      new Set(active.flatMap((task) => Object.values(task.ports))));
    let worktreePath: string | null = null;
    let branchName: string | null = null;
    if ((request.execMode ?? 'worktree') === 'worktree') {
      const created = await createWorktree({
        repoRoot: repo.rootPath,
        baseRef,
        branchSlug: request.title,
        config: loaded.config,
        fetch: false,
      });
      worktreePath = created.path;
      branchName = created.branch;
    }
    const task = this.db.createTask({
      id,
      repoId: repo.id,
      mode: 'agents',
      execMode: request.execMode ?? 'worktree',
      sandboxTier: request.sandboxTier ?? 'workspaceWrite',
      engineId: request.engineId ?? 'acp-default',
      title: request.title,
      branchName,
      baseRef,
      worktreePath,
      slot,
      ports,
      state: 'SLEEPING_DONE',
    });
    const session = this.db.createSession({
      id: `session-${id}`,
      taskId: task.id,
      engineId: task.engineId,
    });
    const live: LiveTask = {
      task,
      repoId: repo.id,
      repoRoot: repo.rootPath,
      config: loaded.config,
      session,
      agent: null,
      turnIndex: 0,
      busy: false,
      cancelRequested: false,
    };
    this.live.set(task.id, live);
    return task;
  }

  private async handlePermission(
    live: LiveTask,
    prompt: PermissionPrompt,
  ): Promise<PermissionChoice> {
    const action = permissionAction(prompt);
    action.worktreePath = live.task.worktreePath || live.repoRoot;
    const evaluation = evaluatePolicy({
      action,
      policies: this.db.listPolicies(),
      grants: (pattern) => this.db.hasSessionGrant(live.session.id, pattern),
      sandboxTier: live.task.sandboxTier,
    });
    this.db.addAudit({
      taskId: live.task.id,
      sessionId: live.session.id,
      actionType: action.kind,
      target: action.target,
      decision: evaluation.decision,
    });
    if (evaluation.decision === 'Allow') {
      this.appendEvent(
        live.task.id,
        live.session.id,
        'permission.decision',
        {
          reqId: prompt.reqId,
          decision: 'allow_once',
          decidedBy: 'policy',
          note: evaluation.reason,
        },
      );
      return 'allow_once';
    }
    if (evaluation.decision === 'Deny') {
      this.appendEvent(
        live.task.id,
        live.session.id,
        'permission.request',
        {
          reqId: prompt.reqId,
          riskLevel: evaluation.riskLevel,
          ruleName: evaluation.ruleName,
          target: action.target,
          reason: evaluation.reason,
          allowSessionOption: false,
          options: ['deny'],
        },
      );
      this.appendEvent(
        live.task.id,
        live.session.id,
        'permission.decision',
        {
          reqId: prompt.reqId,
          decision: 'deny',
          decidedBy: 'policy',
          note: evaluation.reason,
        },
      );
      return 'deny';
    }
    const reqId = `perm-${randomBytes(4).toString('hex')}`;
    this.pendingPermissions.set(reqId, { taskId: live.task.id, evaluation });
    this.appendEvent(live.task.id, live.session.id, 'permission.request', {
      reqId,
      riskLevel: evaluation.riskLevel,
      ruleName: evaluation.ruleName,
      target: action.target,
      reason: evaluation.reason,
      allowSessionOption: evaluation.riskLevel === 'L1',
      options: evaluation.riskLevel === 'L1' ? ['allow_once', 'allow_session', 'deny'] : ['allow_once', 'deny'],
    });
    this.transition(live, 'NEEDS_YOU', 'permission requested');
    const decision = await this.broker.waitForPermission(
      reqId,
      5 * 60 * 1000,
      () => {
        this.pendingPermissions.delete(reqId);
        this.appendEvent(live.task.id, live.session.id, 'permission.decision', {
          reqId,
          decision: 'deny',
          decidedBy: 'timeout',
          note: '审批超时',
        });
        if (live.task.state === 'NEEDS_YOU') {
          this.transition(live, 'WORKING', 'permission timed out');
        }
      },
    );
    if (!this.pendingPermissions.delete(reqId)) return 'deny';
    this.appendEvent(live.task.id, live.session.id, 'permission.decision', {
      reqId,
      decision: decision.choice,
      decidedBy: 'user',
      note: decision.note,
    });
    this.db.addAudit({
      taskId: live.task.id,
      sessionId: live.session.id,
      actionType: action.kind,
      target: action.target,
      decision: decision.choice,
    });
    if (
      decision.choice === 'allow_session' &&
      evaluation.riskLevel === 'L1'
    ) {
      this.db.addSessionGrant(live.session.id, evaluation.actionPattern);
    }
    if (live.task.state === 'NEEDS_YOU') {
      this.transition(live, 'WORKING', 'permission resolved');
    }
    return decision.choice;
  }

  private async handleElicitation(
    live: LiveTask,
    prompt: {
      reqId: string;
      message: string;
      schema: JsonValue;
      sessionId: string;
      toolCallId?: string | null;
    },
  ): Promise<JsonValue> {
    const reqId = `elicit-${randomBytes(4).toString('hex')}`;
    this.appendEvent(live.task.id, live.session.id, 'elicitation.request', {
      reqId,
      prompt: prompt.message,
      schema: prompt.schema,
      multiSelect: false,
    });
    this.transition(live, 'NEEDS_YOU', 'elicitation requested');
    try {
      return await this.broker.waitForElicitation(
        reqId,
        5 * 60 * 1000,
        () => {
          if (live.task.state === 'NEEDS_YOU') {
            this.transition(live, 'WORKING', 'elicitation timed out');
          }
        },
      );
    } finally {
      if (live.task.state === 'NEEDS_YOU') {
        this.transition(live, 'WORKING', 'elicitation resolved');
      }
    }
  }

  private assertWorkspaceIdle(taskId: string): void {
    if (this.teardowns.has(taskId)) throw new TaskConflictError('Task cleanup is in progress');
    if (this.workspaceWrites.has(taskId) || this.live.get(taskId)?.busy) {
      throw new TaskConflictError('Task workspace is busy');
    }
  }

  private async withWorkspaceWrite<T>(taskId: string, run: () => Promise<T>): Promise<T> {
    this.assertWorkspaceIdle(taskId);
    this.workspaceWrites.add(taskId);
    try {
      return await run();
    } finally {
      this.workspaceWrites.delete(taskId);
    }
  }

  async prompt(taskId: string, prompt: string): Promise<Task> {
    this.assertWorkspaceIdle(taskId);
    const live = this.live.get(taskId);
    const stored = this.db.getTask(taskId);
    if (stored && stored.slot == null) {
      throw new TaskConflictError('Task has been torn down; create a new task');
    }
    if (!live) throw new Error('Task runtime not found');
    if (live.busy) throw new Error('Task is already running a prompt');
    live.busy = true;
    live.turnIndex += 1;
    const checkpointPath = live.task.worktreePath || live.repoRoot;
    try {
      if (live.agent && !live.agent.running) {
        await live.agent.stop();
        live.agent = null;
      }
      if (!live.agent) await this.startAgent(live);
      if (!live.agent) throw new Error('ACP agent is not available');
      this.appendEvent(live.task.id, live.session.id, 'message.delta', {
        role: 'user',
        chunk: prompt,
        turnId: `turn-${live.turnIndex}`,
      });
      this.transition(live, 'WORKING', 'prompt started');
      const checkpoint = await createCheckpoint({
        worktreePath: checkpointPath,
        taskId: live.task.id,
        turnIndex: live.turnIndex,
        summary: `before turn ${live.turnIndex}`,
      });
      const event = this.appendEvent(
        live.task.id,
        live.session.id,
        'checkpoint.created',
        {
          checkpointId: checkpoint.id,
          turnIndex: checkpoint.turnIndex,
          gitRef: checkpoint.gitRef,
          summary: checkpoint.summary,
        },
      );
      this.db.createCheckpoint({
        id: checkpoint.id,
        taskId: live.task.id,
        turnIndex: checkpoint.turnIndex,
        gitRef: checkpoint.gitRef,
        eventSeq: event.seq,
        summary: checkpoint.summary,
      });
      const response = live.cancelRequested ? undefined : await live.agent.prompt(prompt);
      if (live.cancelRequested || response?.stopReason === 'cancelled') {
        this.transition(live, 'READY_FOR_REVIEW', 'prompt cancelled');
      } else if (live.task.state === 'WORKING') {
        this.transition(live, 'READY_FOR_REVIEW', 'prompt completed');
      }
    } catch (error) {
      this.appendEvent(live.task.id, live.session.id, 'message.delta', {
        role: 'system',
        chunk: `\nAgent 执行失败：${(error as Error).message}`,
        turnId: `turn-${live.turnIndex}`,
      });
      this.transition(live, 'NEEDS_YOU', 'agent prompt failed');
    } finally {
      live.cancelRequested = false;
      live.busy = false;
    }
    return this.db.getTask(taskId)!;
  }

  async cancel(taskId: string): Promise<Task> {
    const live = this.live.get(taskId);
    const task = this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    if (!live?.busy || live.cancelRequested) return task;
    live.cancelRequested = true;
    for (const [reqId, pending] of this.pendingPermissions) {
      if (pending.taskId === taskId) this.broker.decidePermission(reqId, 'deny', '任务取消');
    }
    try {
      await live.agent?.cancel();
    } catch (error) {
      live.cancelRequested = false;
      throw error;
    }
    return this.db.getTask(taskId)!;
  }

  decidePermission(
    reqId: string,
    choice: PermissionChoice,
    note?: string,
  ): void {
    if (choice === 'allow_session' && this.pendingPermissions.get(reqId)?.evaluation.riskLevel !== 'L1') {
      throw new Error('This operation requires an individual approval');
    }
    if (!this.broker.decidePermission(reqId, choice, note)) {
      throw new Error('Permission request not found');
    }
  }

  respondElicitation(reqId: string, answers: JsonValue): void {
    if (!this.broker.respondElicitation(reqId, answers)) {
      throw new Error('Elicitation request not found');
    }
  }

  async getDiff(taskId: string): Promise<DiffResponse> {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    const root = task.worktreePath || live?.repoRoot;
    if (!root) throw new Error('Task has no workspace path');
    return getDiff(root, task.baseRef || 'HEAD');
  }

  listCheckpoints(taskId: string): Checkpoint[] {
    return this.db.listCheckpoints(taskId);
  }

  rollback(taskId: string, checkpointId: string): Promise<Task> {
    return this.withWorkspaceWrite(taskId, () => this.applyRollback(taskId, checkpointId));
  }

  private async applyRollback(taskId: string, checkpointId: string): Promise<Task> {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    const checkpoint = this.db.getCheckpoint(checkpointId);
    if (!checkpoint || checkpoint.taskId !== taskId) {
      throw new Error('Checkpoint not found');
    }
    const root = task.worktreePath || live?.repoRoot;
    if (!root) throw new Error('Task has no workspace path');
    await rollbackCheckpoint({ worktreePath: root, gitRef: checkpoint.gitRef });
    if (live) this.transition(live, 'READY_FOR_REVIEW', 'checkpoint rolled back');
    return this.db.getTask(taskId)!;
  }

  verify(taskId: string, request: VerifyRequest): Promise<Task> {
    return this.withWorkspaceWrite(taskId, () => this.runTaskVerification(taskId, request));
  }

  private async runTaskVerification(taskId: string, request: VerifyRequest): Promise<Task> {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    if (task.slot === null) throw new TaskConflictError('Task has been torn down; create a new task');
    const root = task.worktreePath || live?.repoRoot;
    if (!root) throw new Error('Task has no workspace path');
    const repo = this.db.getRepository(task.repoId);
    if (!repo) throw new Error('Repository not found');
    const { config } = loadConfig(repo.rootPath);
    if (root === live?.repoRoot && repo.trustedConfigHash !== loadConfig(repo.rootPath).hash) {
      throw new Error('Review and trust repository config before verification');
    }
    const steps: VerifyCommand[] =
      request.tier === 'fast' ? config.verify.fast : config.verify.full;
    if (live) this.transition(live, 'VERIFYING', `verify ${request.tier}`);
    const results = await runVerification({
      cwd: root,
      tier: request.tier,
      steps,
      changedPaths: (await this.getDiff(taskId)).files.map((file) => file.path),
      onStep: (result) => {
        this.appendEvent(task.id, live?.session.id ?? `session-${task.id}`, 'verify.result', {
          tier: result.tier,
          stepName: result.stepName,
          status: result.status,
          durationMs: result.durationMs,
          logTail: result.logTail,
          artifactPaths: [],
        });
      },
    });
    const failed = results.some((result) => result.status === 'failed');
    if (live) {
      this.transition(
        live,
        failed ? 'NEEDS_YOU' : 'READY_FOR_REVIEW',
        failed ? 'verification failed' : 'verification passed',
      );
    }
    return this.db.getTask(taskId)!;
  }

  commit(taskId: string, request: CommitRequest): Promise<string> {
    return this.withWorkspaceWrite(taskId, () => this.commitWorkspace(taskId, request));
  }

  private async commitWorkspace(taskId: string, request: CommitRequest): Promise<string> {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    const root = task.worktreePath || live?.repoRoot;
    if (!root) throw new Error('Task has no workspace path');
    const message = request.message?.trim() || `chore: ${task.title}`;
    await runGit(root, ['add', '-A']);
    await runGit(root, ['commit', '-m', message]);
    const head = await runGit(root, ['rev-parse', 'HEAD']);
    if (live) this.transition(live, 'READY_FOR_REVIEW', 'changes committed');
    return head.stdout.trim();
  }

  openInIde(taskId: string, ide: 'idea' | 'code'): void {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    const root = task.worktreePath || live?.repoRoot;
    if (!root) throw new Error('Task has no workspace path');
    const command = ide === 'idea' ? 'idea' : 'code';
    const child = spawn(command, [root], {
      detached: true,
      stdio: 'ignore',
      windowsHide: true,
    });
    child.unref();
  }

  listWorktrees(repoId: string) {
    const repo = this.db.getRepository(repoId);
    if (!repo) throw new Error('Repository not found');
    return listWorktrees(repo.rootPath);
  }

  /**
   * Task deletion is a teardown, not a row delete: stop the agent, release the
   * slot, remove the used worktree without forcing away uncommitted changes,
   * and keep the task row plus its events/audit as history. Ports still in use
   * block the whole teardown; a filesystem cleanup failure keeps the slot
   * released and the worktree path so the same DELETE can be retried.
   */
  async deleteTask(taskId: string): Promise<void> {
    const inflight = this.teardowns.get(taskId);
    if (inflight) return inflight;
    this.assertWorkspaceIdle(taskId);
    const run = Promise.resolve().then(() => this.teardownTask(taskId));
    this.teardowns.set(taskId, run);
    try {
      await run;
    } finally {
      if (this.teardowns.get(taskId) === run) this.teardowns.delete(taskId);
    }
  }

  private async teardownTask(taskId: string): Promise<void> {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    if (task.slot === null && !task.worktreePath) return;

    if (task.slot !== null) {
      if (live?.agent) {
        await live.agent.stop();
        live.agent = null;
      }
      const occupied = (await Promise.all(Object.values(task.ports).map(async (port) =>
        await isPortAvailable(port) ? null : port,
      ))).filter((port) => port !== null);
      if (occupied.length) {
        throw new TaskConflictError(`Task ports are still in use (${occupied.join(', ')}); release them and retry`);
      }
      this.db.releaseTaskSlot(taskId);
      this.markTaskTornDown(taskId, task.state, live);
      this.live.delete(taskId);
    }

    if (task.execMode !== 'worktree' || !task.worktreePath) return;
    const repo = this.db.getRepository(task.repoId);
    if (!repo) throw new Error('Task repository not found; worktree cleanup was not attempted');
    try {
      await removeWorktreeWithRetry({ repoRoot: repo.rootPath, path: task.worktreePath });
      this.db.clearTaskWorktree(taskId);
    } catch (error) {
      throw new TaskConflictError(
        `Task cleanup failed; workspace and history were preserved: ${(error as Error).message}`,
      );
    }
  }

  private markTaskTornDown(
    taskId: string,
    prevState: TaskState,
    live: LiveTask | undefined,
  ): void {
    if (prevState === 'SLEEPING_DONE') return;
    if (live) {
      this.transition(live, 'SLEEPING_DONE', 'task torn down');
      return;
    }
    const session = this.db.getSessionForTask(taskId);
    if (session) {
      this.appendEvent(taskId, session.id, 'task.state_changed', {
        prevState,
        nextState: 'SLEEPING_DONE',
        reason: 'task torn down',
      });
    }
    this.db.updateTaskState(taskId, 'SLEEPING_DONE', 0);
  }

  async close(): Promise<void> {
    this.closed = true;
    this.broker.rejectAll(new Error('velad shutting down'));
    await Promise.all(
      [...this.live.values()].map((live) => live.agent?.stop()),
    );
    this.db.close();
  }
}

export function configHashForPath(path: string): string {
  return md5Short(loadConfig(path).hash);
}
