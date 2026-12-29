import { useCallback, useEffect, useRef, useState } from 'react';
import { api } from '../lib/api';
import { buildEngineSetup, hasMatchingEngine, type EngineSetup } from '../lib/engineSetup';
import { runSettingsAction } from '../lib/settingsAction';
import {
  doctorEnvironmentIdentity,
  doctorReportView,
  sameDoctorEnvironment,
  type DoctorEnvironmentIdentity,
  type DoctorReportView,
} from '../lib/doctorReport';
import {
  applyPolicyLoad,
  applyPolicyLoadFailure,
  beginPolicyLoad,
  removePolicyFromList,
  showEmptyPolicies,
  visiblePolicies,
  type PolicyListState,
} from '../lib/policyList';
import type {
  Engine,
  EnvironmentInfo,
  McpServer,
  McpTemplate,
  Task,
} from '../lib/types';
import type { MaterialMode, ThemeMode } from '../lib/appearance';
import { cn } from '../lib/utils';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from './ui/dialog';
import { Input } from './ui/input';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs';
import { SettingsMemoryPanel, useMemorySettings } from './SettingsMemoryPanel';
import { SettingsProvidersPanel } from './SettingsProvidersPanel';
import { SettingsSkillsPanel, useSkillsSettings } from './SettingsSkillsPanel';

interface SettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  env: EnvironmentInfo | null;
  engines: Engine[];
  mcps: McpServer[];
  templates: McpTemplate[];
  selectedTask: Task | null;
  onChanged: () => void;
  theme?: ThemeMode;
  material?: MaterialMode;
  onThemeChange?: (mode: ThemeMode) => void;
  onMaterialChange?: (mode: MaterialMode) => void;
}

const statusVariant = (status: string) =>
  status === 'verified' ? ('success' as const) : status === 'failed' ? ('danger' as const) : ('outline' as const);

export function SettingsDialog({
  open,
  onOpenChange,
  env,
  engines,
  mcps,
  templates,
  selectedTask,
  onChanged,
  theme = 'system',
  material = 'glass',
  onThemeChange,
  onMaterialChange,
}: SettingsDialogProps) {
  const [errorMessage, setErrorMessage] = useState('');
  const [policyList, setPolicyList] = useState<PolicyListState | null>(null);
  const policyLoadTicket = useRef(0);
  const policyEnvRef = useRef('');
  const [engineName, setEngineName] = useState('');
  const [engineCommand, setEngineCommand] = useState('');
  const [engineArgs, setEngineArgs] = useState<{ id: number; value: string }[]>([]);
  const nextEngineArgId = useRef(0);
  // 设置页操作同步防重入：busy 是 React state，连点可能赶在重渲染禁用按钮前
  // 发出第二次调用；run 与引擎操作共用同一标记，同一时刻只允许一个在飞。
  const settingsAction = useRef(false);
  const [uncertainEngine, setUncertainEngine] = useState<EngineSetup | null>(null);
  const [engineNotice, setEngineNotice] = useState<{ error: boolean; text: string } | null>(null);
  const [policyPattern, setPolicyPattern] = useState('');
  const [policyDecision, setPolicyDecision] = useState('Ask');
  const [policyReason, setPolicyReason] = useState('');

  // 体检报告连同起始环境身份（名+代次）一起存：展示与清除都按身份
  // 判断，A→B→A 切回同名环境时旧报告也不会冒充当前结论。
  const [doctor, setDoctor] = useState<{
    identity: DoctorEnvironmentIdentity;
    view: DoctorReportView;
  } | null>(null);
  const doctorEnvRef = useRef<DoctorEnvironmentIdentity>(
    doctorEnvironmentIdentity(env),
  );
  const [busy, setBusy] = useState(false);
  const [tab, setTab] = useState('engines');
  const memoryModel = useMemorySettings(env, selectedTask, open, onChanged);
  const skillsModel = useSkillsSettings(env, selectedTask, open && tab === 'skills', onChanged);

  // 策略列表绑定当前环境：请求票据 + 环境守卫双重拦截，
  // 环境切换后旧环境的迟到响应不得覆盖新环境列表。
  const loadPolicies = useCallback(async (reset = false) => {
    const environment = policyEnvRef.current;
    const ticket = ++policyLoadTicket.current;
    setPolicyList((prev) => beginPolicyLoad(prev, environment, reset));
    try {
      const policies = await api.policies();
      if (ticket !== policyLoadTicket.current) return;
      setPolicyList((prev) => applyPolicyLoad(prev, environment, policies));
    } catch (error) {
      if (ticket !== policyLoadTicket.current) return;
      setPolicyList((prev) =>
        applyPolicyLoadFailure(prev, environment, String(error)),
      );
    }
  }, []);

  useEffect(() => {
    if (open) setTab('engines');
  }, [open]);

  const policyEnvironment = env?.environment ?? '';
  const policyGeneration =
    typeof env?.generation === 'number' && Number.isFinite(env.generation)
      ? env.generation
      : null;
  const doctorIdentity: DoctorEnvironmentIdentity = {
    environment: policyEnvironment,
    generation: policyGeneration,
  };
  // 渲染期就按身份过滤：即使快照轮询没采到中间态、effect 还没跑，
  // 代次对不上的旧报告也不会先闪一帧留在界面上。
  const visibleDoctor =
    doctor && sameDoctorEnvironment(doctor.identity, doctorIdentity)
      ? doctor.view
      : null;

  useEffect(() => {
    policyEnvRef.current = policyEnvironment;
    doctorEnvRef.current = {
      environment: policyEnvironment,
      generation: policyGeneration,
    };
    // 环境切换（含 A→B→A 切回同名、同发行版重连等代次变化）后，
    // 旧环境的体检报告不得留在界面上冒充当前结论（issue #152）。
    setDoctor(null);
  }, [policyEnvironment, policyGeneration]);

  useEffect(() => {
    if (!open) return;
    setErrorMessage('');
    loadPolicies(true);
  }, [open, loadPolicies, policyEnvironment]);

  const run = async (action: () => Promise<void>) => {
    if (settingsAction.current) return;
    settingsAction.current = true;
    try {
      // 无论成败都刷新：操作可能部分成功（如添加成功、探测失败），
      // 不刷新会掩盖已生效变更，用户重试可能重复添加（issue #127）。
      await runSettingsAction(action, {
        onChanged,
        setError: setErrorMessage,
        setBusy,
      });
    } finally {
      settingsAction.current = false;
    }
  };

  const engineSetup = buildEngineSetup(engineName, engineCommand, engineArgs);
  const engineFormLocked = busy || uncertainEngine !== null;

  const resetEngineDraft = () => {
    setEngineName('');
    setEngineCommand('');
    setEngineArgs([]);
  };

  const runEngineAction = async (action: () => Promise<void>) => {
    if (busy || settingsAction.current) return;
    settingsAction.current = true;
    setBusy(true);
    setEngineNotice(null);
    try {
      await action();
    } catch (error) {
      setEngineNotice({ error: true, text: String(error) });
    } finally {
      settingsAction.current = false;
      setBusy(false);
    }
  };

  const registerEngine = () => {
    if (!engineSetup || engineFormLocked) return;
    void runEngineAction(async () => {
      try {
        await api.addEngine(engineSetup.name, engineSetup.command, engineSetup.args);
      } catch (error) {
        setUncertainEngine(engineSetup);
        setEngineNotice({ error: true, text: `未确认是否保存。请先检查已添加的引擎：${String(error)}` });
        return;
      }
      resetEngineDraft();
      onChanged();
      setEngineNotice({ error: false, text: '配置已保存。请在引擎列表中探测。' });
    });
  };

  const reconcileEngine = () => {
    if (!uncertainEngine) return;
    void runEngineAction(async () => {
      const existing = await api.engines();
      const found = hasMatchingEngine(existing, uncertainEngine);
      setUncertainEngine(null);
      onChanged();
      if (found) resetEngineDraft();
      setEngineNotice({
        error: false,
        text: found ? '已找到相同配置，请在列表中探测。' : '列表中没有相同配置。请检查后重新添加。',
      });
    });
  };

  const probeEngine = (id: string) => {
    void runEngineAction(async () => {
      try {
        const engine = await api.probeEngine(id);
        setEngineNotice({
          error: engine.status !== 'verified',
          text: engine.status === 'verified' ? '探测通过。' : engine.reason || '探测未通过，可在列表中重试。',
        });
      } catch (error) {
        setEngineNotice({ error: true, text: `未收到探测结果。可以在原配置上重试：${String(error)}` });
      } finally {
        onChanged();
      }
    });
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="h-[min(82vh,680px)] w-[min(92vw,780px)] grid-rows-[auto_1fr]">
        <DialogHeader>
          <DialogTitle>设置</DialogTitle>
          <DialogDescription>提供商、引擎、MCP、审批策略、记忆、技能与环境。</DialogDescription>
          {errorMessage && (
            <div role="alert" className="max-h-20 overflow-auto break-words text-xs text-danger">
              {errorMessage}
            </div>
          )}
        </DialogHeader>
        <Tabs value={tab} onValueChange={setTab} className="flex min-h-0 flex-col">
          <TabsList className="self-start">
            <TabsTrigger value="providers">提供商</TabsTrigger>
            <TabsTrigger value="engines">引擎</TabsTrigger>
            <TabsTrigger value="mcp">MCP</TabsTrigger>
            <TabsTrigger value="policies">审批策略</TabsTrigger>
            <TabsTrigger value="memory">记忆</TabsTrigger>
            <TabsTrigger value="skills">技能</TabsTrigger>
            <TabsTrigger value="environment">环境</TabsTrigger>
            <TabsTrigger value="about">关于</TabsTrigger>
          </TabsList>

          <TabsContent value="providers" className="scrollbar-thin overflow-auto">
            <SettingsProvidersPanel
              busy={busy}
              onBusy={setBusy}
              onChanged={onChanged}
            />
          </TabsContent>

          <TabsContent value="engines" className="scrollbar-thin overflow-auto">
            <div className="space-y-2">
              {engines.filter((engine) => engine.id !== 'mock-acp').map((engine) => (
                <div key={engine.id} className="rounded-[var(--radius-md)] border border-border bg-card p-3 text-xs">
                  <div className="flex items-center gap-2">
                    <span className="font-medium">{engine.name}</span>
                    <Badge variant={statusVariant(engine.status)}>{engine.status}</Badge>
                    {engine.protocol !== null && <Badge variant="outline">ACP {engine.protocol}</Badge>}
                    <div className="ml-auto flex gap-1">
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={busy}
                        aria-label={`探测 ${engine.name}`}
                        onClick={() => probeEngine(engine.id)}
                      >
                        探测
                      </Button>
                      {engine.id !== 'vela-builtin' && (
                        <Button
                          size="sm"
                          variant="ghost"
                          className="text-danger"
                          disabled={busy}
                          onClick={() => run(() => api.removeEngine(engine.id))}
                        >
                          移除
                        </Button>
                      )}
                    </div>
                  </div>
                  {engine.command && (
                    <div className="mt-1 truncate font-mono text-[11px] text-muted-foreground">
                      {engine.command}
                    </div>
                  )}
                  {engine.args.length > 0 && (
                    <details className="mt-1 text-muted-foreground">
                      <summary>参数（{engine.args.length}）</summary>
                      <pre className="mt-1 whitespace-pre-wrap break-all">{JSON.stringify(engine.args, null, 2)}</pre>
                    </details>
                  )}
                  {engine.reason && <div className="mt-1 text-muted-foreground">{engine.reason}</div>}
                </div>
              ))}
            </div>
            <div className="mt-4 rounded-[var(--radius-md)] border border-border bg-subtle p-3">
              <div className="mb-2 text-xs font-medium">添加外部 ACP 引擎</div>
              <div className="grid grid-cols-2 gap-2">
                <Input aria-label="引擎名称" placeholder="名称" value={engineName} disabled={engineFormLocked} onChange={(e) => setEngineName(e.target.value)} />
                <Input
                  aria-label="可执行文件"
                  placeholder="C:\Tools\adapter.exe"
                  value={engineCommand}
                  disabled={engineFormLocked}
                  onChange={(e) => setEngineCommand(e.target.value)}
                />
              </div>
              {engineArgs.length > 0 && (
                <div className="mt-2 space-y-2">
                  {engineArgs.map((arg, index) => (
                    <div key={arg.id} className="flex items-center gap-2">
                      <Input
                        aria-label={`参数 ${index + 1}`}
                        placeholder="留空会传入空参数"
                        value={arg.value}
                        disabled={engineFormLocked}
                        onChange={(event) => {
                          const value = event.currentTarget.value;
                          setEngineArgs((rows) => rows.map((row) => row.id === arg.id ? { ...row, value } : row));
                        }}
                      />
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={`移除参数 ${index + 1}`}
                        disabled={engineFormLocked}
                        onClick={() => setEngineArgs((rows) => rows.filter((row) => row.id !== arg.id))}
                      >
                        移除
                      </Button>
                    </div>
                  ))}
                </div>
              )}
              <div className="mt-2 flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={engineFormLocked}
                  onClick={() => {
                    const id = nextEngineArgId.current++;
                    setEngineArgs((rows) => [...rows, { id, value: '' }]);
                  }}
                >
                  添加一个参数
                </Button>
                {uncertainEngine ? (
                  <Button size="sm" disabled={busy} onClick={reconcileEngine}>检查引擎列表</Button>
                ) : (
                  <Button size="sm" disabled={!engineSetup || busy} onClick={registerEngine}>添加配置</Button>
                )}
              </div>
              {engineNotice && (
                <div role={engineNotice.error ? 'alert' : 'status'} className={`mt-2 break-words text-xs ${engineNotice.error ? 'text-danger' : 'text-muted-foreground'}`}>
                  {engineNotice.text}
                </div>
              )}
            </div>
          </TabsContent>

          <TabsContent value="mcp" className="scrollbar-thin overflow-auto">
            <div className="space-y-2">
              {mcps.map((server) => (
                <div key={server.id} className="rounded-[var(--radius-md)] border border-border bg-card p-3 text-xs">
                  <div className="flex items-center gap-2">
                    <span className="font-medium">{server.name}</span>
                    <Badge variant={statusVariant(server.status)}>{server.status}</Badge>
                    {server.protocol && <Badge variant="outline">MCP {server.protocol}</Badge>}
                    <div className="ml-auto flex gap-1">
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={busy}
                        onClick={() => run(async () => void (await api.probeMcp(server.id)))}
                      >
                        探测
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        className="text-danger"
                        disabled={busy}
                        onClick={() => run(() => api.removeMcp(server.id))}
                      >
                        移除
                      </Button>
                    </div>
                  </div>
                  {server.reason && <div className="mt-1 text-muted-foreground">{server.reason}</div>}
                </div>
              ))}
              {mcps.length === 0 && (
                <div className="py-4 text-center text-xs text-muted-foreground">还没有 MCP 服务器。</div>
              )}
            </div>
            <div className="mt-4 rounded-[var(--radius-md)] border border-border bg-subtle p-3">
              <div className="mb-2 text-xs font-medium">从模板添加</div>
              <div className="space-y-1.5">
                {templates.map((template) => (
                  <div key={template.preset} className="flex items-center gap-2 text-xs">
                    <span className="font-medium">{template.name}</span>
                    <span className="truncate text-muted-foreground">{template.note}</span>
                    <Button
                      size="sm"
                      variant="secondary"
                      className="ml-auto"
                      disabled={busy}
                      onClick={() =>
                        run(async () => {
                          const id = await api.addMcpTemplate(template.preset);
                          await api.probeMcp(id);
                        })
                      }
                    >
                      添加并探测
                    </Button>
                  </div>
                ))}
              </div>
            </div>
          </TabsContent>

          <TabsContent value="policies" className="scrollbar-thin overflow-auto">
            <div className="space-y-2">
              {policyList?.environment === policyEnvironment &&
                policyList.status === 'failed' && (
                  <div role="alert" className="flex items-center gap-2 text-xs text-danger">
                    <span className="break-words">
                      策略列表刷新失败：{policyList.error}
                    </span>
                    <Button
                      size="sm"
                      variant="secondary"
                      className="ml-auto shrink-0"
                      disabled={busy}
                      onClick={() => loadPolicies()}
                    >
                      重新加载
                    </Button>
                  </div>
                )}
              {(visiblePolicies(policyList, policyEnvironment) ?? []).map((policy) => (
                <div key={policy.id} className="flex items-center gap-2 rounded-[var(--radius-md)] border border-border bg-card p-2.5 text-xs">
                  <Badge
                    variant={
                      policy.decision === 'Deny'
                        ? 'danger'
                        : policy.decision === 'Allow'
                          ? 'success'
                          : 'warning'
                    }
                  >
                    {policy.decision}
                  </Badge>
                  <span className="font-mono">{policy.pattern}</span>
                  <span className="truncate text-muted-foreground">{policy.reason}</span>
                  {policy.legacyReview && (
                    <span className="shrink-0 text-danger">
                      旧版策略待复核：已改为每次确认，确认无误后删除并重新添加即可恢复免审
                    </span>
                  )}
                  <Button
                    size="sm"
                    variant="ghost"
                    className="ml-auto text-danger"
                    disabled={busy}
                    onClick={() =>
                      run(async () => {
                        await api.removePolicy(policy.id);
                        // 后端已确认删除：先本地移除，再重读校验，
                        // 不让已删除策略继续冒充当前审批边界。
                        setPolicyList((prev) =>
                          removePolicyFromList(prev, policyEnvironment, policy.id),
                        );
                        await loadPolicies();
                      })
                    }
                  >
                    移除
                  </Button>
                </div>
              ))}
              {showEmptyPolicies(policyList, policyEnvironment) && (
                <div className="py-4 text-center text-xs text-muted-foreground">还没有全局策略。</div>
              )}
              {(visiblePolicies(policyList, policyEnvironment) === null ||
                (policyList?.environment === policyEnvironment &&
                  policyList.status === 'loading' &&
                  policyList.policies.length === 0)) && (
                <div className="py-4 text-center text-xs text-muted-foreground">正在加载策略…</div>
              )}
            </div>
            <div className="mt-4 grid grid-cols-[1fr_110px_1fr_auto] gap-2 rounded-[var(--radius-md)] border border-border bg-subtle p-3">
              <Input
                placeholder="动作模式，如 mcp:prompt_send:*"
                value={policyPattern}
                onChange={(e) => setPolicyPattern(e.target.value)}
              />
              <select
                value={policyDecision}
                onChange={(e) => setPolicyDecision(e.target.value)}
                className="h-9 rounded-[var(--radius-sm)] border border-border bg-card px-2 text-xs outline-none"
              >
                <option>Allow</option>
                <option>Ask</option>
                <option>Deny</option>
              </select>
              <Input placeholder="原因" value={policyReason} onChange={(e) => setPolicyReason(e.target.value)} />
              <Button
                size="sm"
                disabled={busy || !policyPattern.trim() || !policyReason.trim()}
                onClick={() =>
                  run(async () => {
                    await api.setPolicy(policyPattern.trim(), policyDecision, policyReason.trim());
                    setPolicyPattern('');
                    setPolicyReason('');
                    await loadPolicies();
                  })
                }
              >
                添加
              </Button>
            </div>
            <p className="mt-2 text-xs text-muted-foreground">
              动作模式：* 通配任意字符，? 通配单个字符，其余按字面匹配（大小写敏感）。
            </p>
          </TabsContent>

          <TabsContent value="memory" className="scrollbar-thin overflow-auto">
            <SettingsMemoryPanel model={memoryModel} busy={busy} />
          </TabsContent>

          <TabsContent value="skills" className="scrollbar-thin overflow-auto">
            <SettingsSkillsPanel model={skillsModel} busy={busy} />
          </TabsContent>

          <TabsContent value="environment" className="scrollbar-thin overflow-auto">
            <div className="rounded-[var(--radius-md)] border border-border bg-card p-3 text-xs">
              <div className="flex items-center gap-2">
                <span className="font-medium">当前环境</span>
                <Badge variant="outline">
                  {env?.environment ? `WSL · ${env.environment}` : 'Windows 本地'}
                </Badge>
                {env?.environment && (
                  <Button
                    size="sm"
                    variant="secondary"
                    className="ml-auto"
                    disabled={busy}
                    onClick={() => run(() => api.useLocal())}
                  >
                    切回本地
                  </Button>
                )}
              </div>
              {env?.mcpError && (
                <div className="mt-2 text-danger">MCP 写入通道不可用：{env.mcpError}</div>
              )}
            </div>
            <div className="mt-3 space-y-2">
              <div className="text-xs font-medium text-muted-foreground">WSL 发行版</div>
              {(env?.distros ?? []).map((distro) => (
                <div key={distro} className="flex items-center gap-2 rounded-[var(--radius-md)] border border-border bg-card p-2.5 text-xs">
                  <span>{distro}</span>
                  <div className="ml-auto flex gap-1">
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={busy}
                      onClick={() => run(() => api.connectWsl(distro, false))}
                    >
                      连接
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => run(() => api.connectWsl(distro, true))}
                    >
                      安装核心并连接
                    </Button>
                  </div>
                </div>
              ))}
              {env?.distroError ? (
                <div role="alert" className="text-xs text-danger">{env.distroError}</div>
              ) : env?.distros.length === 0 && (
                <div className="text-xs text-muted-foreground">未发现可用的 WSL 发行版。</div>
              )}
            </div>
          </TabsContent>

          <TabsContent value="about" className="scrollbar-thin space-y-3 overflow-auto">
            {(onThemeChange || onMaterialChange) && (
              <div className="rounded-[var(--radius-md)] border border-border bg-card p-3.5 text-xs">
                <div className="mb-2.5 text-[13px] font-medium text-foreground">外观</div>
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-muted-foreground">主题</span>
                  <div className="glass-track inline-flex p-[2px]">
                    {([
                      ['system', '跟随系统'],
                      ['light', '浅色'],
                      ['dark', '深色'],
                    ] as const).map(([value, label]) => (
                      <button
                        key={value}
                        type="button"
                        onClick={() => onThemeChange?.(value)}
                        className={cn(
                          'h-6 rounded-full px-2.5 text-[12px] font-medium transition-colors duration-150',
                          theme === value ? 'glass-thumb text-foreground' : 'text-muted-foreground hover:text-foreground',
                        )}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>
                <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2">
                  <span className="text-muted-foreground">材质</span>
                  <div className="glass-track inline-flex p-[2px]">
                    {([
                      ['glass', '玻璃'],
                      ['reduced', '减弱透明'],
                    ] as const).map(([value, label]) => (
                      <button
                        key={value}
                        type="button"
                        onClick={() => onMaterialChange?.(value)}
                        className={cn(
                          'h-6 rounded-full px-2.5 text-[12px] font-medium transition-colors duration-150',
                          material === value ? 'glass-thumb text-foreground' : 'text-muted-foreground hover:text-foreground',
                        )}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            )}
            <div className="rounded-[var(--radius-md)] border border-border bg-card p-3 text-xs">
              <div>
                版本：{env?.version ?? 'dev'}
                {env?.channel === 'preview' ? '（尝鲜版）' : ''}
              </div>
              <div className="mt-1 break-all font-mono text-muted-foreground">
                数据目录：{env?.home}
              </div>
              <Button
                size="sm"
                variant="secondary"
                className="mt-3"
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    const identityAtStart = doctorEnvironmentIdentity(env);
                    const report = await api.doctor();
                    // 体检期间切换了环境（含 A→B→A 切回同名、代次已
                    // 变）：迟到报告属于旧代次，直接丢弃。
                    if (!sameDoctorEnvironment(identityAtStart, doctorEnvRef.current))
                      return;
                    setDoctor({
                      identity: identityAtStart,
                      view: doctorReportView(report),
                    });
                  })
                }
              >
                运行环境体检
              </Button>
              {visibleDoctor && (
                <>
                  <div className="mt-3 break-all text-muted-foreground">
                    体检环境：{visibleDoctor.label}
                  </div>
                  <pre className="scrollbar-thin mt-2 max-h-64 overflow-auto rounded bg-subtle p-2 font-mono text-[11px]">
                    {visibleDoctor.text}
                  </pre>
                </>
              )}
            </div>
          </TabsContent>
        </Tabs>
      </DialogContent>
    </Dialog>
  );
}
