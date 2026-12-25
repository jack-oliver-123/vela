import { describe, expect, it } from 'vitest';
import { isRecoverableOversizeError, oversizeRecoveryMessage } from './bridgeRecovery';

describe('recoverable bridge payload errors (#164)', () => {
  it('classifies oversize errors as recoverable so the caller can reduce its page size', () => {
    expect(isRecoverableOversizeError('核心消息过大')).toBe(true);
    expect(isRecoverableOversizeError('payload_too_large: retry with paged events')).toBe(true);
    expect(isRecoverableOversizeError('WSL 已断开，请重新连接')).toBe(false);
  });

  it('never tells the user to resend an operation whose result was too large', () => {
    const message = oversizeRecoveryMessage('events');
    expect(message).toContain('分页');
    expect(message).not.toContain('重发');
  });
});
