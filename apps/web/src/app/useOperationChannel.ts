import { useCallback, useRef, useState, useSyncExternalStore } from 'react';
import { api } from '../lib/api';
import { approvalTextChoice } from '../lib/approval';
import { refreshUnconfirmedMessage, retryRefreshOnly, runOperationThenRefresh } from '../lib/operationSync';
import { OperationGate } from '../lib/operationFlight';
import { syncProvidersForWsl } from '../lib/providerSync';
import { handoffTargets as sameProjectHandoffTargets, sessionDraftKey, SessionDraftStore, type HandoffPlacement } from '../lib/sessionHandoff';
import type { Workspace } from './useSnapshot';
import type { useTaskProjection } from './useTaskProjection';

export type OperationChannel = ReturnType<typeof useOperationChannel>;

export function useOperationChannel({ refreshAll, setError, setSyncError, selectedTask, draftScope, inboxStatus }: Workspace) {
  const [busy, setBusy] = useState(false);
  // 同步防重入门：busy state 的禁用要等重渲染，连点时以此为准（issue #90）。
  const [operationGate] = useState(() => new OperationGate());
  const [lockedApprovals, setLockedApprovals] = useState<ReadonlySet<string>>(new Set());
  const [lifecycleBusy, setLifecycleBusy] = useState(false);
  const lifecycleFlight = useRef(false);
  const [lifecycleError, setLifecycleError] = useState<{key: string; text: string; refresh: boolean} | null>(null);
  const composeKey = draftScope && selectedTask ? sessionDraftKey(draftScope, selectedTask) : null;
  const inlineReviewScope = composeKey && selectedTask ? JSON.stringify([composeKey, selectedTask.path]) : null;
  const lifecycleAvailable = !!inlineReviewScope && inboxStatus === 'ready' && !busy && !lifecycleBusy;
  const currentLifecycleError = lifecycleError?.key === inlineReviewScope ? lifecycleError : null;

  async function changeLifecycle(action: 'sleep' | 'wake' | 'refresh') {
    const key = inlineReviewScope;
    if (!key || !selectedTask || operationGate.busy || lifecycleFlight.current) return;
    if (action === 'refresh') {
      if (!currentLifecycleError?.refresh) return;
    } else if (!lifecycleAvailable) {
      return;
    }
    lifecycleFlight.current = true;
    setLifecycleBusy(true);
    setLifecycleError(null);
    try {
      if (action === 'sleep') await api.sleep(selectedTask.id);
      if (action === 'wake') await api.wake(selectedTask.id);
      if ((await refreshAll(false)).status === 'failed') {
        setLifecycleError({key, text:'暂时无法确认任务状态。请重新读取任务。', refresh:true});
      }
    } catch (cause) {
      setLifecycleError({key, text: String(cause), refresh:false});
    } finally {
      lifecycleFlight.current = false;
      setLifecycleBusy(false);
    }
  }

  // 单飞：已有操作（或休眠/唤醒）在飞时并发调用直接被拒绝并返回 false，
  // 不排队、不重发；只有占用通道的操作才能在 finally 清掉 busy，
  // 不会出现先结束者提前解锁、另一操作仍在飞的情况（issue #90）。
  const run = useCallback(
    async (action: () => Promise<void>, after?: () => void) => {
      if (lifecycleFlight.current || !operationGate.tryBegin()) return false;
      setBusy(true);
      try {
        const outcome = await runOperationThenRefresh(action, after, () => refreshAll(false));
        if (outcome.status === 'action-failed') {
          setError(String(outcome.cause));
          return false;
        }
        setError('');
        if (outcome.status === 'refresh-unconfirmed') {
          setSyncError(refreshUnconfirmedMessage(outcome.cause));
        }
        // refreshed 时不在此清除 syncError：成功刷新已在 refreshAll 内清除，
        // 此后再出现的提示属于更新的操作，旧请求的完成事件不得清掉它。
        return true;
      } finally {
        operationGate.end();
        setBusy(false);
      }
    },
    [operationGate, refreshAll, setError, setSyncError],
  );

  const retrySyncRefresh = useCallback(async () => {
    if (lifecycleFlight.current || !operationGate.tryBegin()) return;
    setBusy(true);
    try {
      const outcome = await retryRefreshOnly(() => refreshAll(false));
      // refreshed 时提示已由 refreshAll 在成功当刻清除，不在此重复清除，
      // 以免清掉更新操作刚产生的提示。
      if (outcome.status === 'failed') {
        setSyncError(refreshUnconfirmedMessage(outcome.cause));
      }
      // superseded：保留提示，更新请求的成功刷新会清除它。
    } finally {
      operationGate.end();
      setBusy(false);
    }
  }, [operationGate, refreshAll, setSyncError]);

  // 审批决定发出即锁定该 request：成功后即使刷新未确认、旧卡仍在，
  // 也不得再发第二次决定；失败或调用被拒（返回 false）时解锁允许重试。
  const runApproval = useCallback((request: string, action: () => Promise<void>, after?: () => void) => {
    if (!operationGate.tryLockApproval(request)) return false;
    setLockedApprovals(operationGate.lockedApprovalRequests());
    void run(action, after).then((sent) => {
      if (sent) return;
      operationGate.unlockApproval(request);
      setLockedApprovals(operationGate.lockedApprovalRequests());
    });
    return true;
  }, [operationGate, run]);

  return {
    busy, run, retrySyncRefresh, inlineReviewScope,
    lifecycle: {
      lifecycleAvailable, lifecycleError: currentLifecycleError?.text,
      onRefreshLifecycle: currentLifecycleError?.refresh && !lifecycleBusy ? () => void changeLifecycle('refresh') : undefined,
      onSleep: () => void changeLifecycle('sleep'),
      onWake: () => void changeLifecycle('wake'),
    },
    lifecycleBusy, lockedApprovals, runApproval, composeKey,
  };
}

export function useTaskOperations(
  { selectedTask, tasks, draftScope, inboxStatus, setError }: Workspace,
  channel: OperationChannel,
  {
    hasApproval, approvalPreview, approvalPreviewFetch, onRetryApprovalPreview,
    approvalAllowBlockedFor,
  }: ReturnType<typeof useTaskProjection>,
  navigateSession: (id: string | null, knownRepo?: string) => void,
) {
  const { busy, lifecycleBusy, lockedApprovals, runApproval, composeKey, run } = channel;
  const [sessionDrafts] = useState(() => new SessionDraftStore());
  useSyncExternalStore(sessionDrafts.subscribe, sessionDrafts.snapshot);
  if (!selectedTask) return null;

  const composer = sessionDrafts.read(composeKey);
  const draftAvailable = composeKey !== null;
  const handoffAvailable = draftAvailable && inboxStatus === 'ready';
  const reviewPlacement = composeKey && handoffAvailable && !busy
    ? {
      revision: composer.revision,
      hasText: composer.text !== '',
      apply: (revision: number, text: string, append: boolean) => sessionDrafts.placeReview(composeKey, revision, text, append),
    }
    : undefined;
  const targets = handoffAvailable ? sameProjectHandoffTargets(selectedTask, tasks) : [];
  const readHandoffTarget = (id: string) => {
    const task = targets.find((candidate) => candidate.id === id);
    if (!draftScope || !task) return null;
    const draft = sessionDrafts.read(sessionDraftKey(draftScope, task));
    return { revision: draft.revision, hasText: draft.text !== '' };
  };

  const applyHandoff = ({targetId, text, revision, append}: HandoffPlacement) => {
    const target = targets.find((candidate) => candidate.id === targetId);
    if (!draftScope || !target || busy) return false;
    if (!sessionDrafts.placeHandoff(sessionDraftKey(draftScope, target), revision, text, append)) return false;
    navigateSession(targetId, target.repo);
    return true;
  };

  function onApprovalText(turn: string, request: string, text: string) {
    if (!composeKey || busy || lifecycleBusy || !selectedTask) return;
    const current = sessionDrafts.read(composeKey);
    if (selectedTask.engine !== 'vela-builtin' || !hasApproval(turn, request) ||
        !current.approvalReply || current.text !== text || current.revision !== composer.revision) {
      setError('审批已失效');
      return;
    }
    // 文字审批与卡片同一门控：预览未就绪时不能盲批允许，拒绝不受影响（issue #227）。
    const choice = approvalTextChoice(text);
    if (choice && choice !== 'deny' && approvalAllowBlockedFor(request)) {
      setError('内容预览还没加载好，暂时不能允许；可以等预览出来，或先拒绝');
      return;
    }
    const accepted = runApproval(
      request,
      () => api.decideBuiltinChat(selectedTask.id, turn, request, text),
      () => sessionDrafts.clearIfUnchanged(composeKey, current.revision),
    );
    if (!accepted) setError('审批已失效');
  }

  function onSend(text: string, mode: 'prompt' | 'steer' | 'queue') {
    if (!composeKey || busy || !selectedTask) return;
    const current = sessionDrafts.read(composeKey);
    if (current.text.trim() !== text) return;
    void run(
      async () => {
        await syncProvidersForWsl();
        if (mode === 'prompt') {
          await api.prompt(selectedTask.id, text);
        } else if (mode === 'steer') {
          await api.steer(selectedTask.id, text);
        } else {
          await api.queue(selectedTask.id, text);
        }
      },
      () => sessionDrafts.clearIfUnchanged(composeKey, current.revision),
    );
  }

  return {
    composeKey, reviewPlacement,
    draft: {
      text: composer.text, draftAvailable, draftRevision: composer.revision,
      undoHandoffAvailable: composer.beforeHandoff !== undefined,
      undoReviewAvailable: composer.beforeReview !== undefined,
      approvalReply: !!composer.approvalReply,
      onChangeText: (text: string, reply: boolean) => composeKey ? sessionDrafts.set(composeKey, text, reply) : 0,
      onUndoHandoff: () => { if (composeKey) sessionDrafts.undoHandoff(composeKey); },
      onUndoReview: () => { if (composeKey) sessionDrafts.undoReview(composeKey); },
      handoffAvailable, handoffTargets: targets, readHandoffTarget, onApplyHandoff: applyHandoff,
      onSend,
    },
    approval: {
      lockedApprovals,
      approvalPreview, approvalPreviewFetch, onRetryApprovalPreview, onApprovalText,
      onDecide: (request: string, choice: string) => {
        // 预览未就绪时 allow 不发出（issue #227）；拒绝照常。
        if (choice !== 'deny' && approvalAllowBlockedFor(request)) {
          setError('内容预览还没加载好，暂时不能允许；可以等预览出来，或先拒绝');
          return;
        }
        runApproval(request, () => api.decide(request, choice));
      },
    },
    onStop: () => run(() => api.stop(selectedTask.id)),
    onArchive: () => run(() => api.archive(selectedTask.id), () => navigateSession(null)),
  };
}
