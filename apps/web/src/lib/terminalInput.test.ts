import { describe, expect, it } from 'vitest';
import { terminalKey } from './terminalInput';

describe('任务终端控制键', () => {
  it('即时转发 Windows ConPTY 接受的中断、回车与光标控制', () => {
    expect(terminalKey({ key: 'c', ctrlKey: true })).toBe('\x03');
    expect(terminalKey({ key: 'Enter' })).toBe('\r');
    expect(terminalKey({ key: 'ArrowUp' })).toBe('\x1b[A');
    expect(terminalKey({ key: 'ArrowLeft' })).toBe('\x1b[D');
    expect(terminalKey({ key: 'Backspace' })).toBe('\x7f');
  });

  it('保留复制、粘贴、组合输入、字号快捷键和退出焦点路线', () => {
    expect(terminalKey({ key: 'c', ctrlKey: true, hasSelection: true })).toBeUndefined();
    expect(terminalKey({ key: 'v', ctrlKey: true })).toBeUndefined();
    expect(terminalKey({ key: 'Tab', shiftKey: true })).toBeUndefined();
    expect(terminalKey({ key: 'Enter', isComposing: true })).toBeUndefined();
    expect(terminalKey({ key: '字' })).toBeUndefined();
    expect(terminalKey({ key: '=', ctrlKey: true })).toBeUndefined();
  });
});
