import { createHash, randomBytes } from 'node:crypto';
import { existsSync, lstatSync, readFileSync } from 'node:fs';
import { delimiter, dirname, join, resolve } from 'node:path';
import { spawn } from 'node:child_process';
import type {
  AgentDiagnostics,
  Checkpoint,
  CommitRequest,
  CreateTaskRequest,
  DiffResponse,
  EventPayloadMap,
  JsonValue,
  McpServerConfig,
  NormalizedEventKind,
  PermissionChoice,
  PromptRequest,
  SessionRecord,
  Task,
  TaskState,
  TypedNormalizedEvent,
  VerifyRequest,
  WorkspaceDiscovery,
} from '@vela/protocol';
import { elicitationFields } from '@vela/protocol';
import {
  allocatePorts,
  canonicalPath,
  createCheckpoint,
  createWorktree,
  getChangedPaths,
  getDiff,
  gitRoot,
  interpolateEnv,
  isPortAvailable,
  listWorktrees,
  loadConfig,
  removeWorktree,
  rollbackCheckpoint,
  runGit,
  shortId,
  tryRunGit,
  worktreeBase,
  type LoadedConfig,
  type VerifyCommand,
} from '@vela/worktree-win';
import { AcpAgent, type AgentAdapter, type AgentImage, type AgentLaunchConfig, type PermissionPrompt } from './acp-agent.js';
import { ApprovalBroker } from './broker.js';
import { VelaDatabase } from './db.js';
import type { LogCategory } from './logs.js';
import {
  evaluatePolicy,
  containedPath,
  type PolicyAction,
  type PolicyEvaluation,
} from './policy.js';
import { runVerification } from './verify.js';

interface LiveTask {
  task: Task;
  repoId: string;
  repoRoot: string;
  config?: LoadedConfig['config'];
  session: SessionRecord;
  agent: AgentAdapter | null;
  turnIndex: number;
  busy: boolean;
  cancelRequested: boolean;
}

export interface RuntimeOptions {
  databasePath: string;
  agentLaunch?: AgentLaunchConfig;
  agentError?: string;
  mcpServers?: McpServerConfig[];
  onLog?: (line: string) => void;
  writeLog?: (category: LogCategory, line: string) => void;
  permissionTimeoutMs?: number;
}

export interface RepositoryRegistration {
  repoId: string;
  configHash: string;
  config: LoadedConfig['config'];
  configPaths: string[];
  ignoredKeys: string[];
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
  private readonly pendingElicitations = new Map<string, { taskId: string; schema: JsonValue }>();
  private readonly teardowns = new Map<string, Promise<void>>();
  private readonly workspaceWrites = new Set<string>();
  private createQueue = Promise.resolve();
  private readonly reservations = new Map<number, { ports: Record<string, number>; path?: string }>();
  private closed = false;
  private shutdown: Promise<void> | null = null;

  constructor(private readonly options: RuntimeOptions) {
    this.db = new VelaDatabase(options.databasePath);
  }

  private log(line: string): void {
    this.options.onLog?.(line);
    this.options.writeLog?.('agent-git', line);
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
    const unread = nextState === 'NEEDS_YOU' ? live.task.unreadAttention + 1 : live.task.unreadAttention;
    const updated = this.db.updateTaskState(live.task.id, nextState, unread);
    if (!updated) return;
    live.task = updated;
    this.appendEvent(live.task.id, live.session.id, 'task.state_changed', {
      prevState,
      nextState,
      reason,
      unreadAttention: unread,
    });
  }

  markTaskRead(taskId: string): Task {
    const task = this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    if (!task.unreadAttention) return task;
    const updated = this.db.updateTaskState(taskId, task.state, 0)!;
    const live = this.live.get(taskId);
    if (live) live.task = updated;
    const session = this.db.getSessionForTask(taskId);
    if (session) this.appendEvent(taskId, session.id, 'task.state_changed', {
      prevState: task.state, nextState: task.state, unreadAttention: 0, reason: 'attention read',
    });
    return updated;
  }

  async registerRepository(options: {
    path: string;
    name?: string;
    defaultBaseRef?: string;
  }): Promise<RepositoryRegistration> {
    const root = await gitRoot((await listWorktrees(await gitRoot(options.path)))[0]?.path ?? options.path);
    loadConfig(root);
    const existing = this.db
      .listRepositories()
      .find((repo) => canonicalPath(repo.rootPath) === canonicalPath(root));
    const defaultBaseRef = options.defaultBaseRef ?? existing?.defaultBaseRef
      ?? ((await tryRunGit(root, ['rev-parse', '--verify', 'origin/main^{commit}'])).ok
        ? 'origin/main' : 'HEAD');
    if (options.defaultBaseRef) await this.resolveBase(root, defaultBaseRef);
    const repo =
      existing ??
      this.db.createRepository({
        id: shortId(),
        name: options.name || root.split(/[\\/]/).pop() || 'repository',
        rootPath: root,
        defaultBaseRef,
      });
    if (existing && options.defaultBaseRef) this.db.setDefaultBase(repo.id, defaultBaseRef);
    return this.previewRepository(repo.id);
  }

  previewRepository(repoId: string): RepositoryRegistration {
    const repo = this.db.getRepository(repoId);
    if (!repo) throw new Error('Repository not found');
    const loaded = loadConfig(repo.rootPath);
    return {
      repoId: repo.id,
      configHash: loaded.hash,
      config: loaded.config,
      configPaths: loaded.paths,
      ignoredKeys: loaded.ignoredKeys,
      needsTrust:
        (loaded.paths.length > 0 || repo.trustedConfigHash != null) && repo.trustedConfigHash !== loaded.hash,
    };
  }

  private trustedConfig(repoId: string): LoadedConfig['config'] {
    const preview = this.previewRepository(repoId);
    if (preview.needsTrust) {
      throw new TaskConflictError('Repository config is not trusted or changed. Review it again before executing.');
    }
    return preview.config;
  }

  private async resolveBase(root: string, ref: string): Promise<string> {
    const result = await tryRunGit(root, ['rev-parse', '--verify', '--end-of-options', `${ref}^{commit}`]);
    if (!result.ok) throw new Error(`Base ref not found: ${ref}`);
    return result.result!.stdout.trim();
  }

  private taskEnvironment(task: Task, config: LoadedConfig['config']): Record<string, string> {
    const values = { ...task.ports, VELA_TASK_ID: task.id, VELA_SLOT: task.slot ?? 0 };
    const environment = interpolateEnv(config.isolation.env, values);
    for (const [name, value] of Object.entries(values)) environment[name] = String(value);
    return environment;
  }

  async recover(): Promise<void> {
    for (const task of this.db.listTasks()) {
      if (task.slot == null) continue;
      const repo = this.db.getRepository(task.repoId);
      const session = this.db.getSessionForTask(task.id);
      if (!repo || !session) throw new Error(`Incomplete runtime record for task ${task.id}`);
      const path = task.worktreePath ?? repo.rootPath;
      const directoryExists = existsSync(path);
      const repositoryExists = existsSync(repo.rootPath);
      const worktrees = directoryExists && repositoryExists && task.worktreePath ? await this.listWorktrees(repo.id).catch((error: Error) => {
        this.options.writeLog?.('system', `[${task.id}] 无法读取 Git 工作区列表：${error.message}`);
        return [];
      }) : [];
      const workspaceFound = directoryExists && repositoryExists && (!task.worktreePath || worktrees.some((entry) =>
        entry.taskId === task.id && entry.ownership !== 'missing'));
      const occupied = (await Promise.all(Object.values(task.ports).map(async (port) =>
        (await isPortAvailable(port)) ? null : port))).filter((port) => port !== null);
      if (!workspaceFound || occupied.length) {
        const reason = !workspaceFound ? `工作目录已丢失或脱离 Git：${path}` : `重启后端口仍在使用：${occupied.join(', ')}`;
        this.options.writeLog?.('system', `[${task.id}] ${reason}`);
        this.appendEvent(task.id, session.id, 'message.delta', {
          role: 'system', chunk: `${reason}。Vela 不会自动终止未知进程或删除目录。`, turnId: 'recovery',
        });
        if (!workspaceFound && !occupied.length) this.db.releaseTaskSlot(task.id);
      }
      const live: LiveTask = {
        task: this.db.getTask(task.id)!,
        repoId: repo.id,
        repoRoot: repo.rootPath,
        session,
        agent: null,
        turnIndex: this.db.latestTurnIndex(task.id),
        busy: false,
        cancelRequested: false,
      };
      if (workspaceFound && live.task.slot != null) this.live.set(task.id, live);
      for (const reqId of this.db.unresolvedPermissions(task.id)) {
        this.appendEvent(task.id, session.id, 'permission.decision', {
          reqId, decision: 'deny', decidedBy: 'policy', note: '守护进程已重启，未决审批已关闭。',
        });
      }
      for (const payload of this.db.unresolvedElicitations(task.id)) {
        this.appendEvent(task.id, session.id, 'elicitation.request', { ...payload, status: 'interrupted' });
      }
      if (!workspaceFound || occupied.length || task.state === 'WORKING' || task.state === 'VERIFYING' || task.state === 'NEEDS_YOU') {
        this.appendEvent(task.id, session.id, 'message.delta', {
          role: 'system', chunk: '守护进程已重启。在途操作已中断，不会自动重放。', turnId: 'recovery',
        });
        this.transition(live, 'NEEDS_YOU', 'daemon restarted; operation interrupted');
      }
    }
  }

  trustRepository(repoId: string, configHash: string) {
    const repo = this.db.getRepository(repoId);
    if (!repo) throw new Error('Repository not found');
    const loaded = loadConfig(repo.rootPath);
    if (configHash !== loaded.hash) throw new Error('Repository config changed. Review it again.');
    return this.db.trustRepository(repoId, loaded.hash);
  }

  async inspectAgent(): Promise<AgentDiagnostics> {
    const launch = this.options.agentLaunch;
    if (!launch) return { available: false, writeApproval: 'unverified', reason: this.options.agentError ?? '未配置 ACP Agent。' };
    const agent = new AcpAgent(launch, {
      onDelta: () => undefined, onToolCall: () => undefined, onToolResult: () => undefined,
      onPermission: async () => 'deny', onElicitation: async () => null,
      onLog: () => undefined, onExit: () => undefined,
    });
    try {
      return await agent.inspect(dirname(process.execPath));
    } catch (error) {
      return { available: false, writeApproval: 'unverified', reason: (error as Error).message };
    }
  }

  private assertAgentCoverage(tier: Task['sandboxTier']): void {
    if (this.options.agentError) throw new TaskConflictError(this.options.agentError);
    if (tier === 'externalSandbox') throw new TaskConflictError('没有已验证的外部沙箱适配器，无法启用 externalSandbox。');
    if (this.options.agentLaunch && !this.options.agentLaunch.bundledMock && !this.options.agentLaunch.claudeRestricted) {
      throw new TaskConflictError('无法确认该外部 ACP Agent 的写入会在执行前交给 Vela 审批，已禁止启动。');
    }
  }

  private async startAgent(live: LiveTask, config: LoadedConfig['config']): Promise<void> {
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
        this.closePendingInteractions(liveNow.task.id, 'ACP Agent 已退出');
        this.appendEvent(liveNow.task.id, liveNow.session.id, 'message.delta', {
          role: 'system',
          chunk: `\nACP Agent 已退出：${error.message}`,
          turnId: 'system',
        });
        this.transition(liveNow, 'NEEDS_YOU', 'ACP agent exited unexpectedly');
      },
    };
    this.assertAgentCoverage(live.task.sandboxTier);
    const agent = new AcpAgent({ ...launch, env: { ...this.taskEnvironment(live.task, config), ...launch.env } }, callbacks);
    live.agent = agent;
    let started;
    try {
      started = await agent.start({
        cwd: live.task.worktreePath || live.repoRoot,
        additionalDirectories: [],
        mcpServers: this.options.mcpServers,
        systemPrompt: buildSystemPrompt(live.task.worktreePath || live.repoRoot),
        externalSessionId: live.session.externalSessionId,
      });
    } catch (error) {
      if (agent.pid === null) live.agent = null;
      throw error;
    }
    if (live.session.externalSessionId && !started.restored) {
      this.appendEvent(live.task.id, live.session.id, 'message.delta', {
        role: 'system', chunk: 'ACP 不支持恢复原会话；历史仍可查看，已开始新会话。', turnId: 'recovery',
      });
      this.db.clearSessionGrants(live.session.id);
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

  async createTask(request: CreateTaskRequest): Promise<Task> {
    if (this.closed) throw new TaskConflictError('Daemon is shutting down');
    const result = this.createQueue.then(() => this.reserveWorkspace(request));
    this.createQueue = result.then(() => undefined, () => undefined);
    const reservation = await result;
    try {
      return await this.createWorkspace(request, reservation);
    } finally {
      this.reservations.delete(reservation.slot);
    }
  }

  private async reserveWorkspace(request: CreateTaskRequest) {
    const repo = this.db.getRepository(request.repoId);
    if (!repo) throw new Error('Repository not found');
    const config = this.trustedConfig(repo.id);
    this.assertAgentCoverage(request.sandboxTier ?? 'workspaceWrite');
    const execMode = request.execMode ?? 'worktree';
    if (execMode === 'local' && request.existingWorktreePath) throw new Error('Local mode cannot attach an external worktree');
    const external = request.existingWorktreePath
      ? (await this.listWorktrees(repo.id)).find((entry) =>
          entry.ownership === 'external' && !entry.bare && !entry.taskId
          && canonicalPath(entry.path) === canonicalPath(request.existingWorktreePath!))
      : undefined;
    if (request.existingWorktreePath && !external) throw new TaskConflictError('External worktree is not available for attachment');
    const requestedRef = request.baseRef || repo.defaultBaseRef;
    const baseRef = await this.resolveBase(repo.rootPath, requestedRef);
    const existingPath = execMode === 'local' ? repo.rootPath : external?.path;
    const active = this.db.listTasks().filter((task) => task.slot != null);
    const pathKey = existingPath && canonicalPath(existingPath);
    if (pathKey && ([...this.reservations.values()].some((reservation) => reservation.path === pathKey) || active.some((task) => {
      const path = task.worktreePath ?? this.db.getRepository(task.repoId)?.rootPath;
      return path && canonicalPath(path) === pathKey;
    }))) throw new TaskConflictError('Workspace already has an active task');
    const id = taskId();
    const usedSlots = new Set([...active.map((task) => task.slot), ...this.reservations.keys()]);
    const slot = Array.from({ length: 1000 }, (_, index) => index).find((index) => !usedSlots.has(index));
    if (slot === undefined) throw new Error('No task slot available');
    const ports = await allocatePorts(config.isolation.ports, slot, new Set(
      [...active, ...this.reservations.values()].flatMap((task) => Object.values(task.ports)),
    ));
    this.reservations.set(slot, { ports, path: pathKey });
    return { id, repo, config, external, execMode, baseRef, slot, ports };
  }

  private async createWorkspace(request: CreateTaskRequest, reservation: Awaited<ReturnType<VelaRuntime['reserveWorkspace']>>): Promise<Task> {
    const { id, repo, config, external, execMode, baseRef, slot, ports } = reservation;
    let worktreePath = external?.path ?? null;
    let branchName = external?.branch?.replace(/^refs\/heads\//, '') ?? null;
    const ownsWorktree = execMode === 'worktree' && !external;
    let warnings: string[] = [];
    if (ownsWorktree) {
      const created = await createWorktree({
        repoRoot: repo.rootPath,
        baseRef,
        branchSlug: request.title,
        config,
        fetch: false,
      });
      worktreePath = created.path;
      branchName = created.branch;
      warnings = created.warnings;
    }
    const task = this.db.createTask({
      id,
      repoId: repo.id,
      mode: 'agents',
      execMode,
      sandboxTier: request.sandboxTier ?? 'workspaceWrite',
      engineId: this.options.agentLaunch?.claudeRestricted ? 'claude-restricted' : request.engineId ?? 'acp-default',
      title: request.title,
      branchName,
      baseRef,
      worktreePath,
      ownsWorktree,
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
      config,
      session,
      agent: null,
      turnIndex: 0,
      busy: false,
      cancelRequested: false,
    };
    this.live.set(task.id, live);
    this.log(`[${task.id}] 已绑定 ${ownsWorktree ? '受管 Worktree' : external ? '外部 Worktree' : '本地仓库'}`);
    for (const warning of warnings) {
      this.appendEvent(task.id, session.id, 'message.delta', { role: 'system', chunk: `${warning}\n`, turnId: 'workspace' });
    }
    return task;
  }

  private async handlePermission(
    live: LiveTask,
    prompt: PermissionPrompt,
  ): Promise<PermissionChoice> {
    const action = permissionAction(prompt);
    const canAllow = prompt.options.some((option) => option.kind === 'allow_once');
    action.worktreePath = live.task.worktreePath || live.repoRoot;
    const evaluation = evaluatePolicy({
      action,
      policies: this.db.listPolicies(),
      grants: (pattern) => this.db.hasSessionGrant(live.session.id, pattern),
      sandboxTier: live.task.sandboxTier,
    });
    if (!canAllow && evaluation.decision !== 'Deny') {
      Object.assign(evaluation, { decision: 'Deny', ruleName: 'ACP_ALLOW_ONCE_UNAVAILABLE', reason: '适配器未提供单次允许，不能安全批准此操作。' });
    }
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
      const reqId = `perm-${randomBytes(8).toString('hex')}`;
      this.appendEvent(
        live.task.id,
        live.session.id,
        'permission.request',
        {
          reqId,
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
          reqId,
          decision: 'deny',
          decidedBy: 'policy',
          note: evaluation.reason,
        },
      );
      return 'deny';
    }
    const reqId = `perm-${randomBytes(8).toString('hex')}`;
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
      this.options.permissionTimeoutMs ?? 5 * 60 * 1000,
      () => {
        this.pendingPermissions.delete(reqId);
        this.appendEvent(live.task.id, live.session.id, 'permission.decision', {
          reqId,
          decision: 'deny',
          decidedBy: 'timeout',
          note: '审批超时',
        });
        this.db.addAudit({ taskId: live.task.id, sessionId: live.session.id,
          actionType: action.kind, target: action.target, decision: 'timeout' });
        this.resumeAfterAttention(live, 'permission timed out');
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
    this.resumeAfterAttention(live, 'permission resolved');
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
    const fields = elicitationFields(prompt.schema);
    const payload = {
      reqId,
      prompt: prompt.message,
      schema: prompt.schema,
      multiSelect: fields.some((field) => field.type === 'array'),
    };
    this.pendingElicitations.set(reqId, { taskId: live.task.id, schema: prompt.schema });
    this.appendEvent(live.task.id, live.session.id, 'elicitation.request', payload);
    this.transition(live, 'NEEDS_YOU', 'elicitation requested');
    let status: EventPayloadMap['elicitation.request']['status'] = 'interrupted';
    try {
      let expired = false;
      const answers = await this.broker.waitForElicitation(reqId, 5 * 60 * 1000, () => { expired = true; });
      status = expired ? 'timeout' : answers === null ? 'cancelled' : 'answered';
      return answers;
    } finally {
      this.pendingElicitations.delete(reqId);
      this.appendEvent(live.task.id, live.session.id, 'elicitation.request', { ...payload, status });
      this.resumeAfterAttention(live, 'elicitation resolved');
    }
  }

  private resumeAfterAttention(live: LiveTask, reason: string): void {
    if (live.task.state !== 'NEEDS_YOU' || !live.agent?.running) return;
    if ([...this.pendingPermissions.values(), ...this.pendingElicitations.values()].some((item) => item.taskId === live.task.id)) return;
    this.transition(live, 'WORKING', reason);
  }

  private closePendingInteractions(taskId: string, reason: string): void {
    for (const [reqId, pending] of this.pendingPermissions) {
      if (pending.taskId === taskId) this.broker.decidePermission(reqId, 'deny', reason);
    }
    for (const [reqId, pending] of this.pendingElicitations) {
      if (pending.taskId === taskId) this.broker.respondElicitation(reqId, null);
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

  async prompt(taskId: string, input: string | PromptRequest): Promise<Task> {
    if (this.closed) throw new TaskConflictError('Daemon is shutting down');
    this.assertWorkspaceIdle(taskId);
    const live = this.live.get(taskId);
    const stored = this.db.getTask(taskId);
    if (stored && stored.slot == null) {
      throw new TaskConflictError('Task has been torn down; create a new task');
    }
    if (!live) throw new Error('Task runtime not found');
    if (live.busy) throw new Error('Task is already running a prompt');
    const config = this.trustedConfig(live.repoId);
    this.assertAgentCoverage(live.task.sandboxTier);
    if (Boolean(this.options.agentLaunch?.claudeRestricted) !== (live.task.engineId === 'claude-restricted')) {
      throw new TaskConflictError('任务绑定的 ACP 适配器已变更，请切回原适配器或新建任务。');
    }
    const prompt = typeof input === 'string' ? { prompt: input } : input;
    const content = this.promptContent(live.task.worktreePath ?? live.repoRoot, prompt);
    live.busy = true;
    live.turnIndex += 1;
    const checkpointPath = live.task.worktreePath || live.repoRoot;
    try {
      if (live.agent && (!live.agent.running || JSON.stringify(config.isolation) !== JSON.stringify(live.config?.isolation))) {
        await live.agent.stop();
        live.agent = null;
      }
      live.config = config;
      if (!live.agent) await this.startAgent(live, config);
      if (!live.agent) throw new Error('ACP agent is not available');
      this.appendEvent(live.task.id, live.session.id, 'message.delta', {
        role: 'user',
        chunk: [prompt.prompt, ...(prompt.references ?? []).map((path) => `@${path}`), ...(prompt.attachments ?? []).map((attachment) => `[附件：${attachment.name}]`)].filter(Boolean).join('\n'),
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
      const response = live.cancelRequested ? undefined : await live.agent.prompt(content.text, `turn-${live.turnIndex}`, content.images);
      if (live.cancelRequested || response?.stopReason === 'cancelled') {
        this.transition(live, 'READY_FOR_REVIEW', 'prompt cancelled');
      } else if (live.task.state === 'WORKING') {
        this.transition(live, 'READY_FOR_REVIEW', 'prompt completed');
      }
    } catch (error) {
      this.closePendingInteractions(taskId, 'Agent 请求中断');
      const failedAgent = live.agent;
      if (failedAgent) {
        await failedAgent.stop();
        live.agent = null;
      }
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
    this.closePendingInteractions(taskId, '任务取消');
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
    const pending = this.pendingElicitations.get(reqId);
    if (!pending) throw new TaskConflictError('Elicitation request not found');
    if (answers !== null) {
      if (typeof answers !== 'object' || Array.isArray(answers)) throw new TaskConflictError('Elicitation answers must be an object');
      const fields = new Map(elicitationFields(pending.schema).map((field) => [field.name, field]));
      if (Object.keys(answers).some((key) => !fields.has(key))) throw new TaskConflictError('Unknown elicitation field');
      for (const field of fields.values()) {
        const answer = answers[field.name];
        if (answer === undefined && !field.required) continue;
        const valid = field.type === 'array'
          ? Array.isArray(answer) && answer.every((item) => typeof item === 'string' && field.options?.includes(item))
          : field.type === 'integer' ? typeof answer === 'number' && Number.isSafeInteger(answer)
            : typeof answer === field.type && (!field.options || (typeof answer === 'string' && field.options.includes(answer)));
        if (!valid) throw new TaskConflictError(`Invalid elicitation answer: ${field.label}`);
      }
    }
    if (!this.broker.respondElicitation(reqId, answers)) {
      throw new Error('Elicitation request not found');
    }
  }

  async findWorkspaceFiles(taskId: string, query: string): Promise<string[]> {
    const task = this.db.getTask(taskId);
    const root = task?.worktreePath ?? (task && this.db.getRepository(task.repoId)?.rootPath);
    if (!root || task?.slot == null) throw new TaskConflictError('Task has no active workspace');
    const { stdout } = await runGit(root, ['ls-files', '-c', '-o', '--exclude-standard', '-z']);
    const needle = query.toLowerCase();
    return [...new Set(stdout.split('\0'))].filter((path) => path && path.toLowerCase().includes(needle)).slice(0, 10);
  }

  private promptContent(root: string, input: PromptRequest): { text: string; images: AgentImage[] } {
    const sections = [input.prompt];
    const images: AgentImage[] = [];
    const readText = (label: string, data: Buffer) => {
      if (data.length > 64 * 1024 || data.includes(0)) throw new TaskConflictError(`${label} 不是可用的 UTF-8 文本（上限 64 KiB）`);
      let value: string;
      try { value = new TextDecoder('utf-8', { fatal: true }).decode(data); } catch {
        throw new TaskConflictError(`${label} 不是有效的 UTF-8 文本`);
      }
      sections.push(`${label}\n${value}`);
    };
    for (const path of input.references ?? []) {
      const safe = containedPath(root, path);
      const stat = lstatSync(safe, { throwIfNoEntry: false });
      if (!stat?.isFile() || stat.size > 64 * 1024) throw new TaskConflictError(`无法引用工作区文件：${path}`);
      readText(`引用文件：${path}`, readFileSync(safe));
    }
    for (const attachment of input.attachments ?? []) {
      const data = Buffer.from(attachment.data, 'base64');
      if (attachment.mimeType.startsWith('image/')) {
        images.push({ type: 'image', mimeType: attachment.mimeType, data: attachment.data });
        sections.push(`图片附件：${attachment.name}`);
      } else {
        readText(`附件：${attachment.name}`, data);
      }
    }
    return { text: sections.filter(Boolean).join('\n\n'), images };
  }

  async getDiff(taskId: string, options?: { metadata?: boolean; path?: string }): Promise<DiffResponse> {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    const root = task.worktreePath || (task.execMode === 'local' && task.slot != null && this.db.getRepository(task.repoId)?.rootPath);
    if (!root) throw new Error('Task has no workspace path');
    return getDiff(root, task.baseRef || 'HEAD', options);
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
    const config = this.trustedConfig(task.repoId);
    const sessionId = live?.session.id ?? this.db.getSessionForTask(task.id)?.id;
    if (!sessionId) throw new Error('Task session not found');
    const runId = randomBytes(8).toString('hex');
    this.db.addAudit({ taskId: task.id, sessionId, actionType: `verify.${request.tier}`, target: 'run', decision: 'start' });
    const steps: VerifyCommand[] =
      request.tier === 'fast' ? config.verify.fast : config.verify.full;
    if (!steps.length) {
      this.db.addAudit({ taskId: task.id, sessionId, actionType: `verify.${request.tier}`, target: 'run', decision: 'no_steps' });
      throw new TaskConflictError(`未配置 Verify ${request.tier} 步骤。`);
    }
    const changedPaths = await getChangedPaths(root, task.baseRef || 'HEAD');
    if (live) this.transition(live, 'VERIFYING', `verify ${request.tier}`);
    const results = await runVerification({
      cwd: root,
      env: this.taskEnvironment(task, config),
      beforeStep: () => { this.trustedConfig(task.repoId); },
      tier: request.tier,
      steps,
      changedPaths,
      onOutput: (step, stepIndex, logTail, durationMs) => {
        this.appendEvent(task.id, sessionId, 'verify.result', {
          tier: request.tier, stepName: step.name, status: 'running', durationMs, logTail,
          artifactPaths: [], runId, stepIndex, optional: step.optional,
        });
      },
      onStep: (result, stepIndex) => {
        this.db.addAudit({ taskId: task.id, sessionId, actionType: `verify.${request.tier}`, target: result.stepName,
          decision: result.status, exitCode: result.exitCode, durationMs: result.durationMs });
        this.options.writeLog?.('verify', `[${task.id}] ${request.tier} ${result.stepName} ${result.status} (${result.durationMs}ms)\n${result.logTail}`);
        this.appendEvent(task.id, sessionId, 'verify.result', {
          tier: result.tier,
          stepName: result.stepName,
          status: result.status,
          durationMs: result.durationMs,
          logTail: result.logTail,
          artifactPaths: [],
          runId,
          stepIndex,
          optional: steps[stepIndex]?.optional,
        });
      },
    }).catch((error: unknown) => {
      if (live) this.transition(live, 'NEEDS_YOU', 'verification setup failed');
      throw error;
    });
    const failed = results.some((result, index) => result.status === 'failed' && !steps[index]?.optional);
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
    this.log(`[${task.id}] 本地提交 ${head.stdout.trim()}`);
    if (live) this.transition(live, 'READY_FOR_REVIEW', 'changes committed');
    return head.stdout.trim();
  }

  async openInIde(taskId: string, ide: 'idea' | 'code'): Promise<void> {
    const live = this.live.get(taskId);
    const task = live?.task ?? this.db.getTask(taskId);
    if (!task) throw new Error('Task not found');
    const root = task.worktreePath || live?.repoRoot;
    if (!root) throw new Error('Task has no workspace path');
    let command = ide === 'idea' ? 'idea' : 'code';
    if (process.platform === 'win32') {
      if (ide === 'idea') command = 'idea64.exe';
      else {
        const directories = (process.env.PATH ?? '').split(delimiter).map((path) => path.trim().replace(/^"|"$/g, '')).filter(Boolean);
        const binary = directories.flatMap((path) => [join(path, 'Code.exe'), join(dirname(path), 'Code.exe')]).find(existsSync);
        if (!binary) throw new Error('未在 PATH 对应的安装目录找到 VS Code 的 Code.exe。');
        command = binary;
      }
    }
    const child = spawn(command, [root], {
      detached: true,
      stdio: 'ignore',
      windowsHide: true,
    });
    await new Promise<void>((resolve, reject) => {
      child.once('error', reject);
      child.once('spawn', resolve);
    });
    child.unref();
  }

  async listWorktrees(repoId: string): Promise<WorkspaceDiscovery[]> {
    const repo = this.db.getRepository(repoId);
    if (!repo) throw new Error('Repository not found');
    const known = new Map(this.db.listTasks().filter((task) => task.repoId === repoId && task.worktreePath)
      .map((task) => [canonicalPath(task.worktreePath!), task]));
    const entries: WorkspaceDiscovery[] = (await listWorktrees(repo.rootPath)).map((entry, index) => {
      const path = canonicalPath(entry.path);
      const task = known.get(path);
      known.delete(path);
      const ownership = !existsSync(entry.path) ? 'missing'
        : index === 0 ? 'local'
        : task?.ownsWorktree ? 'managed'
        : !task && dirname(path) === canonicalPath(worktreeBase()) ? 'orphan'
        : 'external';
      return { ...entry, ownership, taskId: task?.id };
    });
    for (const task of known.values()) {
      entries.push({ path: task.worktreePath!, bare: false, detached: false, ownership: 'missing', taskId: task.id });
    }
    return entries;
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
    if (!task.ownsWorktree) {
      this.db.clearTaskWorktree(taskId);
      return;
    }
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

  prepareShutdown(): Promise<void> {
    this.shutdown ??= (async () => {
      this.closed = true;
      for (const id of this.live.keys()) this.closePendingInteractions(id, '守护进程关闭');
      this.broker.rejectAll(new Error('velad shutting down'));
      await Promise.all([...this.live.values()].map((live) => live.agent?.stop()));
    })();
    return this.shutdown;
  }

  async close(): Promise<void> {
    await this.prepareShutdown();
    await this.db.close();
  }
}

export function configHashForPath(path: string): string {
  return md5Short(loadConfig(path).hash);
}
