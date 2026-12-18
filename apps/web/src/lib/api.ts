import { invoke } from '@tauri-apps/api/core';
import type {
  CommitPreview,
  Engine,
  EnvironmentInfo,
  Event,
  EvidenceEntry,
  McpServer,
  McpTemplate,
  Policy,
  Repository,
  Task,
} from './types';

export const api = {
  workspaceSnapshot: () => invoke<{
    environment: EnvironmentInfo; repositories: Repository[]; tasks: Task[];
    engines: Engine[]; mcpServers: McpServer[]; mcpTemplates: McpTemplate[];
  }>('vela_workspace_snapshot'),
  environment: () => invoke<EnvironmentInfo>('vela_environment'),
  repositories: () => invoke<Repository[]>('vela_repositories'),
  tasks: () => invoke<Task[]>('vela_tasks'),
  engines: () => invoke<Engine[]>('vela_engines'),
  mcpServers: () => invoke<McpServer[]>('vela_mcp_servers'),
  mcpTemplates: () => invoke<McpTemplate[]>('vela_mcp_templates'),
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
  decide: (request: string, choice: string) =>
    invoke<void>('vela_decide', { request, choice }),
  events: (task: string, cursor: number) => invoke<Event[]>('vela_events', { task, cursor }),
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
  memory: (task: string, project: boolean) =>
    invoke<string>('vela_memory', { task, project }),
  memoryEnabled: (task: string) => invoke<boolean>('vela_memory_enabled', { task }),
  setMemory: (task: string, enabled: boolean) =>
    invoke<void>('vela_set_memory', { task, enabled }),
  saveMemory: (task: string, project: boolean, expected: string, content: string) =>
    invoke<void>('vela_save_memory', { task, project, expected, content }),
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
  terminalFrame: (task: string) => invoke<unknown>('vela_terminal_frame', { task }),
  terminalSnapshot: (task: string) =>
    invoke<string>('vela_terminal_snapshot', { task }),
  terminalClose: (task: string, reason: string) =>
    invoke<boolean>('vela_terminal_close', { task, reason }),
};
