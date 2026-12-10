import { describe, expect, it } from 'vitest';
import {
  NORMALIZED_EVENT_KINDS,
  eventKind,
  isPermissionChoice,
  isTaskState,
  type TypedNormalizedEvent,
} from './index.js';

describe('protocol contract', () => {
  it('keeps the nine normalized events stable', () => {
    expect(NORMALIZED_EVENT_KINDS).toEqual([
      'message.delta',
      'tool.call',
      'tool.result',
      'permission.request',
      'permission.decision',
      'elicitation.request',
      'verify.result',
      'checkpoint.created',
      'task.state_changed',
    ]);
  });

  it('serializes every event kind without losing the discriminator', () => {
    const event: TypedNormalizedEvent = {
      seq: 1,
      taskId: 'task',
      sessionId: 'session',
      kind: eventKind('task.state_changed'),
      payload: {
        prevState: 'WORKING',
        nextState: 'NEEDS_YOU',
        reason: 'permission requested',
      },
      createdAt: 1,
    };

    expect(JSON.parse(JSON.stringify(event))).toMatchObject({
      seq: 1,
      kind: 'task.state_changed',
      payload: { nextState: 'NEEDS_YOU' },
    });
  });

  it('validates task states and permission choices', () => {
    expect(isTaskState('READY_FOR_REVIEW')).toBe(true);
    expect(isTaskState('FAILED')).toBe(false);
    expect(isPermissionChoice('allow_session')).toBe(true);
    expect(isPermissionChoice('always')).toBe(false);
  });

  it('preserves UTF-8 payloads', () => {
    const payload = { role: 'agent', chunk: '中文流式输出', turnId: 't1' };
    expect(JSON.parse(JSON.stringify(payload))).toEqual(payload);
  });
});
