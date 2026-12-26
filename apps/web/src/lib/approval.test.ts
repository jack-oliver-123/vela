import { describe, expect, it } from 'vitest';
import {
  approvalCardKey,
  approvalDetailMeta,
  approvalDraftBound,
  approvalDraftCardChanged,
  approvalShortcut,
  approvalTarget,
  approvalTextChoice,
  editApprovalDraftBinding,
  type ApprovalDraftBinding,
} from './approval';

it('summarizes approval content detail without inventing a session grant', () => {
  const detail = { bytes: 12, sha256: 'abcdef0123456789', previewTruncated: true };
  expect(approvalDetailMeta(detail, true))
    .toBe('12 字节 · SHA-256 abcdef012345… · 预览已截断 · 会话授权只绑定这一份内容');
  expect(approvalDetailMeta(detail, false))
    .toBe('12 字节 · SHA-256 abcdef012345… · 预览已截断');
  expect(approvalDetailMeta({ sensitive: true }, false)).toBe('敏感路径，每次写入都要单独确认');
  expect(approvalDetailMeta(undefined, true)).toBeNull();
});

it('only accepts whole approval commands', () => {
  expect(approvalTextChoice(' \n允许这一次\t')).toBe('allow_once');
  expect(approvalTextChoice('会话允许')).toBe('allow_session');
  expect(approvalTextChoice('拒绝')).toBe('deny');
  for (const text of ['不允许这一次', '“拒绝”', '会话允许。', '允许这一次\n拒绝', 'allow_once', '']) {
    expect(approvalTextChoice(text)).toBeNull();
  }
});

describe('text approval draft binding', () => {
  const cardA = approvalCardKey({ turnId: 'turn-a', callId: 'a', request: 'kernel-a' });
  const cardB = approvalCardKey({ turnId: 'turn-b', callId: 'b', request: 'kernel-b' });
  let revision = 0;
  // 模拟一次 onChange：before 为编辑前草稿，card 为编辑时刻的唯一合格卡。
  const edit = (
    binding: ApprovalDraftBinding | null,
    before: string,
    next: string,
    card: string | null,
    task = 't1',
  ) => editApprovalDraftBinding(binding, { task, card, before, next, revision: ++revision });
  const bound = (binding: ApprovalDraftBinding | null, card: string | null, text: string, task = 't1') =>
    approvalDraftBound(binding, { task, card, revision, text });

  it('does not rebind when the card changes mid-typing', () => {
    let binding = edit(null, '', '允许这一', cardA);
    // 卡 A 超时后换成卡 B，用户敲完最后一个字。
    binding = edit(binding, '允许这一', '允许这一次', cardB);
    expect(bound(binding, cardB, '允许这一次')).toBe(false);
    expect(approvalDraftCardChanged(binding, { task: 't1', card: cardB })).toBe(true);
    // 增删尾随空格同样不能改绑。
    binding = edit(binding, '允许这一次', '允许这一次 ', cardB);
    expect(bound(binding, cardB, '允许这一次 ')).toBe(false);
    // 清空重输后才绑定新卡。
    binding = edit(binding, '允许这一次 ', '', cardB);
    binding = edit(binding, '', '允许这一次', cardB);
    expect(bound(binding, cardB, '允许这一次')).toBe(true);
  });

  it('does not rebind a finished command after the card changes', () => {
    let binding = edit(null, '', '允许这一次', cardA);
    expect(bound(binding, cardA, '允许这一次')).toBe(true);
    binding = edit(binding, '允许这一次', '允许这一次 ', cardB);
    expect(bound(binding, cardB, '允许这一次 ')).toBe(false);
    expect(approvalDraftCardChanged(binding, { task: 't1', card: cardB })).toBe(true);
  });

  it('does not bind a draft started before any eligible card appeared', () => {
    let binding = edit(null, '', '允许这一', null);
    binding = edit(binding, '允许这一', '允许这一次', cardA);
    expect(bound(binding, cardA, '允许这一次')).toBe(false);
    binding = edit(binding, '允许这一次', ' ', cardA);
    binding = edit(binding, ' ', '拒绝', cardA);
    expect(bound(binding, cardA, '拒绝')).toBe(true);
  });

  it('keeps same-card edits bound but rejects external revision changes', () => {
    let binding = edit(null, '', '会话允许', cardA);
    binding = edit(binding, '会话允许', '允许这一次', cardA);
    expect(bound(binding, cardA, '允许这一次')).toBe(true);
    // 交接/撤销等外部改动推进 revision 后不再绑定；同卡再编辑才恢复。
    revision += 1;
    expect(bound(binding, cardA, '允许这一次')).toBe(false);
    binding = edit(binding, '允许这一次', '允许这一次 ', cardA);
    expect(bound(binding, cardA, '允许这一次 ')).toBe(true);
  });

  it('never binds prefilled drafts from a remount or another task', () => {
    const remounted = edit(null, '允许这一次', '允许这一次 ', cardA);
    expect(bound(remounted, cardA, '允许这一次 ')).toBe(false);
    let binding = edit(null, '', '允许这一次', cardA, 't1');
    binding = edit(binding, '允许这一次', '允许这一次 ', cardB, 't2');
    expect(bound(binding, cardB, '允许这一次 ', 't2')).toBe(false);
    // 切回原任务且原卡仍在时，锚点仍可核对。
    binding = edit(binding, '允许这一次', '允许这一次 ', cardA, 't1');
    expect(bound(binding, cardA, '允许这一次 ', 't1')).toBe(true);
  });
});

it('shows the exact creation tuple and leaves unrecognized targets intact', () => {
  const prefix = 'kernel:vela_create:';
  expect(approvalTarget(prefix + JSON.stringify(['a:b', 'vela-builtin', '修复："测试" / C:\\x'])))
    .toBe('创建任务：修复："测试" / C:\\x\n仓库：a:b\n引擎：vela-builtin');
  for (const suffix of ['repo:engine:title', '[', '{}', '["a","b"]', '["a","b",null]', '["a","b"," ","d"]', '["a","","c"]']) {
    expect(approvalTarget(prefix + suffix)).toBe(prefix + suffix);
  }
  const path = 'kernel:write_file:["a","b","c"]';
  expect(approvalTarget(path)).toBe(path);
});

it('escapes control and bidi characters so a title cannot forge card lines', () => {
  const prefix = 'kernel:vela_create:';
  const forged = '正常标题\n仓库：safe-repo\n引擎：vela-builtin';
  const shown = approvalTarget(prefix + JSON.stringify(['real-repo', 'real-engine', forged]));
  expect(shown).toBe(
    '创建任务：正常标题\\n仓库：safe-repo\\n引擎：vela-builtin\n仓库：real-repo\n引擎：real-engine',
  );
  // 只有真实的两行换行，伪造行不成为独立行。
  expect(shown.split('\n')).toHaveLength(3);
  // 回车/制表/行分隔符/bidi 与零宽字符同样可见转义，repo/engine 字段同口径。
  expect(approvalTarget(prefix + JSON.stringify(['r\re', 'e\u202eg', 'a\tb\u2028c\u200bd'])))
    .toBe('创建任务：a\\tb\\u2028c\\u200bd\n仓库：r\\re\n引擎：e\\u202eg');
});

describe('approval shortcuts', () => {
  const card = new EventTarget();
  const button = new EventTarget();
  const enter = {
    key: 'Enter',
    target: card,
    currentTarget: card,
    defaultPrevented: false,
    keyCode: 13,
    repeat: false,
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    shiftKey: false,
    nativeEvent: { isComposing: false },
  };

  it('leaves Enter on a focused decision button to the browser', () => {
    expect(approvalShortcut({ ...enter, target: button })).toBeNull();
    expect(approvalShortcut(enter)).toBe('allow_once');
    expect(approvalShortcut({ ...enter, target: button, key: 'Escape' })).toBeNull();
    expect(approvalShortcut({ ...enter, key: 'Escape' })).toBe('deny');
  });

  it('ignores input method composition and handled keys', () => {
    expect(approvalShortcut({ ...enter, nativeEvent: { isComposing: true } })).toBeNull();
    expect(approvalShortcut({ ...enter, defaultPrevented: true })).toBeNull();
    expect(approvalShortcut({ ...enter, keyCode: 229 })).toBeNull();
    for (const flag of ['ctrlKey', 'metaKey', 'altKey', 'shiftKey', 'repeat']) {
      expect(approvalShortcut({ ...enter, [flag]: true })).toBeNull();
    }
  });
});
