import { useCallback, useEffect, useRef, useState } from 'react';
import { ChevronRight } from 'lucide-react';
import { api } from '../lib/api';
import type {
  EnvironmentInfo,
  SkillInstallPreview,
  SkillPreview,
  SkillStatus,
  Task,
} from '../lib/types';
import { Badge } from './ui/badge';
import { Button } from './ui/button';

type InstallTarget = SkillInstallPreview['target'];

/** 人话总大小：小于 1 KiB 显示字节，其余保留一位小数（issue #254）。 */
export function formatSkillBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 1024) {
    return `${Math.max(0, Math.trunc(bytes) || 0)} 字节`;
  }
  const units = ['KiB', 'MiB', 'GiB'];
  let value = bytes / 1024;
  let unit = units[0];
  for (const next of units.slice(1)) {
    if (value < 1024) break;
    value /= 1024;
    unit = next;
  }
  return `${value.toFixed(1)} ${unit}`;
}

interface SkillNotice {
  error: boolean;
  text: string;
}

export interface SkillsSettingsModel {
  task: Task | null;
  items: SkillStatus[];
  loading: boolean;
  loaded: boolean;
  error: string | null;
  notice: SkillNotice | null;
  busy: boolean;
  expanded: Record<string, boolean>;
  trustPreview: { name: string; preview: SkillPreview } | null;
  installPreview: { name: string; preview: SkillInstallPreview } | null;
  installTargets: Record<string, InstallTarget>;
  refresh: () => void;
  toggleExpanded: (name: string) => void;
  setGlobalEnabled: (name: string, enabled: boolean) => void;
  setRepoOverride: (name: string, enabled: boolean | null) => void;
  previewTrust: (name: string) => void;
  cancelTrustPreview: () => void;
  confirmTrust: (name: string, digest: string) => void;
  revokeTrust: (name: string) => void;
  setInstallTarget: (name: string, target: InstallTarget) => void;
  previewInstall: (name: string, target: InstallTarget) => void;
  cancelInstallPreview: () => void;
  confirmInstall: (name: string, preview: SkillInstallPreview) => void;
  generate: () => void;
}

export function useSkillsSettings(
  env: EnvironmentInfo | null,
  task: Task | null,
  active: boolean,
  onChanged: () => void,
): SkillsSettingsModel {
  const envHome = env?.home ?? '';
  const envEnvironment = env?.environment ?? '';
  const taskId = task?.id ?? null;
  const scopeKey = `${envHome}|${envEnvironment}|${taskId ?? ''}`;
  const [items, setItems] = useState<SkillStatus[]>([]);
  const [loading, setLoading] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<SkillNotice | null>(null);
  const [busy, setBusy] = useState(false);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [trustPreview, setTrustPreview] = useState<{ name: string; preview: SkillPreview } | null>(null);
  const [installPreview, setInstallPreview] = useState<{ name: string; preview: SkillInstallPreview } | null>(null);
  const [installTargets, setInstallTargets] = useState<Record<string, InstallTarget>>({});
  const installTargetsRef = useRef(installTargets);
  installTargetsRef.current = installTargets;

  const scopeRef = useRef(scopeKey);
  scopeRef.current = scopeKey;
  const activeRef = useRef(active);
  activeRef.current = active;
  const requestRef = useRef(0);
  const actionRef = useRef(0);
  const busyRef = useRef(false);
  const previousScope = useRef<string | null>(null);
  const onChangedRef = useRef(onChanged);
  onChangedRef.current = onChanged;

  const loadSkills = useCallback(async () => {
    if (!activeRef.current) return;
    const scope = scopeRef.current;
    const request = ++requestRef.current;
    setLoading(true);
    setError(null);
    try {
      const next = await api.skills(taskId);
      if (requestRef.current !== request || scopeRef.current !== scope || !activeRef.current) return;
      setItems(next);
      setLoaded(true);
    } catch (caught) {
      if (requestRef.current !== request || scopeRef.current !== scope || !activeRef.current) return;
      setError(String(caught));
    } finally {
      if (requestRef.current === request && scopeRef.current === scope) setLoading(false);
    }
  }, [taskId]);

  useEffect(() => {
    if (previousScope.current === scopeKey) return;
    previousScope.current = scopeKey;
    requestRef.current++;
    actionRef.current++;
    busyRef.current = false;
    setItems([]);
    setLoaded(false);
    setLoading(false);
    setError(null);
    setNotice(null);
    setBusy(false);
    setExpanded({});
    setTrustPreview(null);
    setInstallPreview(null);
  }, [scopeKey]);

  useEffect(() => {
    if (active) return;
    requestRef.current++;
    actionRef.current++;
    busyRef.current = false;
    setLoading(false);
    setBusy(false);
    setNotice(null);
    setTrustPreview(null);
    setInstallPreview(null);
  }, [active]);

  useEffect(() => {
    if (!active) return;
    void loadSkills();
  }, [active, scopeKey, loadSkills]);

  const runAction = useCallback(
    async (action: (isCurrent: () => boolean) => Promise<string | null>) => {
      if (busyRef.current) return;
      const scope = scopeRef.current;
      const token = ++actionRef.current;
      busyRef.current = true;
      setBusy(true);
      setNotice(null);
      const isCurrent = () =>
        token === actionRef.current && scopeRef.current === scope && activeRef.current;
      try {
        const text = await action(isCurrent);
        if (!isCurrent()) return;
        await loadSkills();
        if (!isCurrent()) return;
        onChangedRef.current();
        if (text) setNotice({ error: false, text });
      } catch (caught) {
        if (!isCurrent()) return;
        setNotice({ error: true, text: String(caught) });
        await loadSkills();
      } finally {
        if (actionRef.current === token) {
          busyRef.current = false;
          setBusy(false);
        }
      }
    },
    [loadSkills],
  );

  const runPreview = useCallback(
    async (load: (isCurrent: () => boolean) => Promise<void>) => {
      if (busyRef.current) return;
      const scope = scopeRef.current;
      const token = ++actionRef.current;
      busyRef.current = true;
      setBusy(true);
      setNotice(null);
      const isCurrent = () =>
        token === actionRef.current && scopeRef.current === scope && activeRef.current;
      try {
        await load(isCurrent);
      } catch (caught) {
        if (!isCurrent()) return;
        setNotice({ error: true, text: String(caught) });
      } finally {
        if (actionRef.current === token) {
          busyRef.current = false;
          setBusy(false);
        }
      }
    },
    [],
  );

  const refresh = useCallback(() => {
    if (!activeRef.current) return;
    void loadSkills();
  }, [loadSkills]);

  const toggleExpanded = useCallback((name: string) => {
    setExpanded((current) => ({ ...current, [name]: !current[name] }));
  }, []);

  const setGlobalEnabled = useCallback(
    (name: string, enabled: boolean) => {
      void runAction(async () => {
        await api.setSkillEnabled(null, name, enabled);
        return null;
      });
    },
    [runAction],
  );

  const setRepoOverride = useCallback(
    (name: string, enabled: boolean | null) => {
      if (!taskId) return;
      void runAction(async () => {
        await api.setSkillEnabled(taskId, name, enabled);
        return null;
      });
    },
    [taskId, runAction],
  );

  const previewTrust = useCallback(
    (name: string) => {
      void runPreview(async (isCurrent) => {
        setTrustPreview(null);
        const preview = await api.previewSkill(name);
        if (!isCurrent()) return;
        setTrustPreview({ name, preview });
      });
    },
    [runPreview],
  );

  const cancelTrustPreview = useCallback(() => setTrustPreview(null), []);

  const confirmTrust = useCallback(
    (name: string, digest: string) => {
      if (!taskId) return;
      void runAction(async (isCurrent) => {
        await api.trustSkill(taskId, name, digest);
        if (isCurrent()) setTrustPreview(null);
        return '已信任';
      });
    },
    [taskId, runAction],
  );

  const revokeTrust = useCallback(
    (name: string) => {
      if (!taskId) return;
      void runAction(async () => {
        await api.trustSkill(taskId, name, null);
        return '已撤销信任';
      });
    },
    [taskId, runAction],
  );

  const setInstallTarget = useCallback((name: string, target: InstallTarget) => {
    installTargetsRef.current = { ...installTargetsRef.current, [name]: target };
    setInstallTargets(installTargetsRef.current);
    setInstallPreview((current) => (current?.name === name ? null : current));
  }, []);

  const previewInstall = useCallback(
    (name: string, target: InstallTarget) => {
      if (!taskId) return;
      void runPreview(async (isCurrent) => {
        setInstallPreview(null);
        const preview = await api.previewSkillInstall(taskId, name, target);
        if (!isCurrent() || (installTargetsRef.current[name] ?? 'agents') !== target) return;
        setInstallPreview({ name, preview });
      });
    },
    [taskId, runPreview],
  );

  const cancelInstallPreview = useCallback(() => setInstallPreview(null), []);

  const confirmInstall = useCallback(
    (name: string, preview: SkillInstallPreview) => {
      if (!taskId) return;
      void runAction(async (isCurrent) => {
        const result = await api.installSkill(taskId, preview);
        if (isCurrent()) setInstallPreview(null);
        return result === 'alreadyInstalled' ? '已安装相同版本' : '已复制';
      });
    },
    [taskId, runAction],
  );

  const generate = useCallback(() => {
    void runAction(async () => {
      await api.generateSkill();
      return '已生成内置技能';
    });
  }, [runAction]);

  return {
    task,
    items,
    loading,
    loaded,
    error,
    notice,
    busy,
    expanded,
    trustPreview,
    installPreview,
    installTargets,
    refresh,
    toggleExpanded,
    setGlobalEnabled,
    setRepoOverride,
    previewTrust,
    cancelTrustPreview,
    confirmTrust,
    revokeTrust,
    setInstallTarget,
    previewInstall,
    cancelInstallPreview,
    confirmInstall,
    generate,
  };
}

export function SettingsSkillsPanel({
  model,
  busy: dialogBusy,
}: {
  model: SkillsSettingsModel;
  busy: boolean;
}) {
  const { task, items, loading, loaded, error, notice, busy, refresh, generate } = model;
  const disabled = busy || dialogBusy;

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <Button size="sm" variant="secondary" disabled={disabled || loading} onClick={refresh}>
          刷新
        </Button>
        <Button size="sm" variant="secondary" disabled={disabled} onClick={generate}>
          生成内置技能
        </Button>
        {!task && <span className="text-xs text-muted-foreground">选择会话后可设置仓库授权与安装。</span>}
      </div>
      {notice && (
        <div
          role={notice.error ? 'alert' : 'status'}
          className={`break-words text-xs ${notice.error ? 'text-danger' : 'text-muted-foreground'}`}
        >
          {notice.text}
        </div>
      )}
      {error && (
        <div role="alert" className="break-words text-xs text-danger">
          {error}
        </div>
      )}
      {loading && !loaded ? (
        <div className="py-8 text-center text-xs text-muted-foreground">正在读取技能…</div>
      ) : items.length === 0 ? (
        loaded && !error ? (
          <div className="py-8 text-center text-xs text-muted-foreground">还没有技能。</div>
        ) : null
      ) : (
        <div className="space-y-2">
          {items.map((skill) => (
            <SkillRow key={skill.name} model={model} disabled={disabled} skill={skill} />
          ))}
        </div>
      )}
    </div>
  );
}

function SkillRow({
  model,
  disabled,
  skill,
}: {
  model: SkillsSettingsModel;
  disabled: boolean;
  skill: SkillStatus;
}) {
  const {
    task,
    expanded,
    trustPreview,
    installPreview,
    installTargets,
    toggleExpanded,
    setGlobalEnabled,
    setRepoOverride,
    previewTrust,
    cancelTrustPreview,
    confirmTrust,
    revokeTrust,
    setInstallTarget,
    previewInstall,
    cancelInstallPreview,
    confirmInstall,
  } = model;
  const open = !!expanded[skill.name];
  const trust = trustPreview?.name === skill.name ? trustPreview.preview : null;
  const install = installPreview?.name === skill.name ? installPreview.preview : null;
  const target = installTargets[skill.name] ?? 'agents';
  const version = skill.version || '未标版本';
  const feedback =
    skill.feedbackCount === 0 ? '暂无反馈' : `${skill.usefulCount} / ${skill.feedbackCount}`;
  const overrideValue =
    skill.overrideEnabled === null ? 'inherit' : skill.overrideEnabled ? 'enabled' : 'disabled';
  const status = skill.externalOnly
    ? { label: '仅供外部安装', variant: 'outline' as const }
    : !skill.valid
      ? { label: '无效', variant: 'danger' as const }
      : !skill.enabled
        ? { label: '已禁用', variant: 'outline' as const }
          : !skill.trusted
            ? { label: '未信任', variant: 'warning' as const }
            : { label: '已启用', variant: 'success' as const };
  const installBlockedReason = !skill.valid
    ? '技能无效，无法安装'
    : !skill.trusted
      ? '当前仓库未信任此技能，请先信任后安装'
      : null;

  return (
    <div
      data-testid="skill-row"
      data-skill-name={skill.name}
      className="rounded-[var(--radius-md)] border border-border bg-card p-2.5 text-xs"
    >
      <div className="flex items-center gap-2">
        <button
          type="button"
          aria-expanded={open}
          aria-label={`${open ? '收起' : '展开'} ${skill.name}`}
          onClick={() => toggleExpanded(skill.name)}
          className="rounded-[var(--radius-xs)] p-0.5 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground active:bg-active"
        >
          <ChevronRight
            size={14}
            strokeWidth={1.5}
            className={`transition-transform duration-150 ease-press motion-reduce:transition-none ${open ? 'rotate-90' : ''}`}
          />
        </button>
        <span className="font-medium">{skill.name}</span>
        <span className="text-muted-foreground">{version}</span>
        <Badge variant={status.variant}>{status.label}</Badge>
      </div>
      {open && (
        <div className="mt-2 space-y-2 border-l border-border pl-3">
          {skill.description && <div className="text-muted-foreground">{skill.description}</div>}
          <div className="text-muted-foreground">来源：{skill.source}</div>
          <div className="break-all font-mono text-[11px] text-muted-foreground">{skill.path}</div>
          {skill.reason && <div className="break-words text-danger">{skill.reason}</div>}
          <div className="text-muted-foreground">
            触发 {skill.triggers} 次 · {feedback}
          </div>
          {skill.disableModelInvocation && <div className="text-muted-foreground">仅显式调用</div>}
          {!skill.externalOnly && (
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
              <label className="inline-flex items-center gap-1.5">
                <input
                  type="checkbox"
                  aria-label={`启用技能 ${skill.name}`}
                  checked={skill.globalEnabled}
                  disabled={disabled}
                  onChange={(event) => setGlobalEnabled(skill.name, event.target.checked)}
                />
                全局启用
              </label>
              <label className="inline-flex items-center gap-1.5">
                仓库
                <select
                  aria-label={`仓库启用 ${skill.name}`}
                  value={overrideValue}
                  disabled={disabled || !task}
                  onChange={(event) => {
                    const value = event.target.value;
                    setRepoOverride(skill.name, value === 'inherit' ? null : value === 'enabled');
                  }}
                  className="h-7 rounded-[var(--radius-xs)] border border-border-strong bg-card px-1.5 text-xs outline-none focus:border-focus/60 focus:ring-4 focus:ring-focus/12 disabled:opacity-50"
                >
                  <option value="inherit">跟随全局</option>
                  <option value="enabled">启用</option>
                  <option value="disabled">禁用</option>
                </select>
              </label>
            </div>
          )}
          {!task ? (
            <div className="text-muted-foreground">选择会话后可设置仓库授权与安装。</div>
          ) : (
            <>
              {!skill.externalOnly && (
                <div className="space-y-2">
                  <div className="flex flex-wrap items-center gap-2">
                    {skill.trusted ? (
                      <>
                        <Badge variant="success">已信任</Badge>
                        <Button
                          size="sm"
                          variant="ghost"
                          aria-label={`撤销信任 ${skill.name}`}
                          disabled={disabled}
                          onClick={() => revokeTrust(skill.name)}
                        >
                          撤销信任
                        </Button>
                      </>
                    ) : (
                      <Button
                        size="sm"
                        variant="secondary"
                        aria-label={`信任技能 ${skill.name}`}
                        disabled={disabled}
                        onClick={() => previewTrust(skill.name)}
                      >
                        预览信任
                      </Button>
                    )}
                  </div>
                  {trust && (
                    <div className="rounded-[var(--radius-xs)] border border-border bg-subtle p-2.5">
                      <div className="font-medium">授权预览</div>
                      <div className="mt-1">版本：{trust.version || '未标版本'}</div>
                      <div>来源：{trust.source}</div>
                      <div className="mt-1">信任仅作用于当前仓库（{task.repo}），不会影响其他仓库。</div>
                      <div className="break-all font-mono text-[11px] text-muted-foreground">
                        摘要：{trust.digest}
                      </div>
                      <div className="mt-1">文件（{trust.files.length}，共 {formatSkillBytes(trust.totalBytes)}）</div>
                      <ul className="mt-1 max-h-28 space-y-0.5 overflow-auto font-mono text-[11px] text-muted-foreground">
                        {trust.files.map((file) => (
                          <li key={file} className="break-all">
                            {file}
                          </li>
                        ))}
                      </ul>
                      <div className="mt-1 text-muted-foreground">
                        仅包含以上文件，其他文件不会读取或安装
                      </div>
                      <div className="mt-2 flex gap-1.5">
                        <Button
                          size="sm"
                          disabled={disabled}
                          onClick={() => confirmTrust(skill.name, trust.digest)}
                        >
                          确认信任
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          aria-label={`取消信任 ${skill.name}`}
                          disabled={disabled}
                          onClick={cancelTrustPreview}
                        >
                          取消
                        </Button>
                      </div>
                    </div>
                  )}
                </div>
              )}
              <div className="space-y-2">
                <div className="flex flex-wrap items-center gap-2">
                  <label className="inline-flex items-center gap-1.5">
                    安装目标
                    <select
                      aria-label={`安装目标 ${skill.name}`}
                      value={target}
                      onChange={(event) =>
                        setInstallTarget(skill.name, event.target.value as InstallTarget)
                      }
                      className="h-7 rounded-[var(--radius-xs)] border border-border-strong bg-card px-1.5 text-xs outline-none focus:border-focus/60 focus:ring-4 focus:ring-focus/12 disabled:opacity-50"
                    >
                      <option value="agents">Codex</option>
                      <option value="claude">Claude Code</option>
                    </select>
                  </label>
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={disabled || installBlockedReason !== null}
                    onClick={() => previewInstall(skill.name, target)}
                  >
                    预览安装
                  </Button>
                </div>
                {installBlockedReason && (
                  <div className="text-muted-foreground">{installBlockedReason}</div>
                )}
                {install && (
                  <div className="rounded-[var(--radius-xs)] border border-border bg-subtle p-2.5">
                    <div className="font-medium">安装预览</div>
                    <div className="mt-1">版本：{install.version || '未标版本'}</div>
                    <div>来源：{install.source}</div>
                    <div>文件数：{install.files.length}，共 {formatSkillBytes(install.totalBytes)}</div>
                    <div className="break-all font-mono text-[11px] text-muted-foreground">
                      目标：{install.destination}
                    </div>
                    <ul className="mt-1 max-h-28 space-y-0.5 overflow-auto font-mono text-[11px] text-muted-foreground">
                      {install.files.map((file) => (
                        <li key={file} className="break-all">
                          {file}
                        </li>
                      ))}
                    </ul>
                    <div className="mt-1 text-muted-foreground">所有项目可用，撤销信任不会删除副本</div>
                    <div className="mt-2 flex gap-1.5">
                      <Button
                        size="sm"
                        disabled={disabled || installBlockedReason !== null}
                        onClick={() => confirmInstall(skill.name, install)}
                      >
                        确认安装
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={`取消安装 ${skill.name}`}
                        disabled={disabled}
                        onClick={cancelInstallPreview}
                      >
                        取消
                      </Button>
                    </div>
                  </div>
                )}
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}
