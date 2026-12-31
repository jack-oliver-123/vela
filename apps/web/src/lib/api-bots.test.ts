import { describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { api } from './api';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

const mocked = vi.mocked(invoke);
const call = () => mocked.mock.calls[mocked.mock.calls.length - 1];

describe('Bot IPC 参数映射', () => {
  it('命令名与 camelCase 参数完全符合契约', async () => {
    mocked.mockResolvedValue([]);
    await api.bots();
    expect(call()).toEqual(['vela_bots']);
    await api.botTasks();
    expect(call()).toEqual(['vela_bot_tasks']);

    await api.botCreate('代码搭档', '角色', 'Claude Sonnet 4.6', 'ask');
    expect(call()).toEqual(['vela_bot_create', {
      name: '代码搭档', role: '角色', model: 'Claude Sonnet 4.6', permission: 'ask',
    }]);

    await api.botUpdate('b1', '代码搭档', '角色', null, 'discuss', false);
    expect(call()).toEqual(['vela_bot_update', {
      id: 'b1', name: '代码搭档', role: '角色', model: null, permission: 'discuss', enabled: false,
    }]);

    await api.botDelete('b1');
    expect(call()).toEqual(['vela_bot_delete', { id: 'b1' }]);

    mocked.mockResolvedValue('t1');
    expect(await api.botChat('b1', 'repo-a')).toBe('t1');
    expect(call()).toEqual(['vela_bot_chat', { botId: 'b1', repo: 'repo-a' }]);
  });

  it('记忆命令按 botId + repo 映射', async () => {
    mocked.mockResolvedValue({ location: '', bytes: 0, entries: 0, warning: false, oversized: false });
    await api.botMemoryStatus('b1', 'repo-a');
    expect(call()).toEqual(['vela_bot_memory_status', { botId: 'b1', repo: 'repo-a' }]);

    mocked.mockResolvedValue('记忆内容');
    await api.botMemory('b1', 'repo-a');
    expect(call()).toEqual(['vela_bot_memory', { botId: 'b1', repo: 'repo-a' }]);

    mocked.mockResolvedValue(undefined);
    await api.botSaveMemory('b1', 'repo-a', '旧内容', '新内容');
    expect(call()).toEqual(['vela_bot_save_memory', {
      botId: 'b1', repo: 'repo-a', expected: '旧内容', content: '新内容',
    }]);
  });
});
