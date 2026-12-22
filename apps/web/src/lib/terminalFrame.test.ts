import { describe, expect, it } from 'vitest';
import {
  TERMINAL_FRAME_MAX_RETRY_DELAY_MS,
  TERMINAL_POLL_MS,
  TerminalFrameParseError,
  isTerminalFrameParseError,
  parseTerminalFrame,
  terminalFrameRetryDelayMs,
  unavailableTerminalFrameCommand,
} from './terminalFrame';

describe('结构化终端帧', () => {
  it('将索引、真彩和反色转换成安全样式，保留宽字、字面 HTML，但不保留任何控制字符', () => {
    const malicious = '<a href="javascript:alert(1)">中</a>\x1b';
    const rows = parseTerminalFrame({
      version: 1,
      rows: [
        [{ text: malicious, fg: 196, bg: [1, 2, 3], inverse: true, underline: true, href: 'javascript:alert(1)' }],
        [{ text: '中文', bold: true, inverse: true }],
      ],
    });
    expect(rows).toEqual([
      [{ text: malicious.slice(0, -1), style: {
        color: 'rgb(1, 2, 3)', backgroundColor: 'rgb(255, 0, 0)', fontWeight: undefined, textDecoration: 'underline',
      } }],
      [{ text: '中文', style: {
        color: '#1f1e1b', backgroundColor: '#ece9e1', fontWeight: 'bold', textDecoration: undefined,
      } }],
    ]);
  });

  it('仅兼容未知版本或过大帧；坏样式显式报错', () => {
    expect(parseTerminalFrame({ version: 2, rows: [] })).toBeNull();
    expect(parseTerminalFrame({ version: 1, rows: Array.from({ length: 501 }, () => []) })).toBeNull();
    expect(() => parseTerminalFrame({ version: 1, rows: [[{ text: 'x', fg: 'url(x)' }]] })).toThrow();
    expect(unavailableTerminalFrameCommand('Command vela_terminal_frame not found')).toBe(true);
    expect(unavailableTerminalFrameCommand('终端未打开')).toBe(false);
  });

  it('帧格式异常统一抛 TerminalFrameParseError，与连接/命令错误可区分', () => {
    const malformed: unknown[] = [
      { version: 1 }, // 缺少 rows
      { version: 1, rows: 'not-rows' },
      { version: 1, rows: ['not-a-row'] },
      { version: 1, rows: [[{ text: 42 }]] },
      { version: 1, rows: [[null]] },
      { version: 1, rows: [[{ text: 'x', fg: 'url(x)' }]] },
      { version: 1, rows: [[{ text: 'x', bg: [256, 0, 0] }]] },
    ];
    for (const frame of malformed) {
      let caught: unknown;
      try {
        parseTerminalFrame(frame);
      } catch (error) {
        caught = error;
      }
      expect(caught).toBeInstanceOf(TerminalFrameParseError);
      expect(isTerminalFrameParseError(caught)).toBe(true);
    }
    // 真正的连接/命令错误不得被误判为帧解析异常
    expect(isTerminalFrameParseError(new Error('终端未打开'))).toBe(false);
    expect(isTerminalFrameParseError('Command vela_terminal_frame not found')).toBe(false);
    expect(isTerminalFrameParseError(undefined)).toBe(false);
  });

  it('坏帧重试退避：逐次翻倍并封顶，不再每 350ms 重试同一坏帧', () => {
    expect(terminalFrameRetryDelayMs(0)).toBe(TERMINAL_POLL_MS);
    expect(terminalFrameRetryDelayMs(1)).toBe(TERMINAL_POLL_MS * 2);
    expect(terminalFrameRetryDelayMs(2)).toBe(TERMINAL_POLL_MS * 4);
    expect(terminalFrameRetryDelayMs(3)).toBe(TERMINAL_POLL_MS * 8);
    let previous = 0;
    for (let failures = 1; failures <= 20; failures += 1) {
      const delay = terminalFrameRetryDelayMs(failures);
      expect(delay).toBeGreaterThanOrEqual(previous);
      expect(delay).toBeLessThanOrEqual(TERMINAL_FRAME_MAX_RETRY_DELAY_MS);
      previous = delay;
    }
    expect(terminalFrameRetryDelayMs(100)).toBe(TERMINAL_FRAME_MAX_RETRY_DELAY_MS);
  });
});
