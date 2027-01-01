export interface Repository {
  id: string;
  name: string;
  root: string;
  trusted: string | null;
  isGit: boolean;
}

export interface Task {
  id: string;
  repo: string;
  title: string;
  state: string;
  path: string;
  branch: string;
  base: string;
  slot: number | null;
  ports: Record<string, number>;
  managed: boolean;
  engine: string;
  provider_id?: string | null;
  model_id?: string | null;
  updated: number;
  accepting_prompts: boolean;
  accepting_steers?: boolean;
  terminal_open: boolean;
}

export interface TaskActivity {
  task: string;
  seq: number;
  kind: string;
  label: string;
  elapsed_ms: number;
}

export interface Engine {
  id: string;
  name: string;
  command: string | null;
  args: string[];
  status: string;
  protocol: number | null;
  version: string | null;
  digest: string;
  reason: string;
}

export interface ModelInfo {
  id: string;
  contextWindow?: number | null;
  maxOutputTokens?: number | null;
  priceInput?: number | null;
  priceOutput?: number | null;
  priceCacheRead?: number | null;
}

export interface Provider {
  id: string;
  name: string;
  baseUrl: string;
  wireApi: string;
  preset?: string | null;
  apiKeyConfigured: boolean;
  authHeader?: string | null;
  extraHeaders: Record<string, string>;
  extraQuery: Record<string, string>;
  extraBody: unknown;
  sendReasoning: boolean;
  models: ModelInfo[];
  status: string;
  reason: string;
}

export interface ProviderInput {
  name: string;
  baseUrl: string;
  wireApi: string;
  preset?: string | null;
  apiKey?: string | null;
  authHeader?: string | null;
  extraHeaders?: Record<string, string>;
  extraQuery?: Record<string, string>;
  extraBody?: unknown;
  sendReasoning?: boolean;
  models?: ModelInfo[];
}

export interface ProviderTestResult {
  status: string;
  latencyMs: number;
  models: string[];
  reason: string;
}

export interface ModelSelection {
  providerId: string;
  modelId: string;
}

export interface McpServer {
  id: string;
  name: string;
  command: string;
  args: string[];
  preset: string;
  status: string;
  protocol: string | null;
  digest: string;
  reason: string;
}

export interface McpTemplate {
  preset: string;
  name: string;
  command: string | null;
  args: string[];
  note: string;
}

export interface MemoryStatus {
  location: string;
  bytes: number;
  entries: number | null;
  warning: boolean;
  oversized: boolean;
}

export interface MemorySave {
  project: boolean;
  expected: string;
  text: string;
}

export interface SkillStatus {
  name: string;
  description: string;
  path: string;
  version: string;
  source: string;
  valid: boolean;
  trusted: boolean;
  enabled: boolean;
  globalEnabled: boolean;
  overrideEnabled: boolean | null;
  externalOnly: boolean;
  disableModelInvocation: boolean;
  reason: string | null;
  triggers: number;
  feedbackCount: number;
  usefulCount: number;
}

export interface SkillPreview {
  name: string;
  digest: string;
  files: string[];
  totalBytes: number;
  version: string;
  source: string;
}

export interface SkillInstallPreview extends SkillPreview {
  target: 'agents' | 'claude';
  destination: string;
}

export interface Event {
  seq: number;
  task: string;
  kind: string;
  data: Record<string, unknown>;
}

/** 审批内容详情：事件里只有元数据，preview 经桌面命令单独取（issue #95）。 */
export interface ApprovalDetail {
  kind?: string;
  preview?: string;
  previewTruncated?: boolean;
  /** 敏感操作无可核对内容预览：allow 一律不可用（issue #410）。 */
  previewUnavailable?: boolean;
  /** 含无法核对的未知语义字段：allow 一律不可用（issue #411）。 */
  unknownSemantics?: boolean;
  bytes?: number;
  sha256?: string;
  sensitive?: boolean;
}

export interface Approval {
  task: string;
  turnId?: string;
  callId?: string;
  request: string;
  target: string;
  rule: string;
  reason: string;
  session: boolean;
  detail?: ApprovalDetail;
}

export interface CommitPreview {
  task: string;
  diff: string;
  head?: string;
  tree?: string;
}

export interface EvidenceEntry {
  run: string;
  step: number;
  name: string;
  kind: string;
  size: number;
}

export interface Policy {
  id: string;
  scope: string;
  pattern: string;
  decision: string;
  reason: string;
  // 旧版迁移可能放大了这条 Allow 的 *，已降级为每次确认，待用户复核。
  legacyReview?: boolean;
}

export interface EnvironmentInfo {
  home: string;
  environment: string;
  /** 每次环境切换递增；与同一次快照内的数据必然同代。 */
  generation: number;
  distros: string[];
  distroError: string | null;
  disconnected: boolean;
  mcpError: string | null;
  version: string;
  channel?: 'stable' | 'preview';
}

export interface Bot {
  id: string;
  name: string;
  role: string;
  model: string | null;
  permission: string;
  enabled: boolean;
  created_at: number;
  updated_at: number;
}

export interface BotTask {
  bot_id: string;
  task_id: string;
  repo_id: string;
}

/** 单次刷新快照：环境与全部列表同属一个环境代次，不会跨环境拼接。 */
export interface Snapshot {
  environment: EnvironmentInfo;
  repositories: Repository[];
  tasks: Task[];
  activities?: TaskActivity[];
  engines: Engine[];
  mcpServers: McpServer[];
  mcpTemplates: McpTemplate[];
  bots: Bot[];
  botTasks: BotTask[];
}

export type TranscriptRow =
  | { kind: 'user'; text: string }
  | { kind: 'pending'; id: string; label: string }
  | { kind: 'agent'; text: string }
  | { kind: 'thinking'; text: string }
  | { kind: 'system'; text: string }
  | { kind: 'tool'; call: string; label: string; status: string }
  | {
      kind: 'verify';
      key: string;
      run: string;
      tier: string;
      step: number;
      name: string;
      status: string;
      duration: number;
      log: string;
      files: string[];
      exit: number | null;
      hook: boolean;
      optional: boolean;
    }
  | {
      kind: 'skill';
      activation: number;
      turnId: string;
      name: string;
      digest: string;
      version: string;
      source: string;
      trigger: 'explicit' | 'implicit';
      feedback: 'useful' | 'useless' | null;
    }
  | { kind: 'memory'; turnId: string; text: string | null };

export interface TranscriptState {
  task: string | null;
  cursor: number;
  /** False while event pages are still loading or retrying; gates actionable rows (#314). */
  complete: boolean;
  diffSeq: number;
  /** Settlement events (state change / checkpoint / commit) refresh the diff immediately; tool results only advance diffSeq and are coalesced (issue #146). */
  diffUrgentSeq: number;
  /** 待审批队列（到达顺序）；同任务可多条 pending，逐条渲染/清除（issue #156）。 */
  approvals: Approval[];
  rows: TranscriptRow[];
  pendingInterruptReason: string | null;
  pendingManualCompactTurn: string | null;
  memoryWarnings: string[];
}

export interface MergeQueueCommit {
  sha: string;
  subject: string;
}

export interface MergeQueueEntry {
  task: string | null;
  title: string | null;
  active: boolean;
  branch: string;
  head: string;
  base: string;
  baseIndex: number;
  commits: MergeQueueCommit[];
  commitCount: number;
  additions: number;
  deletions: number;
  status: 'merged' | 'conflicts' | 'missing' | 'merging' | 'queued' | 'ready';
  conflictFiles: string[];
  position: number | null;
  lane: number;
}

export interface MergeQueueSnapshot {
  repo: string;
  target: string;
  targetHead: string;
  merging: string | null;
  targetCommits: MergeQueueCommit[];
  entries: MergeQueueEntry[];
  message: string | null;
}
