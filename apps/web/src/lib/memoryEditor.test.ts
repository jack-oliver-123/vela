import { describe, expect, it } from 'vitest';
import {
  applyMemoryEnabledLoad,
  applyMemoryLoad,
  applyMemoryLoadFailure,
  applyMemorySaveSuccess,
  beginMemoryLoad,
  canSaveMemory,
  editMemoryText,
  isMemoryDirty,
  rollbackMemoryToggle,
  type MemoryScope,
} from './memoryEditor';

const session: MemoryScope = { taskId: 'task-1', project: false };
const project: MemoryScope = { taskId: 'task-1', project: true };

describe('记忆编辑器作用域隔离', () => {
  it('编辑中后台刷新不覆盖未保存修改，CAS 期望值保持原文', () => {
    const loaded = applyMemoryLoad(beginMemoryLoad(session), session, '原文');
    const editing = editMemoryText(loaded, '未保存的编辑');
    // 后台刷新重新加载到同一作用域的后端内容
    const refreshed = applyMemoryLoad(
      beginMemoryLoad(session, { text: editing.text, expected: editing.expected }),
      session,
      '后端新内容',
    );
    expect(refreshed.text).toBe('未保存的编辑');
    expect(refreshed.expected).toBe('原文');
    expect(isMemoryDirty(refreshed)).toBe(true);
    expect(canSaveMemory(refreshed, session)).toBe(true);
  });

  it('无未保存修改时刷新正常更新文本', () => {
    const loaded = applyMemoryLoad(beginMemoryLoad(session), session, '旧内容');
    const refreshed = applyMemoryLoad(
      beginMemoryLoad(session, { text: loaded.text, expected: loaded.expected }),
      session,
      '新内容',
    );
    expect(refreshed.text).toBe('新内容');
    expect(refreshed.expected).toBe('新内容');
    expect(isMemoryDirty(refreshed)).toBe(false);
  });

  it('切换作用域后立即保存被禁止，旧作用域文本不串写', () => {
    const loaded = applyMemoryLoad(beginMemoryLoad(session), session, '会话记忆');
    const switched = beginMemoryLoad(project);
    expect(switched.text).toBe('');
    expect(canSaveMemory(switched, project)).toBe(false);
    // 旧作用域的迟到加载响应不得落进新作用域
    const late = applyMemoryLoad(switched, session, '会话记忆');
    expect(late).toBe(switched);
    expect(canSaveMemory(loaded, project)).toBe(false);
  });

  it('切回原作用域恢复未保存草稿', () => {
    const editing = editMemoryText(
      applyMemoryLoad(beginMemoryLoad(session), session, '原文'),
      '草稿',
    );
    const back = beginMemoryLoad(session, {
      text: editing.text,
      expected: editing.expected,
    });
    const reloaded = applyMemoryLoad(back, session, '原文');
    expect(reloaded.text).toBe('草稿');
    expect(reloaded.expected).toBe('原文');
  });

  it('加载失败禁用保存，保留草稿供查看', () => {
    const editing = editMemoryText(
      applyMemoryLoad(beginMemoryLoad(session), session, '原文'),
      '草稿',
    );
    const failed = applyMemoryLoadFailure(
      beginMemoryLoad(session, { text: editing.text, expected: editing.expected }),
      session,
    );
    expect(failed.status).toBe('failed');
    expect(failed.text).toBe('草稿');
    expect(canSaveMemory(failed, session)).toBe(false);
    // 迟到的失败响应不影响已切换的作用域
    const switched = beginMemoryLoad(project);
    expect(applyMemoryLoadFailure(switched, session)).toBe(switched);
  });

  it('保存成功只推进保存作用域的期望值，保存期间的编辑保持 dirty', () => {
    const editing = editMemoryText(
      applyMemoryLoad(beginMemoryLoad(session), session, '原文'),
      '第一版',
    );
    const duringSave = editMemoryText(editing, '第一版+继续编辑');
    const saved = applyMemorySaveSuccess(duringSave, session, '第一版');
    expect(saved.expected).toBe('第一版');
    expect(saved.text).toBe('第一版+继续编辑');
    expect(isMemoryDirty(saved)).toBe(true);
    // 保存期间切换作用域：期望值不得写进新作用域
    const switched = applyMemoryLoad(beginMemoryLoad(project), project, '项目记忆');
    expect(applyMemorySaveSuccess(switched, session, '第一版')).toBe(switched);
  });
});

describe('记忆开关乐观更新', () => {
  it('写入失败回滚到原值', () => {
    const optimistic = { taskId: 'task-1', enabled: true, loaded: true };
    expect(rollbackMemoryToggle(optimistic, 'task-1', true, false)).toEqual({
      taskId: 'task-1',
      enabled: false,
      loaded: true,
    });
  });

  it('期间已切换任务或再次切换时不回滚', () => {
    const otherTask = { taskId: 'task-2', enabled: true, loaded: true };
    expect(rollbackMemoryToggle(otherTask, 'task-1', true, false)).toBe(otherTask);
    const toggledAgain = { taskId: 'task-1', enabled: false, loaded: true };
    expect(rollbackMemoryToggle(toggledAgain, 'task-1', true, false)).toBe(toggledAgain);
  });

  it('迟到的开关加载响应不覆盖已切换任务', () => {
    const current = { taskId: 'task-2', enabled: false, loaded: true };
    expect(applyMemoryEnabledLoad(current, 'task-1', true)).toBe(current);
    expect(applyMemoryEnabledLoad(null, 'task-1', true)).toEqual({
      taskId: 'task-1',
      enabled: true,
      loaded: true,
    });
  });
});
