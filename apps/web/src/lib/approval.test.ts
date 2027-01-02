import { describe, expect, it } from 'vitest';
import {
  approvalAllowBlocked,
  approvalCardKey,
  approvalDetailMeta,
  approvalDraftBound,
  approvalDraftCardChanged,
  approvalPreviewState,
  approvalPreviewText,
  approvalShortcut,
  approvalTarget,
  approvalTextChoice,
  editApprovalDraftBinding,
  textApprovalDecision,
  type ApprovalDraftBinding,
} from './approval';
import type { Approval } from './types';

it('summarizes approval content detail without inventing a session grant', () => {
  const detail = { bytes: 12, sha256: 'abcdef0123456789', previewTruncated: true };
  expect(approvalDetailMeta(detail, true))
    .toBe('12 字节 · SHA-256 abcdef012345… · 预览已截断，尾部无法核对，不能允许 · 会话授权只绑定这一份内容');
  expect(approvalDetailMeta(detail, false))
    .toBe('12 字节 · SHA-256 abcdef012345… · 预览已截断，尾部无法核对，不能允许');
  expect(approvalDetailMeta({ sensitive: true }, false)).toBe('敏感路径，每次都要单独确认');
  expect(approvalDetailMeta(undefined, true)).toBeNull();
});

describe('approval preview gating (issue #227)', () => {
  const withDetail = {
    task: 't1', request: 'req-1', detail: { kind: 'write_file', bytes: 3, sha256: 'abc' },
  };
  const preview = { task: 't1', request: 'req-1', sha256: 'abc', preview: '内容' };

  it('blocks allow while the preview is loading, failed, or mismatched', () => {
    expect(approvalPreviewState(withDetail, null, 'loading')).toBe('loading');
    expect(approvalPreviewState(withDetail, null, 'failed')).toBe('unavailable');
    // 取回了但不是这张卡的预览（多卡时非当前 pending）同样不可盲批。
    expect(approvalPreviewState(
      withDetail, { task: 't1', request: 'req-2', sha256: 'abc', preview: 'x' }, 'settled',
    )).toBe('unavailable');
    // request id 复用：同 id 但任务或内容哈希不同的旧预览不算就绪（issue #412）。
    expect(approvalPreviewState(
      withDetail, { ...preview, task: 't2' }, 'settled',
    )).toBe('unavailable');
    expect(approvalPreviewState(
      withDetail, { ...preview, sha256: 'def' }, 'settled',
    )).toBe('unavailable');
    expect(approvalPreviewState(withDetail, null, 'settled')).toBe('unavailable');
    expect(approvalAllowBlocked('loading')).toBe(true);
    expect(approvalAllowBlocked('unavailable')).toBe(true);
  });

  it('allows only after the matching preview settled, not during a refetch', () => {
    expect(approvalPreviewState(withDetail, preview, 'settled')).toBe('ready');
    // refetch 期间旧预览不放行：同 id 新卡可能已换内容（issue #412）。
    expect(approvalPreviewState(withDetail, preview, 'loading')).toBe('loading');
    expect(approvalAllowBlocked('loading')).toBe(true);
    expect(approvalAllowBlocked('ready')).toBe(false);
  });

  it('does not gate approvals without a content preview by design', () => {
    expect(approvalPreviewState({ task: 't1', request: 'req-1' }, null, 'loading')).toBe('not-needed');
    // 受保护文件 read：预览故意不上卡，只以路径+哈希审批。
    const sensitiveRead = { task: 't1', request: 'req-1', detail: { kind: 'acp_read', sensitive: true } };
    expect(approvalPreviewState(sensitiveRead, null, 'failed')).toBe('not-needed');
    // 普通 read 与敏感 edit 仍须等预览。
    expect(approvalPreviewState(
      { task: 't1', request: 'req-1', detail: { kind: 'acp_read', sensitive: false } }, null, 'loading',
    )).toBe('loading');
    expect(approvalPreviewState(
      { task: 't1', request: 'req-1', detail: { kind: 'acp_edit', sensitive: true } }, null, 'failed',
    )).toBe('unavailable');
    expect(approvalAllowBlocked('not-needed')).toBe(false);
  });

  it('blocks allow for approvals without a verifiable preview, sensitive or not (issues #410, #504)', () => {
    for (const kind of ['acp_edit', 'acp_read']) {
      for (const sensitive of [true, false]) {
        const card = {
          task: 't1', request: 'req-1',
          detail: { kind, sensitive, previewUnavailable: true, sha256: 'abc' },
        };
        expect(approvalPreviewState(card, null, 'settled')).toBe('unavailable');
        expect(approvalPreviewState(card, preview, 'settled')).toBe('unavailable');
      }
    }
    expect(approvalDetailMeta(
      { sensitive: true, previewUnavailable: true }, false,
    )).toBe('没有可核对的内容预览，不能允许 · 敏感路径，每次都要单独确认');
  });

  it('blocks allow for unknown semantics even with a preview (issue #411)', () => {
    for (const kind of ['acp_edit', 'acp_read']) {
      const card = {
        task: 't1', request: 'req-1',
        detail: { kind, sensitive: false, unknownSemantics: true, sha256: 'abc' },
      };
      // 有预览、预览已到达也不行：未知字段可能改变实际范围。
      expect(approvalPreviewState(card, preview, 'settled')).toBe('unavailable');
      expect(approvalAllowBlocked(approvalPreviewState(card, preview, 'settled'))).toBe(true);
    }
    expect(approvalDetailMeta({ unknownSemantics: true }, false))
      .toBe('含无法核对的未知字段，不能允许');
  });

  it('blocks allow when the preview is truncated, tail unseen (issue #413)', () => {
    // 超长 ACP 多 section：前段良性填满预览、尾段落在截断区外，
    // 预览已到达也不行，allow_once/会话授权都是盲批。
    for (const kind of ['acp_edit', 'acp_read', 'write_file']) {
      const card = {
        task: 't1', request: 'req-1',
        detail: { kind, sensitive: false, previewTruncated: true, sha256: 'abc' },
      };
      expect(approvalPreviewState(card, preview, 'settled')).toBe('unavailable');
      expect(approvalAllowBlocked(approvalPreviewState(card, preview, 'settled'))).toBe(true);
    }
    // 未截断的同形卡片预览到达后仍可允许；受保护 read 不带
    // 预览且 previewTruncated=false，仍按路径+哈希审批。
    const whole = {
      task: 't1', request: 'req-1',
      detail: { kind: 'acp_edit', sensitive: false, previewTruncated: false, sha256: 'abc' },
    };
    expect(approvalPreviewState(whole, preview, 'settled')).toBe('ready');
    const protectedRead = {
      task: 't1', request: 'req-1',
      detail: { kind: 'acp_read', sensitive: true, previewTruncated: false },
    };
    expect(approvalPreviewState(protectedRead, null, 'settled')).toBe('not-needed');
  });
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
  const baseCard = {
    task: 't1',
    turnId: 'turn-a',
    callId: 'a',
    request: 'kernel-a',
    target: 'a.txt',
    rule: 'write',
    reason: '需要写入',
    session: false,
    detail: {
      kind: 'write_file',
      previewTruncated: false,
      bytes: 3,
      sha256: 'abc',
      sensitive: false,
    },
  };
  const cardA = approvalCardKey(baseCard);
  const cardB = approvalCardKey({
    ...baseCard, turnId: 'turn-b', callId: 'b', request: 'kernel-b',
  });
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

  it('invalidates the draft when the same request updates its content in place (issue #395)', () => {
    // 字段全同的等值新对象（轮询刷新）键不变，草稿仍绑定。
    expect(approvalCardKey({ ...baseCard, detail: { ...baseCard.detail } })).toBe(cardA);
    const binding = edit(null, '', '允许这一次', cardA);
    expect(bound(binding, cardA, '允许这一次')).toBe(true);
    // 同 turn/call/request 下任一所见/所授内容变化，键都不同且绑定失效。
    const variants = [
      { ...baseCard, target: 'a2.txt' },
      { ...baseCard, session: true },
      { ...baseCard, rule: 'delete' },
      { ...baseCard, reason: '换了个理由' },
      { ...baseCard, detail: { ...baseCard.detail, sha256: 'def' } },
      { ...baseCard, detail: { ...baseCard.detail, kind: 'acp_edit' } },
      { ...baseCard, detail: { ...baseCard.detail, bytes: 4 } },
      { ...baseCard, detail: { ...baseCard.detail, previewTruncated: true } },
      { ...baseCard, detail: { ...baseCard.detail, sensitive: true } },
      { ...baseCard, detail: { ...baseCard.detail, preview: '新内容' } },
      // detail 迟到（从无到有）同样失效，须看到内容后清空重输。
      { ...baseCard, detail: undefined },
    ];
    for (const variant of variants) {
      const key = approvalCardKey(variant);
      expect(key).not.toBe(cardA);
      expect(bound(binding, key, '允许这一次')).toBe(false);
      expect(approvalDraftCardChanged(binding, { task: 't1', card: key })).toBe(true);
    }
    // 单独 fetch 的预览到达或文本变化同样失效；不匹配本卡的预览不影响。
    const previewKey = approvalCardKey(baseCard, { task: 't1', request: 'kernel-a', sha256: 'abc', preview: '内容' });
    expect(previewKey).not.toBe(cardA);
    expect(bound(binding, previewKey, '允许这一次')).toBe(false);
    expect(approvalDraftCardChanged(binding, { task: 't1', card: previewKey })).toBe(true);
    expect(approvalCardKey(baseCard, { task: 't1', request: 'kernel-a', sha256: 'abc', preview: '别的内容' }))
      .not.toBe(previewKey);
    expect(approvalCardKey(
      baseCard, { task: 't1', request: 'kernel-b', sha256: 'abc', preview: '内容' },
    )).toBe(cardA);
    // 同 request 但任务/哈希不同的旧预览不纳入锚点（issue #412）。
    expect(approvalCardKey(
      baseCard, { task: 't2', request: 'kernel-a', sha256: 'abc', preview: '内容' },
    )).toBe(cardA);
    expect(approvalCardKey(
      baseCard, { task: 't1', request: 'kernel-a', sha256: 'def', preview: '内容' },
    )).toBe(cardA);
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

it('escapes bidi and control characters in ordinary targets too (issue #396)', () => {
  // 非 vela_create target（命令/路径等模型可控文本）不再原样渲染：
  // bidi 覆盖、零宽、词连接符、软连字符、标签字符与控制符都可见转义。
  expect(approvalTarget('acp:edit:src/\u202egnp.txt')).toBe('acp:edit:src/\\u202egnp.txt');
  expect(approvalTarget('a\u200bb\u2060c\u00add\u{e0061}e\u0007f'))
    .toBe('a\\u200bb\\u2060c\\u00add\\u{e0061}e\\u0007f');
  // \r/\t 转义，真实换行保留（多行命令原样展示，块内无结构标签可伪造）。
  expect(approvalTarget('rm -rf x\r\n第二行\t尾')).toBe('rm -rf x\\r\n第二行\\t尾');
  // 正常中文/路径显示不受影响。
  expect(approvalTarget('acp:edit:中文 目录/文件 (1).txt')).toBe('acp:edit:中文 目录/文件 (1).txt');
  // vela_create 解析失败/字段为空的回退分支同口径，不原样返回。
  const prefix = 'kernel:vela_create:';
  expect(approvalTarget(prefix + '["a\u202e","b"]')).toBe(prefix + '["a\\u202e","b"]');
  expect(approvalTarget(prefix + 'repo\u202e:engine')).toBe(prefix + 'repo\\u202e:engine');
});

it('escapes bidi and format characters in the content preview too (issue #506)', () => {
  // 预览正文是批准主体：bidi 覆盖/隔离、零宽、词连接符、软连字符、
  // 标签字符与控制符都可见转义，不能重排显示伪造审阅正文。
  expect(approvalPreviewText('const ok = true; // \u202e} ;nwodtuhs{'))
    .toBe('const ok = true; // \\u202e} ;nwodtuhs{');
  expect(approvalPreviewText('a\u2066b\u2069c\u200bd\u2060e\u00adf\u{e0061}g\u0007h'))
    .toBe('a\\u2066b\\u2069c\\u200bd\\u2060e\\u00adf\\u{e0061}g\\u0007h');
  // 真实换行保留（多行正文原样分行），\r/\t 与行/段分隔符转义。
  expect(approvalPreviewText('第一行\r\n\t第二行\u2028第三行\u2029尾'))
    .toBe('第一行\\r\n\\t第二行\\u2028第三行\\u2029尾');
  // 正常代码/中文/路径显示不受影响，空预览仍为空。
  expect(approvalPreviewText('fn main() {\n  println!("你好，世界");\n}'))
    .toBe('fn main() {\n  println!("你好，世界");\n}');
  expect(approvalPreviewText('')).toBe('');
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

describe('cold-start projection gate for typed approvals (#314)', () => {
  const card: Approval = {
    task: 'task-1',
    turnId: 'turn-1',
    callId: 'call-1',
    request: 'req-1',
    target: 'shell.exec:echo ok',
    rule: 'ask',
    reason: '执行命令',
    session: false,
  };
  const binding: ApprovalDraftBinding = {
    task: 'task-1',
    card: approvalCardKey(card),
    revision: 3,
    text: '允许这一次',
  };
  const base = {
    taskId: 'task-1',
    pendingApprovalCount: 1,
    eligibleApprovals: [card],
    approvalPreviewFetch: 'settled' as const,
    text: '允许这一次',
    approvalReply: true,
    binding,
    draftRevision: 3,
  };

  it('refuses a typed allow until the event history has caught up', () => {
    const ready = textApprovalDecision({ ...base, projectionComplete: true });
    expect(ready.card).toBe(card);
    expect(ready.choice).toBe('allow_once');
    expect(ready.approvalError).toBeNull();

    const cold = textApprovalDecision({ ...base, projectionComplete: false });
    expect(cold.card).toBeNull();
    expect(cold.choice).toBeNull();
    expect(cold.approvalError).toBe('审批已失效');
  });
});
