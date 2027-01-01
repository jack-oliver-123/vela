import { invoke } from '@tauri-apps/api/core';
import type {
  Approval,
  Bot,
  BotTask,
  CommitPreview,
  Engine,
  EnvironmentInfo,
  Event,
  EvidenceEntry,
  MergeQueueSnapshot,
  McpServer,
  McpTemplate,
  MemorySave,
  MemoryStatus,
  ModelInfo,
  ModelSelection,
  Policy,
  Provider,
  ProviderInput,
  ProviderTestResult,
  Repository,
  SkillInstallPreview,
  SkillPreview,
  SkillStatus,
  Snapshot,
  Task,
} from './types';

export const PROVIDERS_CHANGED_EVENT = 'vela:providers-changed';

function notifyProvidersChanged() {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new Event(PROVIDERS_CHANGED_EVENT));
  }
}

function providerMutation<T>(action: Promise<T>): Promise<T> {
  return action.then((result) => {
    notifyProvidersChanged();
    return result;
  });
}

export const api = {
  // 刷新只走单次快照：环境与全部列表同代，切换瞬间不会拼出跨环境数据。
  snapshot: () => invoke<Snapshot>('vela_snapshot'),
  bots: () => invoke<Bot[]>('vela_bots'),
  botTasks: () => invoke<BotTask[]>('vela_bot_tasks'),
  botCreate: (name: string, role: string, model: string | null, permission: string) =>
    invoke<Bot>('vela_bot_create', { name, role, model, permission }),
  botUpdate: (
    id: string,
    name: string,
    role: string,
    model: string | null,
    permission: string,
    enabled: boolean,
  ) =>
    invoke<Bot>('vela_bot_update', { id, name, role, model, permission, enabled }),
  botDelete: (id: string) => invoke<void>('vela_bot_delete', { id }),
  botChat: (botId: string, repo: string) =>
    invoke<string>('vela_bot_chat', { botId, repo }),
  botMemoryStatus: (botId: string, repo: string) =>
    invoke<MemoryStatus>('vela_bot_memory_status', { botId, repo }),
  botMemory: (botId: string, repo: string) =>
    invoke<string>('vela_bot_memory', { botId, repo }),
  botSaveMemory: (botId: string, repo: string, expected: string, content: string) =>
    invoke<void>('vela_bot_save_memory', { botId, repo, expected, content }),
  engines: () => invoke<Engine[]>('vela_engines'),
  revision: () => invoke<number>('vela_revision'),
  register: (path: string) => invoke<string>('vela_register', { path }),
  sessionWorkspace: (hint: string) => invoke<string>('vela_session_workspace', { hint }),
  discardSessionWorkspace: (repo: string) => invoke<void>('vela_discard_session_workspace', { repo }),
  preview: (repo: string) => invoke<[string, string]>('vela_preview', { repo }),
  trust: (repo: string, hash: string) => invoke<void>('vela_trust', { repo, hash }),
  localBranchRefs: (repo: string) => invoke<string[]>('vela_local_branch_refs', { repo }),
  createTask: (repo: string, title: string, managed: boolean, engine?: string, baseRef?: string) =>
    invoke<string>('vela_create_task', {
      repo, title, managed, engine: engine ?? null, ...(baseRef === undefined ? {} : { baseRef }),
    }),
  prompt: (task: string, text: string) => invoke<void>('vela_prompt', { task, text }),
  steer: (task: string, text: string) => invoke<void>('vela_steer', { task, text }),
  queue: (task: string, text: string) => invoke<void>('vela_queue', { task, text }),
  stop: (task: string) => invoke<void>('vela_stop', { task }),
  sleep: (task: string) => invoke<void>('vela_sleep', { task }),
  wake: (task: string) => invoke<void>('vela_wake', { task }),
  archive: (task: string) => invoke<void>('vela_archive', { task }),
  pendingApproval: (task: string) => invoke<Approval | null>('vela_pending_approval', { task }),
  decide: (request: string, choice: string) =>
    invoke<void>('vela_decide', { request, choice }),
  decideBuiltinChat: (task: string, turn: string, request: string, text: string) =>
    invoke<void>('vela_decide_builtin_chat', { task, turn, request, text }),
  events: (task: string, cursor: number, limit: number) =>
    invoke<Event[]>('vela_events', { task, cursor, limit }),
  eventsTail: (task: string, cursor: number, limit: number) =>
    invoke<Event[]>('vela_events_tail', { task, cursor, limit }),
  diff: (task: string) => invoke<string>('vela_diff', { task }),
  previewCommit: (task: string) => invoke<CommitPreview>('vela_preview_commit', { task }),
  commit: (preview: CommitPreview, message: string) =>
    invoke<string>('vela_commit', { preview, message }),
  checkpoint: (task: string, restore: boolean) =>
    invoke<string>('vela_checkpoint', { task, restore }),
  verify: (task: string, tier: string) => invoke<void>('vela_verify', { task, tier }),
  evidenceIndex: (task: string, run: string, step: number) =>
    invoke<EvidenceEntry[]>('vela_evidence_index', { task, runId: run, step }),
  evidence: (task: string, run: string, step: number, name: string) =>
    invoke<string>('vela_evidence', { task, runId: run, step, name }),
  repair: (task: string, run: string) => invoke<void>('vela_repair', { task, runId: run }),
  integrationPreflight: (task: string) => invoke<unknown>('vela_integration_preflight', { task }),
  reviewAction: (task: string, action: string) =>
    invoke<void>('vela_review_action', { task, action }),
  today: () => invoke<string>('vela_today'),
  memoryStatus: (task: string, project: boolean) =>
    invoke<MemoryStatus>('vela_memory_status', { task, project }),
  memory: (task: string, project: boolean) =>
    invoke<string>('vela_memory', { task, project }),
  memoryEnabled: (task: string) => invoke<boolean>('vela_memory_enabled', { task }),
  setMemory: (task: string, enabled: boolean) =>
    invoke<void>('vela_set_memory', { task, enabled }),
  saveMemory: (task: string, project: boolean, expected: string, content: string) =>
    invoke<void>('vela_save_memory', { task, project, expected, content }),
  memoryCandidate: (task: string, turn: string) =>
    invoke<string | null>('vela_memory_candidate', { task, turn }),
  resolveMemoryCandidate: (task: string, turn: string, save: MemorySave | null) =>
    invoke<void>('vela_resolve_memory_candidate', { task, turn, save }),
  skills: (task: string | null) => invoke<SkillStatus[]>('vela_skills', { task }),
  previewSkill: (name: string) => invoke<SkillPreview>('vela_preview_skill', { name }),
  setSkillEnabled: (task: string | null, name: string, enabled: boolean | null) =>
    invoke<void>('vela_set_skill_enabled', { task, name, enabled }),
  trustSkill: (task: string, name: string, digest: string | null) =>
    invoke<void>('vela_trust_skill', { task, name, digest }),
  generateSkill: () => invoke<void>('vela_generate_skill'),
  skillFeedback: (task: string, activation: number, useful: boolean) =>
    invoke<void>('vela_skill_feedback', { task, activation, useful }),
  previewSkillInstall: (task: string, name: string, target: SkillInstallPreview['target']) =>
    invoke<SkillInstallPreview>('vela_preview_skill_install', { task, name, target }),
  installSkill: (task: string, preview: SkillInstallPreview) =>
    invoke<'installed' | 'alreadyInstalled'>('vela_install_skill', { task, preview }),
  addEngine: (name: string, command: string, args: string[]) =>
    invoke<string>('vela_add_engine', { name, command, args }),
  probeEngine: (id: string) => invoke<Engine>('vela_probe_engine', { id }),
  removeEngine: (id: string) => invoke<void>('vela_remove_engine', { id }),
  providers: () => invoke<Provider[]>('vela_providers'),
  saveProvider: (input: ProviderInput) =>
    providerMutation(invoke<Provider>('vela_save_provider', { input })),
  deleteProvider: (id: string) =>
    providerMutation(invoke<void>('vela_delete_provider', { id })),
  setProviderApiKey: (id: string, apiKey: string) =>
    providerMutation(invoke<void>('vela_set_provider_api_key', { id, apiKey })),
  createPresetProvider: (presetId: string, apiKey?: string | null) =>
    providerMutation(
      invoke<Provider>('vela_create_preset_provider', { presetId, apiKey: apiKey ?? null }),
    ),
  testProvider: (id: string) =>
    providerMutation(invoke<ProviderTestResult>('vela_test_provider', { id })),
  defaultModel: () => invoke<ModelSelection | null>('vela_default_model'),
  setDefaultModel: (selection: ModelSelection) =>
    providerMutation(invoke<void>('vela_set_default_model', { selection })),
  taskModel: (task: string) => invoke<ModelSelection | null>('vela_task_model', { task }),
  setTaskModel: (task: string, selection: ModelSelection) =>
    providerMutation(invoke<void>('vela_set_task_model', { task, selection })),
  taskReasoningEffort: (task: string) =>
    invoke<string | null>('vela_task_reasoning_effort', { task }),
  setTaskReasoningEffort: (task: string, effort: string | null) =>
    invoke<void>('vela_set_task_reasoning_effort', { task, effort }),
  syncProviders: () => invoke<void>('vela_sync_providers'),
  addMcpTemplate: (preset: string) => invoke<string>('vela_add_mcp_template', { preset }),
  probeMcp: (id: string) => invoke<McpServer>('vela_probe_mcp', { id }),
  removeMcp: (id: string) => invoke<void>('vela_remove_mcp', { id }),
  policies: () => invoke<Policy[]>('vela_policies'),
  setPolicy: (pattern: string, decision: string, reason: string) =>
    invoke<string>('vela_set_policy', { pattern, decision, reason }),
  removePolicy: (id: string) => invoke<void>('vela_remove_policy', { id }),
  doctor: () => invoke<Record<string, unknown>>('vela_doctor'),
  connectWsl: (distro: string, install: boolean) =>
    invoke<void>('vela_connect_wsl', { distro, install }),
  useLocal: () => invoke<void>('vela_use_local'),
  terminalOpen: (task: string, rows: number, cols: number) =>
    invoke<number>('vela_terminal_open', { task, rows, cols }),
  terminalWrite: (task: string, data: string) =>
    invoke<void>('vela_terminal_write', { task, data }),
  terminalResize: (task: string, rows: number, cols: number) =>
    invoke<void>('vela_terminal_resize', { task, rows, cols }),
  terminalFrame: (task: string) => invoke<unknown>('vela_terminal_frame', { task }),
  terminalSnapshot: (task: string) =>
    invoke<string>('vela_terminal_snapshot', { task }),
  terminalClose: (task: string, reason: string) =>
    invoke<boolean>('vela_terminal_close', { task, reason }),
  mergeQueue: (repo: string) => invoke<MergeQueueSnapshot>('vela_merge_queue', { repo }),
  mergeQueueEnqueue: (task: string) => invoke<void>('vela_merge_queue_enqueue', { task }),
  mergeQueueDequeue: (key: string) => invoke<void>('vela_merge_queue_dequeue', { task: key }),
  mergeQueueRun: (repo: string) => invoke<void>('vela_merge_queue_run', { repo }),
};
