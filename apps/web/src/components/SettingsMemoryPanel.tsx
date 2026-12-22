import { useCallback, useEffect, useRef, useState } from 'react';
import { api } from '../lib/api';
import type { EnvironmentInfo, MemoryStatus, Task } from '../lib/types';
import { Button } from './ui/button';
import { Textarea } from './ui/input';

interface MemoryNotice {
  error: boolean;
  text: string;
}

export interface MemoryScopeState {
  status: MemoryStatus | null;
  statusLoading: boolean;
  enabled: boolean | null;
  toggling: boolean;
  text: string;
  expected: string;
  loaded: boolean;
  oversized: boolean;
  loading: boolean;
  reloading: boolean;
  saving: boolean;
  conflict: boolean;
  notice: MemoryNotice | null;
}

export interface MemorySettingsModel {
  task: Task | null;
  project: boolean;
  setProject: (project: boolean) => void;
  scope: MemoryScopeState | null;
  toggleEnabled: (enabled: boolean) => void;
  setDraft: (text: string) => void;
  save: () => void;
  reload: () => void;
}

const MEMORY_WARNING_BYTES = 12 * 1024;
const MEMORY_LIMIT_BYTES = 16 * 1024;
const CONFLICT_TEXT = '记忆已在别处修改，请重新加载';

function scopeKey(envHome: string, envEnvironment: string, taskId: string, project: boolean) {
  return `${envHome}|${envEnvironment}|${taskId}|${project ? 'project' : 'personal'}`;
}

function utf8Bytes(text: string) {
  return new TextEncoder().encode(text).length;
}

export function useMemorySettings(
  env: EnvironmentInfo | null,
  task: Task | null,
  open: boolean,
  onChanged: () => void,
): MemorySettingsModel {
  const envHome = env?.home ?? '';
  const envEnvironment = env?.environment ?? '';
  const taskId = task?.id ?? null;
  const [project, setProject] = useState(false);
  const [scopes, setScopes] = useState<Record<string, MemoryScopeState>>({});
  const scopesRef = useRef(scopes);
  scopesRef.current = scopes;
  const generations = useRef<Record<string, number>>({});
  const statusGenerations = useRef<Record<string, number>>({});
  const onChangedRef = useRef(onChanged);
  onChangedRef.current = onChanged;

  const setScope = useCallback(
    (key: string, updater: (scope: MemoryScopeState) => MemoryScopeState) => {
      setScopes((current) => {
        const existing = current[key];
        if (!existing) return current;
        return { ...current, [key]: updater(existing) };
      });
    },
    [],
  );

  const updateScope = useCallback(
    (
      key: string,
      patch: Partial<MemoryScopeState> | ((scope: MemoryScopeState) => Partial<MemoryScopeState>),
    ) => {
      setScope(key, (scope) => ({
        ...scope,
        ...(typeof patch === 'function' ? patch(scope) : patch),
      }));
    },
    [setScope],
  );

  const clearStatusLoading = useCallback(
    (key: string) => {
      if (!statusGenerations.current[key]) return;
      statusGenerations.current[key] = 0;
      updateScope(key, { statusLoading: false });
    },
    [updateScope],
  );

  const settleStatusLoading = useCallback(
    (key: string, generation: number) => {
      if (statusGenerations.current[key] !== generation) return;
      statusGenerations.current[key] = 0;
      updateScope(key, { statusLoading: false });
    },
    [updateScope],
  );

  const loadFull = useCallback(
    async (key: string, targetTask: string, targetProject: boolean) => {
      const generation = (generations.current[key] ?? 0) + 1;
      generations.current[key] = generation;
      clearStatusLoading(key);
      setScope(key, (scope) => ({
        ...scope,
        loading: !scope.loaded,
        reloading: scope.loaded,
        statusLoading: false,
        notice: null,
      }));
      try {
        const [status, enabled] = await Promise.all([
          api.memoryStatus(targetTask, targetProject),
          api.memoryEnabled(targetTask),
        ]);
        if (generations.current[key] !== generation) return;
        if (status.oversized) {
          setScope(key, (scope) => ({
            ...scope,
            status,
            enabled,
            oversized: true,
            loaded: false,
            loading: false,
            reloading: false,
            statusLoading: false,
            conflict: false,
          }));
          return;
        }
        let text: string;
        try {
          text = await api.memory(targetTask, targetProject);
        } catch (error) {
          const latest = await api.memoryStatus(targetTask, targetProject).catch(() => null);
          if (generations.current[key] !== generation) return;
          if (latest?.oversized) {
            setScope(key, (scope) => ({
              ...scope,
              status: latest,
              enabled,
              oversized: true,
              loaded: false,
              loading: false,
              reloading: false,
              statusLoading: false,
              conflict: false,
            }));
            return;
          }
          throw error;
        }
        if (generations.current[key] !== generation) return;
        setScope(key, (scope) => ({
          ...scope,
          status,
          enabled,
          oversized: false,
          loaded: true,
          text,
          expected: text,
          loading: false,
          reloading: false,
          statusLoading: false,
          conflict: false,
          notice: null,
        }));
      } catch (error) {
        if (generations.current[key] !== generation) return;
        updateScope(key, {
          loading: false,
          reloading: false,
          statusLoading: false,
          notice: { error: true, text: String(error) },
        });
      }
    },
    [setScope, updateScope, clearStatusLoading],
  );

  const refreshStatus = useCallback(
    async (key: string, targetTask: string, targetProject: boolean) => {
      const existing = scopesRef.current[key];
      if (existing && (existing.loading || existing.reloading)) return;
      const generation = (generations.current[key] ?? 0) + 1;
      generations.current[key] = generation;
      statusGenerations.current[key] = generation;
      updateScope(key, { statusLoading: true });
      try {
        const [status, enabled] = await Promise.all([
          api.memoryStatus(targetTask, targetProject),
          api.memoryEnabled(targetTask),
        ]);
        if (generations.current[key] !== generation) {
          settleStatusLoading(key, generation);
          return;
        }
        statusGenerations.current[key] = 0;
        updateScope(key, (scope) => ({
          status,
          statusLoading: false,
          oversized: scope.oversized || status.oversized,
          ...(scope.toggling ? {} : { enabled }),
        }));
      } catch (error) {
        if (generations.current[key] !== generation) {
          settleStatusLoading(key, generation);
          return;
        }
        statusGenerations.current[key] = 0;
        updateScope(key, {
          statusLoading: false,
          notice: { error: true, text: String(error) },
        });
      }
    },
    [updateScope, settleStatusLoading],
  );

  const activeKey = open && taskId ? scopeKey(envHome, envEnvironment, taskId, project) : null;

  useEffect(() => {
    for (const key of Object.keys(statusGenerations.current)) {
      if (key === activeKey || !statusGenerations.current[key]) continue;
      statusGenerations.current[key] = 0;
      generations.current[key] = (generations.current[key] ?? 0) + 1;
      updateScope(key, { statusLoading: false });
    }
  }, [activeKey, updateScope]);

  useEffect(
    () => () => {
      for (const key of Object.keys(statusGenerations.current)) {
        if (!statusGenerations.current[key]) continue;
        statusGenerations.current[key] = 0;
        generations.current[key] = (generations.current[key] ?? 0) + 1;
      }
    },
    [],
  );

  useEffect(() => {
    if (!activeKey || !taskId) return;
    const existing = scopesRef.current[activeKey];
    if (!existing) {
      setScopes((current) =>
        current[activeKey]
          ? current
          : {
              ...current,
              [activeKey]: {
                status: null,
                statusLoading: false,
                enabled: null,
                toggling: false,
                text: '',
                expected: '',
                loaded: false,
                oversized: false,
                loading: true,
                reloading: false,
                saving: false,
                conflict: false,
                notice: null,
              },
            },
      );
      void loadFull(activeKey, taskId, project);
      return;
    }
    if (existing.conflict || existing.text !== existing.expected) {
      void refreshStatus(activeKey, taskId, project);
      return;
    }
    if (!existing.loaded && !existing.oversized) {
      if (!existing.loading && !existing.reloading) void loadFull(activeKey, taskId, project);
      return;
    }
    if (existing.oversized) {
      void refreshStatus(activeKey, taskId, project);
      return;
    }
    if (!existing.loading && !existing.reloading) void loadFull(activeKey, taskId, project);
  }, [activeKey, taskId, project, loadFull, refreshStatus]);

  const toggleEnabled = useCallback(
    (enabled: boolean) => {
      if (!taskId) return;
      const key = scopeKey(envHome, envEnvironment, taskId, project);
      const existing = scopesRef.current[key];
      if (
        !existing ||
        existing.toggling ||
        existing.enabled === null ||
        existing.loading ||
        existing.reloading ||
        existing.saving
      ) {
        return;
      }
      generations.current[key] = (generations.current[key] ?? 0) + 1;
      clearStatusLoading(key);
      updateScope(key, { toggling: true, statusLoading: false, notice: null });
      void (async () => {
        try {
          await api.setMemory(taskId, enabled);
          updateScope(key, { enabled, toggling: false });
          onChangedRef.current();
        } catch (error) {
          updateScope(key, { toggling: false, notice: { error: true, text: String(error) } });
        }
      })();
    },
    [envHome, envEnvironment, taskId, project, updateScope],
  );

  const setDraft = useCallback(
    (text: string) => {
      if (!activeKey) return;
      updateScope(activeKey, (scope) => ({
        text,
        notice: scope.conflict ? scope.notice : null,
      }));
    },
    [activeKey, updateScope],
  );

  const save = useCallback(() => {
    if (!taskId) return;
    const key = scopeKey(envHome, envEnvironment, taskId, project);
    const existing = scopesRef.current[key];
    if (!existing) return;
    if (
      existing.saving ||
      existing.conflict ||
      existing.oversized ||
      !existing.loaded ||
      existing.enabled !== true ||
      existing.loading ||
      existing.reloading ||
      existing.toggling ||
      utf8Bytes(existing.text) > MEMORY_LIMIT_BYTES
    ) {
      return;
    }
    const { expected, text } = existing;
    updateScope(key, { saving: true, notice: null });
    void (async () => {
      try {
        await api.saveMemory(taskId, project, expected, text);
        updateScope(key, {
          expected: text,
          saving: false,
          notice: { error: false, text: '已保存' },
        });
        const generation = (generations.current[key] ?? 0) + 1;
        generations.current[key] = generation;
        clearStatusLoading(key);
        try {
          const status = await api.memoryStatus(taskId, project);
          if (generations.current[key] === generation) updateScope(key, { status });
        } catch {
          // Saving already succeeded; a stale status line does not undo it.
        }
        onChangedRef.current();
      } catch (error) {
        const message = String(error);
        if (message.includes(CONFLICT_TEXT)) {
          updateScope(key, {
            saving: false,
            conflict: true,
            notice: { error: true, text: CONFLICT_TEXT },
          });
        } else {
          updateScope(key, { saving: false, notice: { error: true, text: message } });
        }
      }
    })();
  }, [envHome, envEnvironment, taskId, project, updateScope]);

  const reload = useCallback(() => {
    if (!taskId) return;
    const key = scopeKey(envHome, envEnvironment, taskId, project);
    const existing = scopesRef.current[key];
    if (!existing || existing.loading || existing.reloading || existing.saving || existing.toggling) return;
    void loadFull(key, taskId, project);
  }, [envHome, envEnvironment, taskId, project, loadFull]);

  return {
    task,
    project,
    setProject,
    scope: activeKey ? scopes[activeKey] ?? null : null,
    toggleEnabled,
    setDraft,
    save,
    reload,
  };
}

export function SettingsMemoryPanel({
  model,
  busy,
}: {
  model: MemorySettingsModel;
  busy: boolean;
}) {
  const { task, project, setProject, scope, toggleEnabled, setDraft, save, reload } = model;

  if (!task) {
    return (
      <div className="py-8 text-center text-xs text-muted-foreground">先选中一个会话，再编辑记忆。</div>
    );
  }

  const enabled = scope?.enabled ?? false;
  const knownEnabled = scope?.enabled !== null && scope?.enabled !== undefined;
  const oversized = scope?.oversized ?? false;
  const draft = scope?.text ?? '';
  const bytes = utf8Bytes(draft);
  const entries = draft.split(/\r?\n/).filter((line) => line.trim().length > 0).length;
  const overLimit = bytes > MEMORY_LIMIT_BYTES;
  const warning = bytes >= MEMORY_WARNING_BYTES;
  const loadingBody = !scope || (scope.loading && !scope.loaded);
  const saving = scope?.saving ?? false;
  const reloading = scope?.reloading ?? false;
  const loading = scope?.loading ?? false;
  const toggling = scope?.toggling ?? false;
  const statusLoading = scope?.statusLoading ?? false;
  const conflict = scope?.conflict ?? false;
  const loaded = scope?.loaded ?? false;
  const reloadDisabled = busy || !scope || loading || reloading || saving || toggling;
  const saveDisabled =
    busy ||
    !scope ||
    !knownEnabled ||
    !enabled ||
    oversized ||
    !loaded ||
    loading ||
    reloading ||
    saving ||
    toggling ||
    statusLoading ||
    conflict ||
    overLimit;

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs">
        <label className="inline-flex items-center gap-1.5">
          <input
            type="checkbox"
            checked={enabled}
            disabled={busy || toggling || !knownEnabled || loading || reloading || saving}
            onChange={(event) => toggleEnabled(event.target.checked)}
          />
          为此会话启用记忆注入
        </label>
        <label className="inline-flex items-center gap-1.5">
          <input
            type="checkbox"
            checked={project}
            onChange={(event) => setProject(event.target.checked)}
          />
          编辑项目记忆
        </label>
        <Button
          size="sm"
          variant="ghost"
          className="ml-auto"
          disabled={reloadDisabled}
          onClick={reload}
        >
          重新加载
        </Button>
      </div>

      {scope?.status && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
          <span data-testid="memory-location">来源：<span className="break-all font-mono text-foreground">{scope.status.location}</span></span>
          {!oversized && (
            <span data-testid="memory-stats">
              字节数：{bytes} · 非空行：{entries}
            </span>
          )}
        </div>
      )}

      {!oversized && warning && (
        <div data-testid="memory-warning" role="status" className="text-xs text-accent-foreground">
          {overLimit ? '记忆超过 16 KiB，无法保存' : '记忆接近 16 KiB 上限，请整理'}
        </div>
      )}

      {scope?.notice && (
        <div
          role={scope.notice.error ? 'alert' : 'status'}
          className={`break-words text-xs ${scope.notice.error ? 'text-danger' : 'text-muted-foreground'}`}
        >
          {scope.notice.text}
        </div>
      )}

      {oversized ? (
        <div
          data-testid="memory-oversized"
          role="alert"
          className="rounded-[var(--radius-md)] border border-border bg-subtle p-3 text-xs text-danger"
        >
          记忆超过 16 KiB，请在文件中整理后重新加载
        </div>
      ) : loadingBody ? (
        <div className="py-8 text-center text-xs text-muted-foreground">正在读取记忆…</div>
      ) : !loaded ? (
        scope?.notice ? null : (
          <div className="text-xs text-muted-foreground">记忆未读取，请重新加载。</div>
        )
      ) : (
        <>
          {!enabled && <div className="text-xs text-muted-foreground">记忆已关闭，开启后可保存。</div>}
          <Textarea
            aria-label="记忆内容"
            value={draft}
            readOnly={saving || reloading}
            onChange={(event) => setDraft(event.target.value)}
            className="min-h-[220px] font-mono text-xs"
            placeholder="记忆内容"
          />
          <Button size="sm" disabled={saveDisabled} onClick={save}>
            保存记忆
          </Button>
        </>
      )}
    </div>
  );
}
