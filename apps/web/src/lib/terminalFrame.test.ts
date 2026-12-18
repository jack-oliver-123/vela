import { describe, expect, it } from 'vitest';
import { parseTerminalFrame, unavailableTerminalFrameCommand } from './terminalFrame';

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
});
