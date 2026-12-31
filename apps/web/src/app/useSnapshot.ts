import { useCallback, useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { api } from '../lib/api';
import { RevisionPoller, RevisionPollWatch } from '../lib/connectionWatch';
import { retainedTaskSelection, type SnapshotStatus } from '../lib/taskNavigation';
import { sessionDraftScope } from '../lib/sessionHandoff';
import type { Snapshot } from '../lib/types';
import { createSnapshotRefresh, SnapshotRevision } from './snapshotRefresh';

export type Workspace = ReturnType<typeof useSnapshot>;

export function useSnapshot() {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const env = snapshot?.environment ?? null;
  const tasks = snapshot?.tasks ?? [];
  const [selectedRepoId, setSelectedRepoId] = useState<string | null>(null);
  const [selectedEngineId, setSelectedEngineId] = useState('vela-builtin');
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [inboxStatus, setInboxStatus] = useState<'loading' | 'ready' | 'unavailable'>('loading');
  const [revisions] = useState(() => new SnapshotRevision());
  // 最近一次快照刷新结果：选中任务不在列表时区分载入中与载入失败（issue #102）。
  const [snapshotStatus, setSnapshotStatus] = useState<SnapshotStatus>('loading');

  const [syncError, setSyncError] = useState('');
  const [notice, setNotice] = useState<{ message: string; refresh: boolean } | null>(null);
  const setError = useCallback((message: string) => {
    setNotice(message ? { message, refresh: false } : null);
  }, []);

  const [refresh] = useState(() => createSnapshotRefresh(
    api.snapshot,
    (next) => {
      const { environment, repositories, tasks: taskList, engines: engineList } = next;
      setSnapshot(current => current && JSON.stringify(current) === JSON.stringify(next) ? current : next);
      setSnapshotStatus(environment.disconnected ? 'failed' : 'ready');
      setInboxStatus(environment.disconnected ? 'unavailable' : 'ready');
      setSelectedTaskId((current) =>
        retainedTaskSelection(current, taskList, environment.disconnected));
      setSelectedRepoId((current) =>
        current && repositories.some((repo) => repo.id === current)
          ? current
          : (repositories[0]?.id ?? null),
      );
      setSelectedEngineId((current) =>
        engineList.some((engine) => engine.id === current)
          ? current
          : (engineList.find((engine) => engine.id === 'vela-builtin')?.id ??
            engineList[0]?.id ??
            'vela-builtin'),
      );
      revisions.advance(environment);
      if (!environment.disconnected) {
        setSyncError('');
        setNotice((current) => current?.refresh ? null : current);
      }
    },
    (cause, reportError) => {
      setSnapshotStatus('failed');
      setInboxStatus('unavailable');
      if (reportError) setNotice({ message: String(cause), refresh: true });
    },
  ));

  const refreshAll = useCallback((reportError = true) => {
    setSnapshotStatus('loading');
    return refresh(reportError);
  }, [refresh]);

  useEffect(() => {
    refreshAll();
    let dispose: (() => void) | null = null;
    let cancelled = false;
    listen<number>('vela://changed', () => {
      if (!cancelled) void refresh();
    })
      .then((unlisten) => {
        // cleanup 先于 Promise resolve 时立即退订，不泄漏监听。
        if (cancelled) unlisten();
        else dispose = unlisten;
      })
      .catch((cause) => {
        if (!cancelled) {
          setSyncError(`实时更新监听失败，界面将靠轮询更新：${String(cause)}`);
        }
      });
    let lastRevision: number | null = null;
    const watch = new RevisionPollWatch();
    // 单飞轮询（issue #149）：上一次 revision 未返回时跳过本轮，
    // WSL 慢操作/读超时期间不在后端堆积请求、挤占用户命令。
    const poller = new RevisionPoller(
      api.revision,
      (revision) => {
        if (cancelled) return;
        const recovering = watch.recordSuccess();
        if (recovering || lastRevision !== revision) {
          lastRevision = revision;
          void refresh();
        }
      },
      (cause) => {
        // 连续失败判定断连后置 unavailable 并提示，不再静默吞掉；
        // 单次抖动不打扰，恢复时由 recordSuccess 触发刷新确认。
        if (cancelled) return;
        const message = watch.recordFailure(cause);
        if (message) {
          setInboxStatus('unavailable');
          setSyncError(message);
        }
      },
    );
    const timer = window.setInterval(() => {
      void poller.tick();
    }, 1200);
    return () => {
      cancelled = true;
      dispose?.();
      window.clearInterval(timer);
    };
  }, [refreshAll, refresh]);
  const reloadInbox = useCallback(() => {
    setInboxStatus('loading');
    void refreshAll();
  }, [refreshAll]);

  return {
    env, tasks, activities: snapshot?.activities ?? [], repos: snapshot?.repositories ?? [], engines: snapshot?.engines ?? [],
    mcps: snapshot?.mcpServers ?? [], templates: snapshot?.mcpTemplates ?? [],
    bots: snapshot?.bots ?? [], botTasks: snapshot?.botTasks ?? [],
    selectedRepoId, setSelectedRepoId, selectedEngineId, setSelectedEngineId,
    selectedTaskId, setSelectedTaskId, selectedTask: tasks.find((task) => task.id === selectedTaskId) ?? null,
    draftScope: sessionDraftScope(env), revisions, snapshotStatus, inboxStatus, reloadInbox,
    refreshAll, error: notice?.message ?? '', setError, syncError, setSyncError,
  };
}
