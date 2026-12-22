import { describe, expect, it } from 'vitest';
import { terminalKey, terminalTextRejection } from './terminalInput';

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

describe('任务终端文本输入防护', () => {
  it('拒绝多行文本，含尾随换行与 CRLF', () => {
    expect(terminalTextRejection('echo a\necho b')).toBe('multiline');
    expect(terminalTextRejection('echo a\r\necho b')).toBe('multiline');
    expect(terminalTextRejection('echo a\n')).toBe('multiline');
    expect(terminalTextRejection('echo a\r')).toBe('multiline');
  });

  it('拒绝控制字符与转义序列注入', () => {
    expect(terminalTextRejection('echo a\x03')).toBe('control');
    expect(terminalTextRejection('\x1b[200~echo a\x1b[201~')).toBe('control');
    expect(terminalTextRejection('echo\x7f')).toBe('control');
    expect(terminalTextRejection('echo\x85')).toBe('control');
    expect(terminalTextRejection('echo\x00')).toBe('control');
  });

  it('放行单行命令、中文与制表符', () => {
    expect(terminalTextRejection('git status --short')).toBeUndefined();
    expect(terminalTextRejection('echo 你好，世界')).toBeUndefined();
    expect(terminalTextRejection('echo a\tb')).toBeUndefined();
    expect(terminalTextRejection('')).toBeUndefined();
  });
});
