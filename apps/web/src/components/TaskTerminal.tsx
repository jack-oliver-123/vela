import { Fragment, useEffect, useRef, useState } from 'react';
import { TerminalSquare } from 'lucide-react';
import { api } from '../lib/api';
import {
  TERMINAL_POLL_MS,
  isTerminalFrameParseError,
  parseTerminalFrame,
  terminalFrameRetryDelayMs,
  unavailableTerminalFrameCommand,
  type TerminalSpan,
} from '../lib/terminalFrame';
import { terminalKey, terminalTextRejection } from '../lib/terminalInput';
import { TerminalResizeSync, TerminalResizeTracker } from '../lib/terminalResize';
import {
  FALLBACK_TERMINAL_SIZE,
  terminalSizeForBox,
  type TerminalSize,
} from '../lib/terminalSize';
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
  const input = useRef<HTMLTextAreaElement>(null);
  const header = useRef<HTMLDivElement>(null);
  const output = useRef<HTMLPreElement>(null);
  // Geometry ConPTY has actually applied (opening size or last successful
  // resize) plus the latest queued attempt, so container changes only send
  // a resize when rows/cols change and a failed resize stays retryable.
  const [sizeTracker] = useState(() => new TerminalResizeTracker());
  // Bumped when a close attempt fails: the observer effect restarts and
  // recaptures the generation that closing incremented, instead of every
  // later resize being skipped as stale while the terminal stays open.
  const [resizeEpoch, setResizeEpoch] = useState(0);
  const resizeSync = useRef<TerminalResizeSync | null>(null);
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
    let frameParseFailures = 0;
    let nextFrameAttemptAt = 0;
    const poll = async () => {
      try {
        let frame: TerminalSpan[][] | null = null;
        if (useFrame && Date.now() >= nextFrameAttemptAt) {
          let raw: unknown;
          let frameUnavailable = false;
          try {
            raw = await api.terminalFrame(taskId);
          } catch (error) {
            // Only a missing frame command degrades permanently; real
            // connection/command errors stay visible as read errors.
            if (!unavailableTerminalFrameCommand(error)) throw error;
            useFrame = false;
            frameUnavailable = true;
          }
          if (!frameUnavailable) {
            try {
              frame = parseTerminalFrame(raw);
              frameParseFailures = 0;
              nextFrameAttemptAt = 0;
            } catch (error) {
              if (!isTerminalFrameParseError(error)) throw error;
              // Malformed frame: fall back to the snapshot below and back
              // off frame retries instead of re-fetching the same bad
              // frame every poll. Snapshot polling keeps its cadence.
              frameParseFailures += 1;
              nextFrameAttemptAt = Date.now() + terminalFrameRetryDelayMs(frameParseFailures);
              frame = null;
            }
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
        if (!cancelled) timer = window.setTimeout(poll, TERMINAL_POLL_MS);
      }
    };
    void poll();
    return () => {
      cancelled = true;
      generation.current += 1;
      window.clearTimeout(timer);
    };
  }, [open, taskId]);

  // Measure the monospace cell from the output pane's computed font so the
  // row/col count matches what is actually rendered, padding included.
  const measureSize = (element: HTMLElement): TerminalSize | undefined => {
    const style = window.getComputedStyle(element);
    const canvas = document.createElement('canvas');
    const context = canvas.getContext('2d');
    if (!context) return undefined;
    context.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    const charWidth = context.measureText('MMMMMMMMMM').width / 10;
    const lineHeight = Number.parseFloat(style.lineHeight)
      || Number.parseFloat(style.fontSize) * 1.625;
    return terminalSizeForBox({
      width: element.clientWidth
        - Number.parseFloat(style.paddingLeft) - Number.parseFloat(style.paddingRight),
      height: element.clientHeight
        - Number.parseFloat(style.paddingTop) - Number.parseFloat(style.paddingBottom),
      charWidth,
      lineHeight,
    });
  };

  // Keep ConPTY geometry in sync with the pane: the review panel is
  // draggable, so a fixed 30x120 makes vim/htop lay out for the wrong size
  // and narrow panels scroll horizontally. The first observation after
  // mounting syncs immediately (correcting the opening estimate); later
  // changes are debounced so dragging does not flood resize calls. A
  // failed resize retries on a bounded backoff inside TerminalResizeSync:
  // the pane size may never change again, so waiting for the next
  // ResizeObserver callback would leave ConPTY at the old size (#328).
  useEffect(() => {
    if (!open || !output.current || typeof ResizeObserver === 'undefined') return;
    const element = output.current;
    const expected = generation.current;
    let first = true;
    let timer: number | undefined;
    let resizeError = '';
    const sync = new TerminalResizeSync({
      tracker: sizeTracker,
      measure: () => measureSize(element),
      send: (size) => api.terminalResize(taskId, size.rows, size.cols),
      isCurrent: () => expected === generation.current,
      onError: (error, willRetry) => {
        resizeError = willRetry ? `${String(error)}（将自动重试）` : String(error);
        setActionError(resizeError);
      },
      onSuccess: () => {
        // Only clear the error this sync set, not a newer send/close error.
        if (resizeError) setActionError((current) => (current === resizeError ? '' : current));
        resizeError = '';
      },
    });
    resizeSync.current = sync;
    const observer = new ResizeObserver(() => {
      if (first) {
        first = false;
        sync.syncNow();
        return;
      }
      window.clearTimeout(timer);
      timer = window.setTimeout(() => sync.syncNow(), 150);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
      window.clearTimeout(timer);
      sync.dispose();
      if (resizeSync.current === sync) resizeSync.current = null;
    };
  }, [open, taskId, resizeEpoch, sizeTracker]);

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

  // Every text route (typing, paste, drag-and-drop, IME commit) goes through
  // here so none of them can smuggle newlines or control bytes past the
  // paste guard; keyboard control sequences use send() directly.
  const sendText = (text: string) => {
    const rejection = terminalTextRejection(text);
    if (rejection === 'multiline') {
      setActionError('终端不会直接发送多行内容，请逐行粘贴或输入。');
      return;
    }
    if (rejection === 'control') {
      setActionError('终端不会直接发送包含控制字符的内容。');
      return;
    }
    send(text);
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
        await resizeSync.current?.whenIdle();
        try {
          await api.terminalClose(taskId, '用户关闭');
        } catch (error) {
          // Terminal is still open, but closing already bumped the
          // generation the resize observer captured. Void any resize
          // skipped during the attempt and restart the observer so it
          // recaptures the current generation and resyncs the size.
          sizeTracker.invalidatePending();
          setResizeEpoch((epoch) => epoch + 1);
          throw error;
        }
        sizeTracker.reset();
        setOpen(false);
      } else {
        // The output pane is not mounted yet, so estimate columns from the
        // header width (same panel width) and let the ResizeObserver sync
        // the exact rows/cols as soon as the pane appears.
        const estimated = header.current
          ? terminalSizeForBox({
            width: header.current.clientWidth - 22,
            height: FALLBACK_TERMINAL_SIZE.rows * 17.875,
            charWidth: 6.6,
            lineHeight: 17.875,
          })
          : undefined;
        const size = estimated ?? FALLBACK_TERMINAL_SIZE;
        await api.terminalOpen(taskId, size.rows, size.cols);
        sizeTracker.markApplied(size);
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
      <div ref={header} className="flex items-center gap-2">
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
          <pre ref={output} aria-label="终端输出" data-testid="terminal-snapshot" className="scrollbar-thin min-h-0 flex-1 overflow-auto whitespace-pre rounded-[var(--radius-md)] border border-border bg-[#1f1e1b] p-2.5 font-mono text-[11px] leading-relaxed text-[#ece9e1]">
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
              sendText(text);
            }}
            onChange={(event) => {
              if (composing.current || (event.nativeEvent as InputEvent).isComposing) return;
              const text = event.currentTarget.value;
              event.currentTarget.value = '';
              sendText(text);
            }}
            onPaste={(event) => {
              event.preventDefault();
              sendText(event.clipboardData.getData('text/plain'));
            }}
            onDragOver={(event) => { event.preventDefault(); }}
            onDrop={(event) => {
              event.preventDefault();
              sendText(event.dataTransfer.getData('text/plain'));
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
