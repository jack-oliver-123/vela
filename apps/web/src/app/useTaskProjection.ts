import { useEffect, useRef, useState } from 'react';
import { api } from '../lib/api';
import { isRecoverableOversizeError, oversizeRecoveryMessage } from '../lib/bridgeRecovery';
import { createEventProjectionLoader } from './eventProjection';
import {
  approvalAllowBlocked,
  approvalPreviewState,
  type ApprovalPreviewFetch,
} from '../lib/approval';
import {
  applyMemoryCandidate,
  applyTaskEvents,
  emptyTaskProjection,
  type TaskProjection,
} from '../lib/taskProjection';
import type { MemorySave, TranscriptRow } from '../lib/types';
import type { Workspace } from './useSnapshot';

const emptyTaskTranscript = emptyTaskProjection();
const EVENT_PAGE_SIZE = 1000;
const REDUCED_EVENT_PAGE_SIZE = 100;

export function useTaskProjection({
  selectedTaskId, draftScope, refreshTick, setError, refreshAll,
}: Pick<Workspace, 'selectedTaskId' | 'draftScope' | 'refreshTick' | 'setError' | 'refreshAll'>) {
  const [transcriptSnapshot, setTranscriptSnapshot] = useState<{
    taskKey: string;
    state: TaskProjection;
  } | null>(null);
  const transcriptRef = useRef(transcriptSnapshot);
  const transcriptTaskKeyRef = useRef<string | null>(null);
  const transcriptTaskKey = draftScope && selectedTaskId ? JSON.stringify([draftScope, selectedTaskId]) : null;
  const projectionRef = useRef<ReturnType<typeof createEventProjectionLoader> | null>(null);
  // Only the retry notice this loader set may be cleared on catch-up; another
  // operation's error toast must not vanish on the next poll (issue #294).
  const eventsErrorRef = useRef('');

  transcriptRef.current = transcriptSnapshot;
  transcriptTaskKeyRef.current = transcriptTaskKey;
  useEffect(() => {
    const taskId = selectedTaskId;
    const taskKey = transcriptTaskKey;
    if (!taskId || !taskKey) {
      setTranscriptSnapshot(null);
      return;
    }
    const previous = transcriptRef.current;
    const sameTask = previous?.taskKey === taskKey;
    const startCursor = sameTask ? previous.state.cursor : 0;
    // A task already projected to its tip stays actionable while it only
    // catches up new events; a cold load starts incomplete until the first
    // empty probe proves the history was read to the end (issue #314).
    const wasComplete = sameTask && previous.state.complete;
    // Page through history in bounded replies and apply each page as it
    // arrives (issue #143). Only an empty probe marks the projection
    // complete; a failed page is retried with backoff until caught up
    // without needing another revision tick (issues #314 / #294).
    let pageSize = EVENT_PAGE_SIZE;
    const loader = createEventProjectionLoader(
      async (task, cursor, limit) => {
        try {
          return await api.events(task, cursor, limit);
        } catch (cause) {
          if (limit > REDUCED_EVENT_PAGE_SIZE && isRecoverableOversizeError(String(cause))) {
            pageSize = REDUCED_EVENT_PAGE_SIZE;
            setError(oversizeRecoveryMessage('事件历史'));
            return await api.events(task, cursor, REDUCED_EVENT_PAGE_SIZE);
          }
          throw cause;
        }
      },
      () => pageSize,
      wasComplete,
      (cause) => {
        const message = `事件历史读取失败，正在自动重试：${String(cause)}`;
        eventsErrorRef.current = message;
        setError(message);
      },
    );
    projectionRef.current = loader;
    void loader.load(
      taskId,
      (events, complete) => {
        setTranscriptSnapshot((current) => ({
          taskKey,
          state: {
            ...applyTaskEvents(
              current?.taskKey === taskKey && current.state.task === taskId
                ? current.state
                : { ...emptyTaskProjection(), task: taskId, cursor: startCursor },
              taskId,
              events,
            ),
            complete,
          },
        }));
        if (complete && eventsErrorRef.current) {
          eventsErrorRef.current = '';
          setError('');
        }
      },
      startCursor,
    );
    return () => {
      loader.stop();
      if (projectionRef.current === loader) projectionRef.current = null;
    };
  }, [selectedTaskId, transcriptTaskKey, refreshTick]);

  const transcript = transcriptSnapshot?.taskKey === transcriptTaskKey
    ? transcriptSnapshot.state
    : emptyTaskTranscript;
  const memoryCandidateKey = transcript.task === selectedTaskId
    ? transcript.rows
        .filter((row): row is Extract<TranscriptRow, { kind: 'memory' }> => row.kind === 'memory')
        .map((row) => row.turnId)
        .join('\n')
    : '';
  // Candidate bodies live only in Core; re-read them for the current env and task.
  useEffect(() => {
    const taskId = selectedTaskId;
    const taskKey = transcriptTaskKey;
    if (!taskId || !taskKey || !memoryCandidateKey || !transcript.complete) return;
    const snapshot = transcriptRef.current;
    if (!snapshot || snapshot.taskKey !== taskKey || snapshot.state.task !== taskId) return;
    const turns = snapshot.state.rows
      .filter((row): row is Extract<TranscriptRow, { kind: 'memory' }> => row.kind === 'memory')
      .map((row) => row.turnId);
    let cancelled = false;
    for (const turnId of turns) {
      api
        .memoryCandidate(taskId, turnId)
        .then((text) => {
          if (cancelled) return;
          setTranscriptSnapshot((current) => {
            if (!current || current.taskKey !== taskKey || current.state.task !== taskId) return current;
            const nextState = applyMemoryCandidate(current.state, taskId, turnId, text);
            return nextState === current.state ? current : { taskKey, state: nextState };
          });
        })
        .catch((cause) => {
          if (!cancelled && transcriptTaskKeyRef.current === taskKey) setError(String(cause));
        });
    }
    return () => {
      cancelled = true;
    };
  }, [selectedTaskId, transcriptTaskKey, refreshTick, memoryCandidateKey, transcript.complete]);

  // 审批内容预览只驻内存：卡片出现后单独取（issue #95）。取数状态必须
  // 显式区分加载中/失败/已取回：detail 存在但预览未就绪时禁止盲批
  // allow，失败要给重试入口，不能静默只剩元数据（issue #227）。
  const [approvalPreview, setApprovalPreview] = useState<{ request: string; preview: string } | null>(null);
  const [approvalPreviewFetch, setApprovalPreviewFetch] = useState<ApprovalPreviewFetch>('loading');
  const [approvalPreviewRetry, setApprovalPreviewRetry] = useState(0);
  // 多条待审批时预览只属于 core 当前 pending 的那条，按 request 绑定到对应卡（issue #156）。
  const pendingApprovalRequests = transcript.approvals.map((approval) => approval.request).join('\n');
  useEffect(() => {
    if (!selectedTaskId || !pendingApprovalRequests) {
      setApprovalPreview(null);
      setApprovalPreviewFetch('settled');
      return;
    }
    if (!transcript.complete) return;
    let cancelled = false;
    setApprovalPreviewFetch('loading');
    api.pendingApproval(selectedTaskId)
      .then((pending) => {
        if (cancelled) return;
        setApprovalPreview(
          pending && pendingApprovalRequests.split('\n').includes(pending.request) &&
            pending.detail?.preview !== undefined
            ? { request: pending.request, preview: pending.detail.preview }
            : null,
        );
        setApprovalPreviewFetch('settled');
      })
      .catch(() => {
        if (cancelled) return;
        setApprovalPreview(null);
        setApprovalPreviewFetch('failed');
      });
    return () => {
      cancelled = true;
    };
  }, [selectedTaskId, pendingApprovalRequests, refreshTick, transcript.complete, approvalPreviewRetry]);

  function currentState() {
    const snapshot = transcriptRef.current;
    if (!transcriptTaskKey || transcriptTaskKeyRef.current !== transcriptTaskKey ||
        snapshot?.taskKey !== transcriptTaskKey || snapshot.state.task !== selectedTaskId) return null;
    return snapshot.state.complete ? snapshot.state : null;
  }

  function hasApproval(turn: string, request: string) {
    return (currentState()?.approvals ?? []).some(
      (card) => card.task === selectedTaskId && card.turnId === turn &&
        card.request === request && !!card.callId,
    );
  }

  // 决定入口的二次门控（issue #227）：卡片按钮/快捷键/文字审批之外，
  // 发出 allow 前再按当前卡片与预览状态核对一次，预览未就绪不放行。
  function approvalAllowBlockedFor(request: string) {
    const card = (currentState()?.approvals ?? []).find(
      (approval) => approval.task === selectedTaskId && approval.request === request,
    );
    if (!card) return true;
    return approvalAllowBlocked(approvalPreviewState(card, approvalPreview, approvalPreviewFetch));
  }

  function memoryTask(turnId: string) {
    if (!selectedTaskId || !transcriptTaskKey) throw '任务已切换';
    if (!currentState()?.rows.some((row) => row.kind === 'memory' && row.turnId === turnId)) {
      throw '记忆建议已失效';
    }
    return selectedTaskId;
  }

  const rows = {
    async onSkillFeedback(activation: number, useful: boolean) {
      if (!selectedTaskId || !currentState()?.rows.some(
        (row) => row.kind === 'skill' && row.activation === activation,
      )) return false;
      await api.skillFeedback(selectedTaskId, activation, useful);
      if (transcriptTaskKeyRef.current === transcriptTaskKey) await refreshAll(false);
      return true;
    },
    async onReadMemory(turnId: string, project: boolean) {
      return api.memory(memoryTask(turnId), project);
    },
    async onResolveMemory(turnId: string, save: MemorySave | null) {
      await api.resolveMemoryCandidate(memoryTask(turnId), turnId, save);
      if (transcriptTaskKeyRef.current === transcriptTaskKey) await refreshAll(false);
    },
  };

  return {
    transcript,
    loadedKey: transcript.complete ? transcriptTaskKey : null,
    approvalPreview,
    approvalPreviewFetch,
    onRetryApprovalPreview: () => setApprovalPreviewRetry((count) => count + 1),
    approvalAllowBlockedFor,
    hasApproval,
    rows,
  };
}
