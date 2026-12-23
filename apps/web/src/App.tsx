import { X } from 'lucide-react';
import { missingTaskView } from './lib/taskNavigation';
import { useSnapshot } from './app/useSnapshot';
import { useTaskProjection } from './app/useTaskProjection';
import { useSessionNavigation } from './app/useSessionNavigation';
import { useOperationChannel, useTaskOperations } from './app/useOperationChannel';
import { ChatView } from './components/ChatView';
import { HomeView } from './components/HomeView';
import { ReviewView } from './components/ReviewView';
import { ReviewSplit } from './components/ReviewSplit';
import { SettingsDialog } from './components/SettingsDialog';
import { Sidebar } from './components/Sidebar';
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
  const {
    env, repos, tasks, engines, mcps, templates, selectedTaskId, selectedTask,
    selectedRepoId, selectedEngineId, setSelectedRepoId, setSelectedEngineId,
    refreshAll, inboxStatus, snapshotStatus, refreshTick, error, setError, syncError, setSyncError,
  } = workspace;
  const { busy, lifecycleBusy, retrySyncRefresh, inlineReviewScope } = channel;
  const { transcript } = projection;
  const { initialPromptFailure, retryInitialPrompt, reviewOpen } = navigation;

  return (
    <div className="flex h-full min-h-0 overflow-hidden bg-background text-foreground">
      <Sidebar
        {...navigation.sidebar}
        env={env}
        repos={repos}
        tasks={tasks}
        selectedTaskId={selectedTaskId}
      />

      {selectedTask && actions ? (
        <ReviewSplit
          conversation={<div className="flex min-h-0 min-w-0 flex-1 flex-col" data-quick-switch-approval={transcript.approval ? true : undefined}>
            {initialPromptFailure && (
              <div role="alert" className="flex shrink-0 items-center gap-3 border-b border-danger-border bg-danger-soft px-4 py-2 text-xs text-danger">
                <span className="min-w-0 flex-1 break-words">会话已创建，首轮未启动：{initialPromptFailure.error}</span>
                <Button size="sm" disabled={busy} onClick={() => retryInitialPrompt(selectedTask.id, initialPromptFailure.text)}>重试发送</Button>
              </div>
            )}
            <ChatView
              key={actions.composeKey ?? selectedTask.id}
              task={selectedTask}
              transcript={transcript}
              busy={busy || lifecycleBusy}
              draft={actions.draft}
              approval={actions.approval}
              lifecycle={channel.lifecycle}
              rows={projection.rows}
              onStop={actions.onStop}
              onArchive={actions.onArchive}
              reviewOpen={reviewOpen}
              onToggleReview={navigation.toggleReview}
            />
          </div>}
          review={reviewOpen && (
            <ReviewView
              navigation={navigation.reviewNavigation}
              key={inlineReviewScope ?? actions.composeKey ?? selectedTask.id}
              task={selectedTask}
              transcript={transcript}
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
                <Button size="sm" variant="ghost" onClick={() => navigation.navigateSession(null)}>返回首页</Button>
              </div>
            </>
          ) : (
            <>
              <p>正在载入会话…</p>
              <Button size="sm" variant="ghost" onClick={() => navigation.navigateSession(null)}>返回首页</Button>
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
          onSelectRepo={setSelectedRepoId}
          onSelectEngine={setSelectedEngineId}
        />
      )}

      <SettingsDialog
        {...navigation.settings}
        env={env}
        engines={engines}
        mcps={mcps}
        templates={templates}
        selectedTask={selectedTask}
        onChanged={() => {
          refreshAll();
        }}
      />

      <QuickSwitch
        {...navigation.quickSwitch}
        tasks={tasks}
        repos={repos}
      />

      <TaskInbox
        {...navigation.inbox}
        local={!!env && !env.environment && !env.disconnected}
        tasks={tasks}
        repos={repos}
        status={inboxStatus}
        scope={JSON.stringify([env?.home, env?.environment])}
        revision={refreshTick}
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
        <div className="pointer-events-none fixed bottom-4 right-4 z-40 flex max-w-[420px] flex-col gap-2">
          {syncError && (
            <div role="alert" className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger shadow-[0_8px_24px_-12px_rgba(120,40,30,0.4)]">
              <span className="min-w-0 flex-1 break-words">{syncError}</span>
              <Button size="sm" disabled={busy} onClick={() => void retrySyncRefresh()}>仅重新刷新</Button>
              <Button
                size="icon"
                variant="ghost"
                className="h-5 w-5 shrink-0 text-danger"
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
                className="h-5 w-5 shrink-0 text-danger"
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
