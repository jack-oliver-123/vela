import { describe, expect, it } from 'vitest';
import { sameTerminalSize, terminalSizeForBox } from './terminalSize';

describe('终端尺寸换算', () => {
  it('按容器内容盒与字符格尺寸向下取整行列', () => {
    // 窄审查面板：约 340px 宽只能容纳约 51 列，而不是写死的 120 列。
    expect(terminalSizeForBox({ width: 340, height: 360, charWidth: 6.6, lineHeight: 17.875 }))
      .toEqual({ rows: 20, cols: 51 });
    expect(terminalSizeForBox({ width: 800, height: 600, charWidth: 6.6, lineHeight: 17.875 }))
      .toEqual({ rows: 33, cols: 121 });
  });

  it('钳制到核心接受的 2..500 范围', () => {
    expect(terminalSizeForBox({ width: 10, height: 10, charWidth: 6.6, lineHeight: 17.875 }))
      .toEqual({ rows: 2, cols: 2 });
    expect(terminalSizeForBox({ width: 100000, height: 100000, charWidth: 6.6, lineHeight: 17.875 }))
      .toEqual({ rows: 500, cols: 500 });
  });

  it('不可测量的输入返回 undefined，保留旧尺寸', () => {
    expect(terminalSizeForBox({ width: 0, height: 360, charWidth: 6.6, lineHeight: 17.875 })).toBeUndefined();
    expect(terminalSizeForBox({ width: 340, height: Number.NaN, charWidth: 6.6, lineHeight: 17.875 })).toBeUndefined();
    expect(terminalSizeForBox({ width: 340, height: 360, charWidth: 0, lineHeight: 17.875 })).toBeUndefined();
    expect(terminalSizeForBox({ width: 340, height: 360, charWidth: 6.6, lineHeight: -1 })).toBeUndefined();
  });

  it('相同尺寸判定用于去重 resize 调用', () => {
    expect(sameTerminalSize({ rows: 20, cols: 51 }, { rows: 20, cols: 51 })).toBe(true);
    expect(sameTerminalSize({ rows: 20, cols: 51 }, { rows: 21, cols: 51 })).toBe(false);
    expect(sameTerminalSize(undefined, { rows: 20, cols: 51 })).toBe(false);
  });
});
