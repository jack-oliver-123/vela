import { useEffect, useMemo, useState } from 'react';
import { X } from 'lucide-react';
import { api } from './lib/api';
import { buildAgentTaskLog, pauseLogTasks } from './lib/agentTaskLog';
import { missingTaskView } from './lib/taskNavigation';
import {
  applyAppearance,
  bindWindowFocus,
  readMaterialMode,
  readThemeMode,
  writeMaterialMode,
  writeThemeMode,
  type MaterialMode,
  type ThemeMode,
} from './lib/appearance';
import { useSnapshot } from './app/useSnapshot';
import { useTaskProjection } from './app/useTaskProjection';
import { useSessionNavigation } from './app/useSessionNavigation';
import { useOperationChannel, useTaskOperations } from './app/useOperationChannel';
import { AgentTaskLog } from './components/AgentTaskLog';
import { WindowTitlebar } from './components/layout/WindowTitlebar';
import { ChatView } from './components/ChatView';
import { HomeView } from './components/HomeView';
import { MergeQueueView } from './components/MergeQueueView';
import { ReviewView } from './components/ReviewView';
import { ReviewSplit } from './components/ReviewSplit';
import { SettingsDialog } from './components/SettingsDialog';
import { BotSettingsDialog } from './components/BotSettingsDialog';
import { Sidebar } from './components/Sidebar';
import { AgentObservabilityStack } from './components/AgentObservabilityStack';
import { TaskInbox } from './components/TaskInbox';
import { QuickSwitch } from './components/QuickSwitch';
import { Button } from './components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from './components/ui/dialog';

export default function App() {
  const workspace = useSnapshot();
  const channel = useOperationChannel(workspace);
  const projection = useTaskProjection(workspace);
  const navigation = useSessionNavigation(workspace, channel, projection.loadedKey);
  const actions = useTaskOperations(workspace, channel, projection, navigation.navigateSession);
  const [theme, setTheme] = useState<ThemeMode>(() => readThemeMode());
  const [material, setMaterial] = useState<MaterialMode>(() => readMaterialMode());
  const [isDark, setIsDark] = useState(false);
  const [taskLogOpen, setTaskLogOpen] = useState(false);
  const [mergeQueueOpen, setMergeQueueOpen] = useState(false);
  const [observabilityOpen, setObservabilityOpen] = useState(false);

  const {
    env, repos, tasks, activities, engines, mcps, templates, bots, botTasks, selectedTaskId, selectedTask,
    selectedRepoId, selectedEngineId, setSelectedRepoId, setSelectedEngineId,
    draftScope, refreshAll, inboxStatus, snapshotStatus, revisions, error, setError, syncError, setSyncError,
  } = workspace;
  const { busy, lifecycleBusy, retrySyncRefresh, inlineReviewScope } = channel;
  const { stream, approvals, complete } = projection;
  const { initialPromptFailure, retryInitialPrompt, reviewOpen } = navigation;
  const logItems = useMemo(
    () => buildAgentTaskLog(tasks, activities, engines),
    [tasks, activities, engines],
  );
  const [pauseSummary, setPauseSummary] = useState('');
  const pauseAll = async () => {
    if (!logItems.length) return;
    let failure = '';
    const completed = await channel.run(async () => {
      setPauseSummary('');
      const { paused, ended, failures } = await pauseLogTasks(logItems, api.stop);
      const summary = `已暂停 ${paused} 个任务${ended ? `，${ended} 个已结束` : ''}`;
      if (failures.length) {
        failure = `${summary}，${failures.length} 个暂停失败。${failures.join('。')}`;
      } else {
        setPauseSummary(summary);
      }
    });
    // 部分成功也需要刷新快照，等通道完成刷新并清理旧错误后再报告。
    if (completed && failure) setError(failure);
  };

  // Keep appearance & window focus state synced (Mica inactive fallback + reduced transparency).
  useEffect(() => {
    const query = typeof window.matchMedia === 'function'
      ? window.matchMedia('(prefers-color-scheme: dark)')
      : null;
    const sync = () => setIsDark(applyAppearance(theme, material, Boolean(query?.matches)));
    sync();
    query?.addEventListener?.('change', sync);
    return () => query?.removeEventListener?.('change', sync);
  }, [theme, material]);

  useEffect(() => bindWindowFocus(), []);

  const handleThemeChange = (next: ThemeMode) => {
    setTheme(next);
    writeThemeMode(next);
  };
  const handleMaterialChange = (next: MaterialMode) => {
    setMaterial(next);
    writeMaterialMode(next);
  };
  const handleToggleTheme = () => {
    handleThemeChange(isDark ? 'light' : 'dark');
  };

  return (
    <div className="vela-shell">
      <WindowTitlebar
        env={env}
        repos={repos}
        selectedTask={selectedTask}
        sidebarCollapsed={navigation.sidebar.collapsed}
        reviewOpen={reviewOpen}
        mergeQueueOpen={mergeQueueOpen}
        observabilityOpen={observabilityOpen}
        isDark={isDark}
        onToggleSidebar={navigation.sidebar.onToggle}
        onOpenQuickSwitch={navigation.sidebar.onOpenQuickSwitch}
        onNewSession={navigation.newSession}
        onToggleReview={navigation.toggleReview}
        onToggleMergeQueue={() => setMergeQueueOpen((v) => !v)}
        onToggleObservability={() => setObservabilityOpen((open) => !open)}
        onToggleTheme={handleToggleTheme}
        taskLogOpen={taskLogOpen}
        runningCount={logItems.length}
        onToggleTaskLog={() => {
          setPauseSummary('');
          setTaskLogOpen((value) => !value);
        }}
      />

      <div className="shell-body">
        <Sidebar
          {...navigation.sidebar}
          env={env}
          repos={repos}
          tasks={tasks}
          bots={bots}
          botTasks={botTasks}
          currentRepo={selectedTask?.repo ?? selectedRepoId ?? ''}
          onOpenBotChat={navigation.bots.openBotChat}
          onCreateBot={navigation.bots.openCreate}
          onEditBot={navigation.bots.openEdit}
          selectedTaskId={selectedTaskId}
        />

        <main
          className="canvas-sheet"
          data-home={!selectedTask && !selectedTaskId ? 'true' : undefined}
          data-sidebar-collapsed={navigation.sidebar.collapsed ? 'true' : undefined}
        >
          {mergeQueueOpen ? (
            <MergeQueueView
              repo={selectedTask?.repo ?? selectedRepoId ?? repos[0]?.id ?? ''}
              revisions={revisions}
              busy={busy}
              run={channel.run}
              onOpenTask={(id) => {
                setMergeQueueOpen(false);
                navigation.navigateSession(id);
              }}
              onClose={() => setMergeQueueOpen(false)}
            />
          ) : selectedTask && actions ? (
            <ReviewSplit
              conversation={(
                <div
                  className="flex min-h-0 min-w-0 flex-1 flex-col"
                  data-quick-switch-approval={approvals?.length ? true : undefined}
                >
                  {projection.error && <div role="alert" className="px-4 py-1 text-sm text-danger">{projection.error}</div>}
                  {!complete && (
                    <div role="status" className="shrink-0 border-b border-border px-4 py-1.5 text-center text-xs text-muted-foreground">
                      历史同步中…
                    </div>
                  )}
                  {initialPromptFailure && (
                    <div role="alert" className="flex shrink-0 items-center gap-3 border-b border-danger-border bg-danger-soft px-4 py-2 text-xs text-danger">
                      <span className="min-w-0 flex-1 break-words">会话已创建，首轮未启动：{initialPromptFailure.error}</span>
                      <Button size="sm" disabled={busy} onClick={() => retryInitialPrompt(selectedTask.id, initialPromptFailure.text)}>重试发送</Button>
                    </div>
                  )}
                  <ChatView
                    key={actions.composeKey ?? selectedTask.id}
                    task={selectedTask}
                    stream={stream}
                    approvals={approvals}
                    busy={busy || lifecycleBusy}
                    draft={actions.draft}
                    approval={actions.approval}
                    lifecycle={channel.lifecycle}
                    rows={projection.rows}
                    bots={bots}
                    onDelegate={navigation.bots.delegate}
                    onStop={actions.onStop}
                    onArchive={actions.onArchive}
                    reviewOpen={reviewOpen}
                    onToggleReview={navigation.toggleReview}
                  />
                </div>
              )}
              review={reviewOpen && (
                <ReviewView
                  navigation={navigation.reviewNavigation}
                  key={inlineReviewScope ?? actions.composeKey ?? selectedTask.id}
                  task={selectedTask}
                  stream={stream}
                  inlineScope={inlineReviewScope}
                  reviewPlacement={actions.reviewPlacement}
                  portSource={inboxStatus === 'ready' && env ? (env.environment ? 'remote' : 'local') : 'unavailable'}
                  sync={{ onChanged: () => void refreshAll(), onError: setError }}
                />
              )}
            />
          ) : selectedTaskId ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center text-sm text-muted-foreground">
              {missingTaskView(selectedTaskId, false, snapshotStatus, busy) === 'unavailable' ? (
                <>
                  <p role="alert">无法载入这个会话。它可能已被归档，或当前连接不可用。</p>
                  <div className="flex gap-2">
                    <Button size="sm" disabled={busy} onClick={() => void refreshAll()}>重新载入</Button>
                    <Button size="sm" variant="ghost" onClick={navigation.newSession}>返回首页</Button>
                  </div>
                </>
              ) : (
                <>
                  <p>正在载入会话…</p>
                  <Button size="sm" variant="ghost" onClick={navigation.newSession}>返回首页</Button>
                </>
              )}
            </div>
          ) : (
            <HomeView
              graphStorageScope={env?.home && !env.disconnected ? JSON.stringify([env.home, env.environment]) : undefined}
              repos={repos}
              engines={engines}
              selectedRepoId={selectedRepoId}
              selectedEngineId={selectedEngineId}
              {...navigation.home}
              busy={busy}
              error={error}
              onError={setError}
              onSelectRepo={setSelectedRepoId}
              onSelectEngine={setSelectedEngineId}
            />
          )}
        </main>
      </div>

      <AgentTaskLog
        items={logItems}
        open={taskLogOpen}
        busy={busy || lifecycleBusy}
        pauseSummary={pauseSummary}
        onClose={() => setTaskLogOpen(false)}
        onSelectTask={(id) => {
          navigation.navigateSession(id);
          setTaskLogOpen(false);
        }}
        onNewTask={() => {
          navigation.newSession();
          setTaskLogOpen(false);
        }}
        onPauseAll={pauseAll}
      />

      <BotSettingsDialog
        {...navigation.botDialog}
        bots={bots}
        repos={repos}
        selectedRepoId={selectedRepoId}
        onChanged={() => {
          void refreshAll();
        }}
      />

      <SettingsDialog
        {...navigation.settings}
        env={env}
        engines={engines}
        mcps={mcps}
        templates={templates}
        selectedTask={selectedTask}
        theme={theme}
        material={material}
        onThemeChange={handleThemeChange}
        onMaterialChange={handleMaterialChange}
        onChanged={() => {
          refreshAll();
        }}
      />

      <AgentObservabilityStack
        key={JSON.stringify([draftScope, env?.generation])}
        open={observabilityOpen}
        tasks={tasks}
        selectedTaskId={selectedTaskId}
        scope={draftScope}
        revisions={revisions}
        onClose={() => setObservabilityOpen(false)}
        onSelectTask={(id) => {
          navigation.sidebar.onSelectTask(id);
          setObservabilityOpen(false);
        }}
      />

      <QuickSwitch
        {...navigation.quickSwitch}
        tasks={tasks}
        repos={repos}
        currentTaskId={selectedTaskId}
      />

      <TaskInbox
        {...navigation.inbox}
        local={!!env && !env.environment && !env.disconnected}
        tasks={tasks}
        repos={repos}
        status={inboxStatus}
        scope={JSON.stringify([env?.home, env?.environment])}
        revisions={revisions}
      />

      <Dialog open={navigation.today.open} onOpenChange={navigation.today.onOpenChange}>
        <DialogContent className="w-[min(92vw,640px)]">
          <DialogHeader>
            <DialogTitle>今天</DialogTitle>
            <DialogDescription>最近的活动与用量摘要。</DialogDescription>
          </DialogHeader>
          <pre className="scrollbar-thin max-h-[60vh] overflow-auto whitespace-pre-wrap rounded-[var(--radius-md)] bg-subtle p-3 font-mono text-xs leading-relaxed">
            {navigation.today.text || '暂无记录'}
          </pre>
        </DialogContent>
      </Dialog>

      {(syncError || (error && selectedTaskId)) && (
        <div className="pointer-events-none fixed right-4 bottom-4 z-40 flex max-w-[420px] flex-col gap-2">
          {syncError && (
            <div role="alert" className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger shadow-[0_8px_24px_-12px_rgba(120,40,30,0.4)]">
              <span className="min-w-0 flex-1 break-words">{syncError}</span>
              <Button size="sm" disabled={busy} onClick={() => void retrySyncRefresh()}>仅重新刷新</Button>
              <Button
                size="icon"
                variant="ghost"
                className="size-5 shrink-0 text-danger"
                onClick={() => setSyncError('')}
              >
                <X size={12} />
              </Button>
            </div>
          )}
          {error && selectedTaskId && (
            <div className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger shadow-[0_8px_24px_-12px_rgba(120,40,30,0.4)]">
              <span className="min-w-0 flex-1 break-words">{error}</span>
              <Button
                size="icon"
                variant="ghost"
                className="size-5 shrink-0 text-danger"
                onClick={() => setError('')}
              >
                <X size={12} />
              </Button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
