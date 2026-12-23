import type { MemoryStatus } from './types';

interface MemoryNotice {
  error: boolean;
  text: string;
}

export interface MemoryScopeState {
  status: MemoryStatus | null;
  statusLoading: boolean;
  enabled: boolean | null;
  toggling: boolean;
  text: string;
  expected: string;
  loaded: boolean;
  oversized: boolean;
  loading: boolean;
  reloading: boolean;
  saving: boolean;
  conflict: boolean;
  notice: MemoryNotice | null;
}

export const MEMORY_LIMIT_BYTES = 16 * 1024;

export function scopeKey(envHome: string, envEnvironment: string, taskId: string, project: boolean) {
  return JSON.stringify([envHome, envEnvironment, taskId, project]);
}

export function utf8Bytes(text: string) {
  return new TextEncoder().encode(text).length;
}

// Async completions must update the original scope, even after the user switches.
export function updateMemoryScope(
  scopes: Record<string, MemoryScopeState>,
  key: string,
  update: (scope: MemoryScopeState) => MemoryScopeState,
) {
  const existing = scopes[key];
  return existing ? { ...scopes, [key]: update(existing) } : scopes;
}

export function memoryRefresh(scope: MemoryScopeState) {
  if (scope.loading || scope.reloading) return null;
  // A background refresh must preserve both the draft and its CAS baseline.
  if (scope.conflict || scope.text !== scope.expected || scope.oversized) return 'status';
  return 'full';
}

export function canSaveMemory(scope: MemoryScopeState) {
  return scope.loaded && scope.enabled === true && !scope.oversized && !scope.conflict
    && !scope.loading && !scope.reloading && !scope.saving && !scope.toggling
    && !scope.statusLoading && utf8Bytes(scope.text) <= MEMORY_LIMIT_BYTES;
}
