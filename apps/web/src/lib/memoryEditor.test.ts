import { expect, it } from 'vitest';
import {
  canSaveMemory, MEMORY_LIMIT_BYTES, memoryRefresh, scopeKey, updateMemoryScope,
  type MemoryScopeState,
} from './memoryEditor';

const ready: MemoryScopeState = {
  status: null, statusLoading: false, enabled: true, toggling: false,
  text: '原文', expected: '原文', loaded: true, oversized: false,
  loading: false, reloading: false, saving: false, conflict: false, notice: null,
};

it('isolates drafts by home, environment, task and memory layer', () => {
  const personal = scopeKey('home', 'local', 'a', false);
  const project = scopeKey('home', 'local', 'a', true);
  const keys = [
    personal, project, scopeKey('home', 'local', 'b', false),
    scopeKey('home', 'wsl', 'a', false), scopeKey('other', 'local', 'a', false),
  ];
  expect(new Set(keys).size).toBe(keys.length);
  const scopes = { [personal]: { ...ready, text: '继续编辑' }, [project]: ready };
  const saved = updateMemoryScope(scopes, personal, scope => ({ ...scope, expected: '已保存' }));
  expect(saved[personal]).toMatchObject({ text: '继续编辑', expected: '已保存' });
  expect(saved[project]).toBe(ready);
  expect(updateMemoryScope(saved, 'missing', () => ready)).toBe(saved);
});

it('refreshes only metadata while preserving drafts, conflicts and oversized files', () => {
  expect(memoryRefresh(ready)).toBe('full');
  expect(memoryRefresh({ ...ready, loaded: false })).toBe('full');
  expect(memoryRefresh({ ...ready, text: '草稿' })).toBe('status');
  expect(memoryRefresh({ ...ready, conflict: true })).toBe('status');
  expect(memoryRefresh({ ...ready, oversized: true })).toBe('status');
  expect(memoryRefresh({ ...ready, reloading: true, text: '草稿' })).toBeNull();
});

it('allows saving only a loaded, enabled, idle and conflict-free draft within the UTF-8 limit', () => {
  expect(canSaveMemory(ready)).toBe(true);
  for (const patch of [
    { enabled: null }, { enabled: false }, { loaded: false }, { conflict: true },
    { statusLoading: true }, { loading: true }, { reloading: true }, { saving: true },
    { toggling: true }, { oversized: true },
  ]) expect(canSaveMemory({ ...ready, ...patch })).toBe(false);
  const text = 'a'.repeat(MEMORY_LIMIT_BYTES - 3) + '中';
  expect(canSaveMemory({ ...ready, text })).toBe(true);
  expect(canSaveMemory({ ...ready, text: text + 'a' })).toBe(false);
});
