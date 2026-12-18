import { describe, expect, it } from 'vitest';
import { buildTaskPlanPrompt } from './taskPlan';

describe('本地任务计划', () => {
  it('没有目标、步骤和验收约束时不可应用', () => {
    expect(buildTaskPlanPrompt({ goal: ' ', steps: '构建', acceptance: '' })).toBeNull();
    expect(buildTaskPlanPrompt({ goal: '交付', steps: '\r\n ', acceptance: ' ' })).toBeNull();
  });

  it('生成稳定且完整的 Agent 消息，首行仍是任务目标', () => {
    expect(buildTaskPlanPrompt({
      goal: ' 修复导出 ',
      steps: ' 检查错误\r\n\r\n运行测试 ',
      acceptance: 'CSV 可下载\n测试通过',
    })).toBe('修复导出\n\n执行步骤：\n1. 检查错误\n2. 运行测试\n\n验收条件：\n- CSV 可下载\n- 测试通过');
  });

  it('允许只指定验收条件，不插入不存在的步骤或隐形指令', () => {
    expect(buildTaskPlanPrompt({ goal: '整理目录', steps: '', acceptance: '产物可打开' }))
      .toBe('整理目录\n\n验收条件：\n- 产物可打开');
  });
});
