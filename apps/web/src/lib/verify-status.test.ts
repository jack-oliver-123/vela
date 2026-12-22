import { expect, test } from 'vitest';
import { verifyStatusLabel, verifyStatusTone } from './verify-status';

test('only passed is success; timeout and cancelled are never green', () => {
  expect(verifyStatusTone('passed', 0)).toBe('success');
  expect(verifyStatusTone('passed', null)).toBe('success');
  expect(verifyStatusTone('timeout', null)).toBe('danger');
  expect(verifyStatusTone('cancelled', null)).toBe('muted');
  expect(verifyStatusTone('skipped', null)).toBe('muted');
  expect(verifyStatusTone('failed', null)).toBe('danger');
  expect(verifyStatusTone('running', null)).toBe('running');
  expect(verifyStatusTone('something-new', null)).toBe('muted');
  // 状态与退出码矛盾时按失败处理，不假绿。
  expect(verifyStatusTone('passed', 1)).toBe('danger');
});

test('labels cover every core status', () => {
  expect(verifyStatusLabel('timeout')).toBe('超时');
  expect(verifyStatusLabel('cancelled')).toBe('已取消');
  expect(verifyStatusLabel('passed')).toBe('通过');
  expect(verifyStatusLabel('unknown-status')).toBe('状态未知');
});
