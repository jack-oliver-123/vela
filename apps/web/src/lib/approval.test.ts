import { describe, expect, it } from 'vitest';
import { approvalDetailMeta, approvalShortcut, approvalTarget, approvalTextChoice } from './approval';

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
