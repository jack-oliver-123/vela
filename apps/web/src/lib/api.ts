import type {
  Checkpoint,
  CreateRepositoryRequest,
  CreateTaskRequest,
  DiffResponse,
  HealthResponse,
  PermissionChoice,
  Repository,
  Task,
  TypedNormalizedEvent,
} from '@vela/protocol';
import { authHeaders } from './auth';

async function request<T>(path: string, init?: RequestInit): Promise<T> {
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
  addRepo: (input: CreateRepositoryRequest) =>
    request<{ repoId: string; needsTrust: boolean; configHash: string; configPaths: string[] }>(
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
  prompt: (taskId: string, prompt: string) =>
    request<Task>(`/api/v1/tasks/${taskId}/prompt`, {
      method: 'POST',
      body: JSON.stringify({ prompt }),
    }),
  cancel: (taskId: string) =>
    request<Task>(`/api/v1/tasks/${taskId}/cancel`, { method: 'POST' }),
  remove: (taskId: string) =>
    request<void>(`/api/v1/tasks/${taskId}`, { method: 'DELETE' }),
  diff: (taskId: string) => request<DiffResponse>(`/api/v1/tasks/${taskId}/diff`),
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
  events: (taskId: string, afterSeq: number) =>
    request<TypedNormalizedEvent[]>(
      `/api/v1/tasks/${taskId}/events?after_seq=${afterSeq}`,
    ),
};
