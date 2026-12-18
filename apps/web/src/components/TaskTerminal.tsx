import { Fragment, useEffect, useRef, useState } from 'react';
import { TerminalSquare } from 'lucide-react';
import { api } from '../lib/api';
import { parseTerminalFrame, unavailableTerminalFrameCommand, type TerminalSpan } from '../lib/terminalFrame';
import { terminalKey } from '../lib/terminalInput';
import { Button } from './ui/button';
import { Textarea } from './ui/input';

export function TaskTerminal({ taskId, serverOpen, onChanged }: {
  taskId: string;
  serverOpen: boolean;
  onChanged: () => void;
}) {
  const [open, setOpen] = useState(serverOpen);
  const [snapshot, setSnapshot] = useState<string | TerminalSpan[][]>('');
  const [readError, setReadError] = useState('');
  const [actionError, setActionError] = useState('');
  const [busy, setBusy] = useState(false);
  const viewport = useRef<HTMLPreElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const composing = useRef(false);
  const writeLane = useRef<Promise<void>>(Promise.resolve());
  const generation = useRef(0);
  const operation = useRef(false);
  const focusAfterOpen = useRef(false);

  useEffect(() => {
    setOpen(serverOpen);
  }, [serverOpen]);

  useEffect(() => {
    if (!open) {
      setSnapshot('');
      setReadError('');
      return;
    }
    if (focusAfterOpen.current) {
      input.current?.focus();
      focusAfterOpen.current = false;
    }
    let cancelled = false;
    let timer: number | undefined;
    let useFrame = true;
    const poll = async () => {
      try {
        let frame: TerminalSpan[][] | null = null;
        if (useFrame) {
          try {
            frame = parseTerminalFrame(await api.terminalFrame(taskId));
          } catch (error) {
            if (!unavailableTerminalFrameCommand(error)) throw error;
            useFrame = false;
          }
        }
        if (cancelled) return;
        const next = frame ?? await api.terminalSnapshot(taskId);
        if (!cancelled) {
          setSnapshot(next); // Complete current viewport, never append/replay it.
          setReadError('');
        }
      } catch (error) {
        if (!cancelled) setReadError(String(error));
      } finally {
        if (!cancelled) timer = window.setTimeout(poll, 350);
      }
    };
    void poll();
    return () => {
      cancelled = true;
      generation.current += 1;
      window.clearTimeout(timer);
    };
  }, [open, taskId]);

  useEffect(() => {
    const element = viewport.current;
    if (!open || !element) return;
    let timer = 0;
    let stopped = false;
    let running = false;
    let previous = '';
    let pending = false;
    const resize = async () => {
      if (running || stopped) { pending = !stopped; return; }
      const style = getComputedStyle(element);
      const width = element.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const height = element.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
      if (width <= 0 || height <= 0) return;
      const context = document.createElement('canvas').getContext('2d');
      if (!context) return;
      context.font = `${style.fontSize} ${style.fontFamily}`;
      const cell = context.measureText('M').width;
      const line = parseFloat(style.lineHeight);
      if (!cell || !line) return;
      const rows = Math.min(200, Math.max(2, Math.floor(height / line)));
      const cols = Math.min(300, Math.max(2, Math.floor(width / cell)));
      if (previous === `${rows}:${cols}`) return;
      previous = `${rows}:${cols}`;
      running = true;
      try { await api.terminalResize(taskId, rows, cols); }
      catch (error) { if (!stopped) setActionError(String(error)); }
      finally {
        running = false;
        if (pending && !stopped) { pending = false; void resize(); }
      }
    };
    const observer = new ResizeObserver(() => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => { void resize(); }, 120);
    });
    observer.observe(element);
    return () => { stopped = true; observer.disconnect(); window.clearTimeout(timer); };
  }, [open, taskId]);

  const send = (data: string) => {
    if (!data || !open || operation.current) return;
    const expected = generation.current;
    setActionError('');
    writeLane.current = writeLane.current.then(async () => {
      if (expected !== generation.current) return;
      try {
        await api.terminalWrite(taskId, data);
      } catch (error) {
        if (expected === generation.current) setActionError(String(error));
      }
    });
  };

  const toggle = async () => {
    if (operation.current) return;
    operation.current = true;
    setBusy(true);
    setActionError('');
    try {
      if (open) {
        generation.current += 1;
        await writeLane.current;
        await api.terminalClose(taskId, '用户关闭');
        setOpen(false);
      } else {
        await api.terminalOpen(taskId, 30, 120);
        focusAfterOpen.current = true;
        setOpen(true);
      }
      onChanged();
    } catch (error) {
      setActionError(String(error));
    } finally {
      operation.current = false;
      setBusy(false);
    }
  };

  return (
    <>
      <div className="flex items-center gap-2">
        <TerminalSquare size={14} strokeWidth={1.5} className="text-muted-foreground" />
        <span className="text-xs text-muted-foreground">任务终端</span>
        <Button size="sm" variant={open ? 'secondary' : 'default'} className="ml-auto" disabled={busy} onClick={toggle}>
          {open ? '关闭终端' : '打开终端'}
        </Button>
      </div>
      {actionError && <p role="alert" className="text-xs text-danger">{actionError}</p>}
      {open && (
        <>
          {readError && <p role="status" className="text-xs text-danger">无法读取终端输出：{readError}</p>}
          <pre ref={viewport} aria-label="终端输出" data-testid="terminal-snapshot" className="scrollbar-thin min-h-0 flex-1 overflow-auto whitespace-pre rounded-[var(--radius-md)] border border-border bg-[#1f1e1b] p-2.5 font-mono text-[11px] leading-relaxed text-[#ece9e1]">
            {typeof snapshot === 'string' ? snapshot : snapshot.map((row, rowIndex) => (
              <Fragment key={rowIndex}>
                {rowIndex > 0 && '\n'}
                {row.map((span, index) => (
                  <span key={index} style={span.style}>{span.text}</span>
                ))}
              </Fragment>
            ))}
          </pre>
          <Textarea
            aria-label="终端输入"
            title="实时输入 · Ctrl+C 中断 · Shift+Tab 离开输入区"
            placeholder="实时输入 · Ctrl+C 中断"
            className="min-h-0 resize-none font-mono"
            ref={input}
            rows={1}
            spellCheck={false}
            autoCapitalize="off"
            autoComplete="off"
            disabled={busy}
            onCompositionStart={() => { composing.current = true; }}
            onCompositionEnd={(event) => {
              composing.current = false;
              const text = event.data || event.currentTarget.value;
              event.currentTarget.value = '';
              send(text);
            }}
            onChange={(event) => {
              if (composing.current || (event.nativeEvent as InputEvent).isComposing) return;
              const text = event.currentTarget.value;
              event.currentTarget.value = '';
              send(text);
            }}
            onPaste={(event) => {
              event.preventDefault();
              const text = event.clipboardData.getData('text/plain');
              if (/[\r\n]/.test(text)) {
                setActionError('终端不会直接粘贴多行内容，请逐行粘贴。');
                return;
              }
              send(text);
            }}
            onKeyDown={(event) => {
              const data = terminalKey({
                key: event.key, altKey: event.altKey, ctrlKey: event.ctrlKey, metaKey: event.metaKey,
                shiftKey: event.shiftKey,
                isComposing: composing.current || event.nativeEvent.isComposing || event.keyCode === 229,
                hasSelection: Boolean(window.getSelection()?.toString()),
              });
              if (data === undefined) return;
              event.preventDefault();
              send(data);
            }}
          />
        </>
      )}
    </>
  );
}
