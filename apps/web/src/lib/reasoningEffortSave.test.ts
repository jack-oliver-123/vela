import { describe, expect, it } from 'vitest';
import {
  failEffortSave,
  isCurrentEffortSave,
  startEffortSave,
  type EffortSaveRequest,
} from './reasoningEffortSave';

describe('思考强度保存', () => {
  const request: EffortSaveRequest = { seq: 2, taskId: 't1', previousEffort: 'low' };

  it('乐观更新新值并清除旧错误，失败后回滚且给出可见错误', () => {
    expect(startEffortSave('high')).toEqual({ effort: 'high', error: '' });
    expect(failEffortSave(request)).toEqual({ effort: 'low', error: '思考强度未保存' });
  });

  it('只有当前任务的最新保存响应才允许回滚与报错', () => {
    expect(isCurrentEffortSave(request, { seq: 2, taskId: 't1' })).toBe(true);
    // 快速连改：旧 Promise 迟到，不得覆盖新值。
    expect(isCurrentEffortSave(request, { seq: 3, taskId: 't1' })).toBe(false);
    // 保存期间切换任务：旧任务响应不得污染新任务。
    expect(isCurrentEffortSave(request, { seq: 2, taskId: 't2' })).toBe(false);
    expect(isCurrentEffortSave(request, { seq: 2, taskId: undefined })).toBe(false);
  });
});
