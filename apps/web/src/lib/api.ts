import type {
  AgentDiagnostics,
  Checkpoint,
  CreateRepositoryRequest,
  CreateTaskRequest,
  DiffResponse,
  HealthResponse,
  JsonValue,
  PermissionChoice,
  PromptRequest,
  Repository,
  RepositoryConfigPreview,
  Task,
  TypedNormalizedEvent,
  WorkspaceDiscovery,
} from '@vela/protocol';
import { authHeaders, authToken, renewRejectedToken } from './auth';

async function request<T>(path: string, init?: RequestInit, retryAuth = true): Promise<T> {
  const supplied = authToken();
  const response = await fetch(path, {
    ...init,
    mode: 'same-origin',
    redirect: 'error',
    headers: {
      ...(init?.body === undefined ? {} : { 'Content-Type': 'application/json' }),
      ...authHeaders(),
      ...(init?.headers ?? {}),
    },
  });
  if (response.status === 401 && supplied && retryAuth) {
    await renewRejectedToken(supplied);
    return request<T>(path, init, false);
  }
  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    try {
      const body = await response.json() as { error?: { message?: string } };
      message = body.error?.message || message;
    } catch {
      // Keep the HTTP status when the body is not JSON.
    }
    throw new Error(message);
  }
  if (response.status === 204) return undefined as T;
  return response.json() as Promise<T>;
}

export const api = {
  health: () => request<HealthResponse>('/api/v1/health'),
  repos: () => request<Repository[]>('/api/v1/repos'),
  agent: () => request<AgentDiagnostics>('/api/v1/agent'),
  config: (id: string) => request<RepositoryConfigPreview>(`/api/v1/repos/${id}/config`),
  worktrees: (id: string) => request<WorkspaceDiscovery[]>(`/api/v1/repos/${id}/worktrees`),
  addRepo: (input: CreateRepositoryRequest) =>
    request<RepositoryConfigPreview>(
      '/api/v1/repos',
      { method: 'POST', body: JSON.stringify(input) },
    ),
  trustRepo: (id: string, configHash: string) =>
    request<Repository>(`/api/v1/repos/${id}/trust`, {
      method: 'POST',
      body: JSON.stringify({ configHash }),
    }),
  tasks: () => request<Task[]>('/api/v1/tasks'),
  createTask: (input: CreateTaskRequest) =>
    request<Task>('/api/v1/tasks', {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  findFiles: (taskId: string, query: string) => request<string[]>(`/api/v1/tasks/${taskId}/files?q=${encodeURIComponent(query)}`),
  prompt: (taskId: string, prompt: string | PromptRequest) =>
    request<Task>(`/api/v1/tasks/${taskId}/prompt`, {
      method: 'POST',
      body: JSON.stringify(typeof prompt === 'string' ? { prompt } : prompt),
    }),
  cancel: (taskId: string) =>
    request<Task>(`/api/v1/tasks/${taskId}/cancel`, { method: 'POST' }),
  markRead: (taskId: string) => request<Task>(`/api/v1/tasks/${taskId}/read`, { method: 'POST' }),
  remove: (taskId: string) =>
    request<void>(`/api/v1/tasks/${taskId}`, { method: 'DELETE' }),
  diff: (taskId: string) => request<DiffResponse>(`/api/v1/tasks/${taskId}/diff`),
  diffList: (taskId: string) => request<DiffResponse>(`/api/v1/tasks/${taskId}/diff?metadata=true`),
  diffFile: (taskId: string, path: string) =>
    request<DiffResponse>(`/api/v1/tasks/${taskId}/diff?path=${encodeURIComponent(path)}`),
  checkpoints: (taskId: string) =>
    request<Checkpoint[]>(`/api/v1/tasks/${taskId}/checkpoints`),
  rollback: (taskId: string, checkpointId: string) =>
    request<Task>(`/api/v1/tasks/${taskId}/rollback`, {
      method: 'POST',
      body: JSON.stringify({ checkpointId }),
    }),
  verify: (taskId: string, tier: 'fast' | 'full') =>
    request<Task>(`/api/v1/tasks/${taskId}/verify`, {
      method: 'POST',
      body: JSON.stringify({ tier }),
    }),
  commit: (taskId: string, message?: string) =>
    request<{ commit: string }>(`/api/v1/tasks/${taskId}/git/commit`, {
      method: 'POST',
      body: JSON.stringify({ message }),
    }),
  openIde: (taskId: string, ide: 'idea' | 'code') =>
    request<void>(`/api/v1/tasks/${taskId}/ide`, {
      method: 'POST',
      body: JSON.stringify({ ide }),
    }),
  decide: (reqId: string, decision: PermissionChoice, note?: string) =>
    request<void>(`/api/v1/permissions/${reqId}/decide`, {
      method: 'POST',
      body: JSON.stringify({ decision, note }),
    }),
  respond: (reqId: string, answers: JsonValue) =>
    request<void>(`/api/v1/elicitations/${reqId}/respond`, { method: 'POST', body: JSON.stringify({ answers }) }),
  events: (taskId: string, afterSeq: number) =>
    request<TypedNormalizedEvent[]>(
      `/api/v1/tasks/${taskId}/events?after_seq=${afterSeq}`,
    ),
};
