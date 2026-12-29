import { invoke } from '@tauri-apps/api/core';
import type {
  Approval,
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
  Policy,
  Repository,
  SkillInstallPreview,
  SkillPreview,
  SkillStatus,
  Snapshot,
  Task,
} from './types';

export const api = {
  // 刷新只走单次快照：环境与全部列表同代，切换瞬间不会拼出跨环境数据。
  snapshot: () => invoke<Snapshot>('vela_snapshot'),
  engines: () => invoke<Engine[]>('vela_engines'),
  revision: () => invoke<number>('vela_revision'),
  register: (path: string) => invoke<string>('vela_register', { path }),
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
  mergeQueueDequeue: (task: string) => invoke<void>('vela_merge_queue_dequeue', { task }),
  mergeQueueRun: (repo: string) => invoke<void>('vela_merge_queue_run', { repo }),
};
