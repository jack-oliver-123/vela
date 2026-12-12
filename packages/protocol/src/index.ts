export const PROTOCOL_VERSION = 'vela/v1' as const;
export const VELA_VERSION = '0.1.1003';

export type TaskMode = 'vela' | 'agents';
export type ExecMode = 'worktree' | 'local';
export type EnvKind = 'windows' | 'wsl';
export type SandboxTier = 'readOnly' | 'workspaceWrite' | 'externalSandbox';
export type TaskState =
  | 'WORKING'
  | 'NEEDS_YOU'
  | 'VERIFYING'
  | 'READY_FOR_REVIEW'
  | 'SLEEPING_DONE';
export type PolicyDecision = 'Allow' | 'Ask' | 'Deny';
export type RiskLevel = 'L0' | 'L1' | 'L2' | 'L3';
export type PermissionChoice = 'allow_once' | 'allow_session' | 'deny';
export type VerifyTier = 'fast' | 'full';
export type VerifyStatus = 'passed' | 'failed' | 'skipped';

export type JsonPrimitive = string | number | boolean | null;
export type JsonValue =
  | JsonPrimitive
  | JsonValue[]
  | { [key: string]: JsonValue };

export type NormalizedEventKind =
  | 'message.delta'
  | 'tool.call'
  | 'tool.result'
  | 'permission.request'
  | 'permission.decision'
  | 'elicitation.request'
  | 'verify.result'
  | 'checkpoint.created'
  | 'task.state_changed';

export const NORMALIZED_EVENT_KINDS: readonly NormalizedEventKind[] = [
  'message.delta',
  'tool.call',
  'tool.result',
  'permission.request',
  'permission.decision',
  'elicitation.request',
  'verify.result',
  'checkpoint.created',
  'task.state_changed',
];

export interface EventPayloadMap {
  'message.delta': {
    role: 'agent' | 'user' | 'system';
    chunk: string;
    turnId: string;
  };
  'tool.call': {
    callId: string;
    name: string;
    summaryLabel: string;
    argsPreview?: string;
  };
  'tool.result': {
    callId: string;
    status: 'completed' | 'failed' | 'cancelled';
    durationMs: number;
    truncated: boolean;
    outputPreview: string;
  };
  'permission.request': {
    reqId: string;
    riskLevel: RiskLevel;
    ruleName: string;
    target: string;
    reason: string;
    allowSessionOption: boolean;
    options: PermissionChoice[];
  };
  'permission.decision': {
    reqId: string;
    decision: PermissionChoice;
    note?: string;
    decidedBy: 'user' | 'policy' | 'timeout';
  };
  'elicitation.request': {
    reqId: string;
    prompt: string;
    schema: JsonValue;
    multiSelect: boolean;
    status?: 'answered' | 'cancelled' | 'timeout' | 'interrupted';
  };
  'verify.result': {
    tier: VerifyTier;
    stepName: string;
    status: VerifyStatus | 'running';
    durationMs: number;
    logTail: string;
    artifactPaths: string[];
    runId?: string;
    stepIndex?: number;
    optional?: boolean;
  };
  'checkpoint.created': {
    checkpointId: string;
    turnIndex: number;
    gitRef: string;
    summary?: string;
  };
  'task.state_changed': {
    prevState: TaskState;
    nextState: TaskState;
    reason: string;
    unreadAttention?: number;
  };
}

export interface NormalizedEvent<T = unknown> {
  seq: number;
  taskId: string;
  sessionId: string;
  kind: NormalizedEventKind;
  payload: T;
  createdAt: number;
}

export type TypedNormalizedEvent = {
  [K in NormalizedEventKind]: NormalizedEvent<EventPayloadMap[K]> & {
    kind: K;
  };
}[NormalizedEventKind];

export interface Repository {
  id: string;
  name: string;
  rootPath: string;
  envKind: EnvKind;
  wslDistro?: string | null;
  defaultBaseRef: string;
  trustedConfigHash?: string | null;
  trustedAt?: number | null;
  createdAt: number;
}

export interface Task {
  id: string;
  repoId: string;
  mode: TaskMode;
  execMode: ExecMode;
  sandboxTier: SandboxTier;
  engineId: string;
  title: string;
  branchName?: string | null;
  baseRef?: string | null;
  worktreePath?: string | null;
  ownsWorktree?: boolean;
  slot?: number | null;
  ports: Record<string, number>;
  state: TaskState;
  unreadAttention: number;
  createdAt: number;
  updatedAt: number;
}

export interface SessionRecord {
  id: string;
  taskId: string;
  engineId: string;
  externalSessionId?: string | null;
  modelId?: string | null;
  reasoningEffort?: 'low' | 'medium' | 'high' | null;
  lastEventSeq: number;
  createdAt: number;
}

export interface DiffFile {
  path: string;
  oldPath?: string;
  status: 'added' | 'modified' | 'deleted' | 'renamed';
  additions: number;
  deletions: number;
  patch: string;
  truncated: boolean;
}

export interface DiffResponse {
  baseRef: string;
  files: DiffFile[];
  additions: number;
  deletions: number;
}

export interface Checkpoint {
  id: string;
  taskId: string;
  turnIndex: number;
  gitRef: string;
  eventSeq: number;
  summary?: string | null;
  createdAt: number;
}

export interface VerifyStepResult {
  tier: VerifyTier;
  stepName: string;
  command: string;
  status: VerifyStatus;
  exitCode: number | null;
  durationMs: number;
  logTail: string;
}

export interface HealthResponse {
  ok: true;
  version: string;
  protocolVersion: typeof PROTOCOL_VERSION;
  pid: number;
  port: number;
  startedAt: number;
  eventSeq: number;
}

export interface ApiError {
  error: {
    code: string;
    message: string;
    details?: JsonValue;
  };
}

export interface CreateRepositoryRequest {
  path: string;
  name?: string;
  defaultBaseRef?: string;
}

export interface TrustRepositoryRequest {
  configHash: string;
}

export interface CreateTaskRequest {
  repoId: string;
  title: string;
  execMode?: ExecMode;
  sandboxTier?: SandboxTier;
  baseRef?: string;
  existingWorktreePath?: string;
  engineId?: string;
  prompt?: string;
}

export interface WorkspaceDiscovery {
  path: string;
  branch?: string;
  head?: string;
  bare: boolean;
  detached: boolean;
  ownership: 'local' | 'managed' | 'external' | 'orphan' | 'missing';
  taskId?: string;
}

export interface AgentDiagnostics {
  available: boolean;
  protocolVersion?: number;
  canRestore?: boolean;
  systemPrompt?: boolean;
  writeApproval: 'delegated' | 'unverified';
  reason: string;
}

export interface RepositoryConfigPreview {
  repoId: string;
  configHash: string;
  configPaths: string[];
  ignoredKeys: string[];
  needsTrust: boolean;
  config: {
    worktree: { sharedDirectories: string[]; copyFiles: string[] };
    isolation: { ports: Record<string, { base: number; stride?: number }>; env: Record<string, string> };
    verify: Record<VerifyTier, Array<{ name: string; run: string; cwd?: string; when?: string[] }>>;
  };
}

export type McpServerConfig =
  | {
      type: 'stdio';
      name: string;
      command: string;
      args: string[];
      env?: Record<string, string>;
    }
  | {
      type: 'http' | 'sse';
      name: string;
      url: string;
      headers?: Array<{ name: string; value: string }>;
    };

export interface PromptRequest {
  prompt: string;
  turnId?: string;
  references?: string[];
  attachments?: PromptAttachment[];
}

export interface PromptAttachment {
  name: string;
  mimeType: string;
  data: string;
}

export interface ElicitationField {
  name: string;
  label: string;
  type: 'string' | 'number' | 'integer' | 'boolean' | 'array';
  required: boolean;
  options?: string[];
}

export function elicitationFields(schema: JsonValue): ElicitationField[] {
  if (!schema || typeof schema !== 'object' || Array.isArray(schema)
    || !schema.properties || typeof schema.properties !== 'object' || Array.isArray(schema.properties)) return [];
  const required = Array.isArray(schema.required) ? schema.required : [];
  const fields: ElicitationField[] = [];
  for (const [name, value] of Object.entries(schema.properties)) {
    if (!value || typeof value !== 'object' || Array.isArray(value)) continue;
    const type = value.type;
    if (type !== 'string' && type !== 'number' && type !== 'integer' && type !== 'boolean' && type !== 'array') continue;
    const items = value.items;
    const options = type === 'array' && items && typeof items === 'object' && !Array.isArray(items) ? items.enum : value.enum;
    fields.push({ name, type, required: required.includes(name), label: typeof value.title === 'string' ? value.title : name,
      options: Array.isArray(options) ? options.filter((option): option is string => typeof option === 'string') : undefined });
  }
  return fields;
}

export interface PermissionDecisionRequest {
  reqId: string;
  decision: PermissionChoice;
  note?: string;
}

export interface ElicitationResponseRequest {
  reqId: string;
  answers: JsonValue;
}

export interface VerifyRequest {
  tier: VerifyTier;
  changedPaths?: string[];
}

export interface RollbackRequest {
  checkpointId: string;
}

export interface CommitRequest {
  message?: string;
}

export interface OpenInIdeRequest {
  ide?: 'idea' | 'code';
}

export type WebSocketServerMessage =
  | { type: 'event'; event: TypedNormalizedEvent }
  | { type: 'events'; events: TypedNormalizedEvent[] }
  | { type: 'sync.complete'; latest_seq: number }
  | { type: 'ping'; ts: number };

export type WebSocketClientMessage =
  | { type: 'pong'; ts: number }
  | { type: 'resume'; after_seq: number; task_id?: string };

export function eventKind<T extends NormalizedEventKind>(kind: T): T {
  return kind;
}

export function isTaskState(value: unknown): value is TaskState {
  return (
    value === 'WORKING' ||
    value === 'NEEDS_YOU' ||
    value === 'VERIFYING' ||
    value === 'READY_FOR_REVIEW' ||
    value === 'SLEEPING_DONE'
  );
}

export function isPermissionChoice(value: unknown): value is PermissionChoice {
  return (
    value === 'allow_once' || value === 'allow_session' || value === 'deny'
  );
}
