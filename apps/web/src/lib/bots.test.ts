import { describe, expect, it } from 'vitest';
import {
  botMentionCandidates,
  botMentionQuery,
  botRepoTasks,
  botSidebarStatus,
  isComposingKey,
  stripBotMentionQuery,
  validateBotName,
} from './bots';
import type { Bot, BotTask, Task } from './types';

function bot(id: string, name: string, enabled = true): Bot {
  return { id, name, role: '', model: null, permission: 'ask', enabled, created_at: 0, updated_at: 0 };
}

describe('Bot 名称校验', () => {
  const existing = [bot('b1', '代码搭档'), bot('b2', '笔记整理'), bot('b3', 'Matcha')];

  it('拒绝空名称、超长名称与重名（忽略大小写和首尾空白）', () => {
    expect(validateBotName('   ', existing)).toBe('请填写 Bot 名称。');
    expect(validateBotName('x'.repeat(41), existing)).toBe('Bot 名称不能超过 40 个字符。');
    expect(validateBotName('  代码搭档  ', existing)).toBe('已有同名 Bot，请换一个名称。');
    expect(validateBotName('matcha', existing)).toBe('已有同名 Bot，请换一个名称。');
  });

  it('编辑同名 Bot 自身允许保留名称，新名称通过校验', () => {
    expect(validateBotName('代码搭档', existing, 'b1')).toBeNull();
    expect(validateBotName('笔记整理', existing, 'b1')).not.toBeNull();
    expect(validateBotName('审查员', existing)).toBeNull();
  });
});

describe('@ 显式选择', () => {
  const bots = [bot('b1', '代码搭档'), bot('b2', '笔记整理'), bot('b3', '已暂停', false)];

  it('只在空格或行首后的尾随 @ 产生查询，邮箱与普通文本不误派', () => {
    expect(botMentionQuery('请 @代码')).toEqual({ query: '代码', start: 2 });
    expect(botMentionQuery('@', 1)).toEqual({ query: '', start: 0 });
    expect(botMentionQuery('联系 a@b.com 看看')).toBeNull();
    expect(botMentionQuery('普通文本 @代码 后续内容', 5)).toBeNull();
    expect(botMentionQuery('普通文本 @代码 后续内容', 6)).toEqual({ query: '', start: 5 });
    expect(botMentionQuery('@代码 后续内容', 4)).toBeNull();
    expect(botMentionQuery('请 @代码搭档', 2)).toBeNull();
  });

  it('仅返回启用且未选中的匹配候选', () => {
    expect(botMentionCandidates(bots, '代码').map((entry) => entry.id)).toEqual(['b1']);
    expect(botMentionCandidates(bots, '', ['b1']).map((entry) => entry.id)).toEqual(['b2']);
    expect(botMentionCandidates(bots, '暂停')).toEqual([]);
  });

  it('选中候选时只移除尾随 @ 片段，不改动正文', () => {
    expect(stripBotMentionQuery('请 @代码搭')).toBe('请 ');
    expect(stripBotMentionQuery('联系 a@b.com')).toBe('联系 a@b.com');
  });
});

describe('中文 IME 组合期间不抢键', () => {
  it('组合态、isComposing 与 keyCode 229 一律拦截', () => {
    expect(isComposingKey({ isComposing: true, keyCode: 229 }, false)).toBe(true);
    expect(isComposingKey({ isComposing: false, keyCode: 229 }, false)).toBe(true);
    expect(isComposingKey({ isComposing: false, keyCode: 13 }, true)).toBe(true);
    expect(isComposingKey({ isComposing: false, keyCode: 13 }, false)).toBe(false);
  });
});

describe('侧栏 Bot 状态与未读', () => {
  const links: BotTask[] = [
    { bot_id: 'b1', task_id: 't1', repo_id: 'repo-a' },
    { bot_id: 'b1', task_id: 't2', repo_id: 'repo-b' },
  ];
  const tasks: Task[] = [
    { id: 't1', repo: 'repo-a', title: '私聊', state: 'NEEDS_YOU', path: '', branch: '', base: '', slot: null, ports: {}, managed: false, engine: 'vela-builtin', updated: 1, accepting_prompts: false, terminal_open: false },
    { id: 't2', repo: 'repo-b', title: '别的仓库', state: 'WORKING', path: '', branch: '', base: '', slot: null, ports: {}, managed: false, engine: 'vela-builtin', updated: 1, accepting_prompts: false, terminal_open: false },
  ];

  it('按 bot × repo 隔离关联任务与未读', () => {
    expect(botRepoTasks('b1', 'repo-a', links, tasks).map((t) => t.id)).toEqual(['t1']);
    expect(botSidebarStatus(botRepoTasks('b1', 'repo-a', links, tasks))).toEqual({ running: true, unread: 1 });
    expect(botSidebarStatus(botRepoTasks('b1', 'repo-b', links, tasks))).toEqual({ running: true, unread: 0 });
  });
});
