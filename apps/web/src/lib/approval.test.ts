import { describe, expect, it } from 'vitest';
import { approvalShortcut } from './approval';

describe('approval shortcuts', () => {
  const card = new EventTarget();
  const button = new EventTarget();
  const enter = {
    key: 'Enter',
    target: card,
    currentTarget: card,
    defaultPrevented: false,
    nativeEvent: { isComposing: false },
  };

  it('leaves Enter on a focused decision button to the browser', () => {
    expect(approvalShortcut({ ...enter, target: button })).toBeNull();
    expect(approvalShortcut(enter)).toBe('allow_once');
    expect(approvalShortcut({ ...enter, target: button, key: 'Escape' })).toBe('deny');
  });

  it('ignores input method composition and handled keys', () => {
    expect(approvalShortcut({ ...enter, nativeEvent: { isComposing: true } })).toBeNull();
    expect(approvalShortcut({ ...enter, defaultPrevented: true })).toBeNull();
  });
});
