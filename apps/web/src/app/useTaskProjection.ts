import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { api } from '../lib/api';
import {
  approvalAllowBlocked, approvalPreviewState,
  type ApprovalPreview, type ApprovalPreviewFetch,
} from '../lib/approval';
import { sessionDraftScope } from '../lib/sessionHandoff';
import type { Approval, MemorySave } from '../lib/types';
import { TaskStream } from './taskStream';
import type { Workspace } from './useSnapshot';

interface Preview {
  cards: Approval[];
  status: ApprovalPreviewFetch;
  content: ApprovalPreview | null;
}

export function useTaskProjection({
  selectedTaskId, draftScope, env, revisions, setError, refreshAll,
}: Pick<Workspace, 'selectedTaskId' | 'draftScope' | 'env' | 'revisions' | 'setError' | 'refreshAll'>) {
  const taskId = draftScope ? selectedTaskId : null;
  const generation = env?.generation;
  const stream = useMemo(() => new TaskStream(taskId, api.events), [taskId, draftScope, generation]);
  const current = useRef<TaskStream | null>(null);
  const [error, report] = useState('');
  const approvals = useSyncExternalStore(stream.subscribe, stream.approvals);
  const turns = useSyncExternalStore(stream.subscribe, stream.candidates);
  // False while a cold history is still paging/retrying; gates actionable rows
  // and text approvals until the backend has no further events (issue #314).
  const complete = useSyncExternalStore(stream.subscribe, stream.complete);

  useLayoutEffect(() => {
    current.current = stream;
    report('');
    const unsubscribe = revisions.subscribe(environment => {
      if (sessionDraftScope(environment) === draftScope && environment.generation === generation) {
        void stream.refresh(report);
      }
    });
    void stream.refresh(report);
    return () => {
      current.current = null;
      unsubscribe();
      stream.stop();
    };
  }, [stream, revisions, draftScope, generation]);

  useEffect(() => {
    if (!taskId || !turns?.length) return;
    let cancelled = false;
    for (const turn of turns) {
      api.memoryCandidate(taskId, turn).then(text => {
        if (!cancelled && current.current === stream) stream.updateMemory(turn, text);
      }).catch(cause => {
        if (!cancelled && current.current === stream) setError(String(cause));
      });
    }
    return () => { cancelled = true; };
  }, [taskId, stream, turns, setError]);

  const [preview, setPreview] = useState<Preview | null>(null);
  const [retry, setRetry] = useState(0);
  const approvalPreview = preview?.cards === approvals ? preview.content : null;
  const approvalPreviewFetch = preview?.cards === approvals ? preview.status : 'loading';
  useEffect(() => {
    setPreview(null);
    if (!taskId || !approvals?.some(card => card.detail)) return;
    let cancelled = false;
    api.pendingApproval(taskId).then(pending => {
      if (cancelled || current.current !== stream) return;
      const card = approvals.find(item => item.request === pending?.request);
      const content = card && pending?.task === taskId && pending.detail?.preview !== undefined &&
        pending.detail.sha256 === card.detail?.sha256
        ? {
            task: pending.task, request: pending.request,
            sha256: pending.detail.sha256, preview: pending.detail.preview,
          }
        : null;
      setPreview({ cards: approvals, status: 'settled', content });
    }).catch(() => {
      if (!cancelled && current.current === stream) {
        setPreview({ cards: approvals, status: 'failed', content: null });
      }
    });
    return () => { cancelled = true; };
  }, [taskId, stream, approvals, retry]);

  function currentState() {
    return current.current === stream && complete ? stream.snapshot() : null;
  }

  function hasApproval(turn: string, request: string) {
    return !!currentState()?.approvals.some(
      card => card.task === taskId && card.turnId === turn && card.request === request && !!card.callId,
    );
  }

  function approvalAllowBlockedFor(request: string) {
    const cards = currentState()?.approvals;
    const card = cards?.find(item => item.task === taskId && item.request === request);
    return !card || cards !== approvals ||
      approvalAllowBlocked(approvalPreviewState(card, approvalPreview, approvalPreviewFetch));
  }

  function memoryTask(turnId: string) {
    if (!taskId || current.current !== stream) throw '任务已切换';
    if (!currentState()?.rows.some(row => row.kind === 'memory' && row.turnId === turnId)) {
      throw '记忆建议已失效';
    }
    return taskId;
  }

  const rows = {
    async onSkillFeedback(activation: number, useful: boolean) {
      if (!taskId || !currentState()?.rows.some(
        row => row.kind === 'skill' && row.activation === activation,
      )) return false;
      await api.skillFeedback(taskId, activation, useful);
      if (current.current === stream) await refreshAll(false);
      return true;
    },
    async onReadMemory(turnId: string, project: boolean) {
      return api.memory(memoryTask(turnId), project);
    },
    async onResolveMemory(turnId: string, save: MemorySave | null) {
      await api.resolveMemoryCandidate(memoryTask(turnId), turnId, save);
      if (current.current === stream) await refreshAll(false);
    },
  };

  return {
    stream, approvals, error, complete,
    loadedKey: approvals && taskId ? JSON.stringify([draftScope, taskId]) : null,
    approvalPreview, approvalPreviewFetch,
    onRetryApprovalPreview: () => setRetry(count => count + 1),
    approvalAllowBlockedFor, hasApproval, rows,
  };
}
