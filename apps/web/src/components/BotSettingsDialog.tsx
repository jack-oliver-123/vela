import { useEffect, useRef, useState, type FormEvent } from 'react';
import { api } from '../lib/api';
import {
  BOT_PERMISSIONS,
  BOT_QUICK_PRESETS,
  BOT_ROLE_PRESETS,
  validateBotName,
} from '../lib/bots';
import { MEMORY_LIMIT_BYTES, utf8Bytes } from '../lib/memoryEditor';
import type { Bot, MemoryStatus, Repository } from '../lib/types';
import { cn } from '../lib/utils';
import { Button } from './ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from './ui/dialog';
import { Input, Textarea } from './ui/input';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs';

const MODEL_OPTIONS = ['跟随会话', 'GPT-5.4', 'Claude Sonnet 4.6'];

interface BotSettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  bot: Bot | null;
  bots: Bot[];
  repos: Repository[];
  selectedRepoId: string | null;
  onChanged: () => void;
}

export function BotSettingsDialog({
  open,
  onOpenChange,
  bot,
  bots,
  repos,
  selectedRepoId,
  onChanged,
}: BotSettingsDialogProps) {
  const isNew = !bot;
  const [tab, setTab] = useState('basic');
  const [name, setName] = useState('');
  const [role, setRole] = useState('');
  const [model, setModel] = useState('跟随会话');
  const [permission, setPermission] = useState('ask');
  const [enabled, setEnabled] = useState(true);
  const [memoryRepoId, setMemoryRepoId] = useState<string | null>(selectedRepoId);
  const [memoryContent, setMemoryContent] = useState('');
  const [memoryExpected, setMemoryExpected] = useState('');
  const [memoryStatus, setMemoryStatus] = useState<MemoryStatus | null>(null);
  const [memoryLoading, setMemoryLoading] = useState(false);
  const [memoryBusy, setMemoryBusy] = useState(false);
  const [memoryNotice, setMemoryNotice] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const nameRef = useRef<HTMLInputElement>(null);
  const loadTicket = useRef(0);

  useEffect(() => {
    if (!open) return;
    setTab('basic');
    setError('');
    setMemoryNotice('');
    setName(bot?.name ?? '');
    setRole(bot?.role ?? '');
    setModel(bot?.model || '跟随会话');
    setPermission(bot?.permission === 'discuss' ? 'discuss' : 'ask');
    setEnabled(bot?.enabled ?? true);
    setMemoryRepoId(selectedRepoId ?? repos[0]?.id ?? null);
    setMemoryContent('');
    setMemoryExpected('');
    setMemoryStatus(null);
    if (isNew) window.setTimeout(() => nameRef.current?.focus(), 0);
  }, [open, bot?.id, isNew, selectedRepoId, repos]);

  useEffect(() => {
    if (!open || tab !== 'memory' || !bot?.id || !memoryRepoId) {
      setMemoryLoading(false);
      return;
    }
    const ticket = ++loadTicket.current;
    const botId = bot.id;
    const repoId = memoryRepoId;
    setMemoryLoading(true);
    setMemoryNotice('');
    void (async () => {
      try {
        const status = await api.botMemoryStatus(botId, repoId);
        if (ticket !== loadTicket.current) return;
        setMemoryStatus(status);
        if (status.oversized) {
          setMemoryContent('');
          setMemoryExpected('');
        } else {
          const content = await api.botMemory(botId, repoId);
          if (ticket !== loadTicket.current) return;
          setMemoryContent(content);
          setMemoryExpected(content);
        }
      } catch (cause) {
        if (ticket !== loadTicket.current) return;
        setMemoryNotice(`读取记忆失败：${String(cause)}`);
      } finally {
        if (ticket === loadTicket.current) setMemoryLoading(false);
      }
    })();
    return () => {
      loadTicket.current += 1;
    };
  }, [open, tab, bot?.id, memoryRepoId]);

  const memoryBytes = utf8Bytes(memoryContent);
  const memoryOverLimit = memoryBytes > MEMORY_LIMIT_BYTES;
  const memoryAvailable = !!bot?.id && !!memoryRepoId && !memoryStatus?.oversized;

  const saveMemory = async (content: string, successText: string) => {
    if (!bot?.id || !memoryRepoId || memoryBusy) return;
    if (utf8Bytes(content) > MEMORY_LIMIT_BYTES) {
      setMemoryNotice('记忆超过 16 KiB，无法保存。');
      return;
    }
    setMemoryBusy(true);
    setMemoryNotice('');
    try {
      await api.botSaveMemory(bot.id, memoryRepoId, memoryExpected, content);
      setMemoryExpected(content);
      setMemoryContent(content);
      setMemoryNotice(successText);
      onChanged();
    } catch (cause) {
      setMemoryNotice(`保存记忆失败：${String(cause)}`);
    } finally {
      setMemoryBusy(false);
    }
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const invalid = validateBotName(name, bots, bot?.id);
    if (invalid) {
      setError(invalid);
      setTab('basic');
      nameRef.current?.focus();
      return;
    }
    const trimmedName = name.trim();
    const trimmedRole = role.trim();
    const preferredModel = model === '跟随会话' ? null : model.trim() || null;
    setSaving(true);
    setError('');
    try {
      if (bot) {
        await api.botUpdate(bot.id, trimmedName, trimmedRole, preferredModel, permission, enabled);
        setMemoryNotice('已保存设置');
      } else {
        await api.botCreate(trimmedName, trimmedRole, preferredModel, permission);
      }
      onChanged();
      onOpenChange(false);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setSaving(false);
    }
  };

  const removeBot = () => {
    if (!bot || saving) return;
    if (!window.confirm(`删除 Bot「${bot.name}」？已有任务与记忆会保留。`)) return;
    setSaving(true);
    setError('');
    void api.botDelete(bot.id)
      .then(() => {
        onChanged();
        onOpenChange(false);
      })
      .catch((cause) => setError(String(cause)))
      .finally(() => setSaving(false));
  };

  const modelOptions = model !== '跟随会话' && !MODEL_OPTIONS.includes(model) ? [model] : [];
  const activeRepo = repos.find((repo) => repo.id === memoryRepoId);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="flex max-h-[88vh] w-[min(94vw,600px)] flex-col gap-0 p-0">
        <DialogHeader className="shrink-0 border-b border-border px-5 py-4 sm:px-6">
          <DialogTitle>{isNew ? '新建 Bot' : '编辑 Bot'}</DialogTitle>
          <DialogDescription>
            {isNew ? '填名字就能创建，其余随时可改' : '调整指令、权限与按项目记忆'}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={submit} noValidate className="flex min-h-0 flex-1 flex-col">
          <Tabs value={tab} onValueChange={setTab} className="flex min-h-0 flex-1 flex-col">
            <div className="shrink-0 px-5 pt-3 sm:px-6">
              <TabsList className="w-full">
                <TabsTrigger value="basic" className="flex-1">基本</TabsTrigger>
                <TabsTrigger value="memory" className="flex-1">记忆</TabsTrigger>
              </TabsList>
            </div>

            <TabsContent value="basic" className="scrollbar-thin min-h-0 flex-1 overflow-y-auto px-5 py-4 sm:px-6">
              <div className="space-y-4">
                {isNew && (
                  <div className="rounded-[var(--radius-md)] border border-border bg-subtle p-3">
                    <div className="text-[12.5px] font-semibold">快捷起点</div>
                    <div className="mt-1 text-[11.5px] text-muted-foreground">选一个模板直接填好，也可以只写名字</div>
                    <div className="mt-2.5 flex flex-wrap gap-1.5">
                      {BOT_QUICK_PRESETS.map((preset) => (
                        <Button
                          key={preset.label}
                          type="button"
                          size="sm"
                          variant="secondary"
                          className="h-7 rounded-full text-xs"
                          onClick={() => {
                            setName(preset.name);
                            setRole(preset.role);
                            setModel(preset.model ?? '跟随会话');
                            setPermission(preset.permission);
                            setError('');
                          }}
                        >
                          {preset.label}
                        </Button>
                      ))}
                    </div>
                  </div>
                )}

                <div className="space-y-1.5">
                  <div className="flex items-baseline justify-between gap-2">
                    <label htmlFor="bot-name" className="text-[12.5px] font-semibold">名称</label>
                    <span className="text-[11.5px] text-muted-foreground">必填，全局唯一</span>
                  </div>
                  <Input
                    ref={nameRef}
                    id="bot-name"
                    aria-label="Bot 名称"
                    maxLength={40}
                    placeholder="例如：代码搭档"
                    value={name}
                    disabled={saving}
                    onChange={(event) => {
                      setName(event.target.value);
                      setError('');
                    }}
                  />
                </div>

                <div className="space-y-1.5">
                  <div className="flex items-baseline justify-between gap-2">
                    <label htmlFor="bot-role" className="text-[12.5px] font-semibold">角色指令</label>
                    <span className="text-[11.5px] text-muted-foreground">支持自然语言</span>
                  </div>
                  <Textarea
                    id="bot-role"
                    aria-label="角色指令"
                    maxLength={4000}
                    placeholder="用自然语言描述它该做什么、怎么回复、哪些事要先问你……"
                    value={role}
                    disabled={saving}
                    onChange={(event) => setRole(event.target.value)}
                    className="min-h-[104px]"
                  />
                  <div className="flex flex-wrap gap-1.5">
                    {BOT_ROLE_PRESETS.map((preset) => (
                      <Button
                        key={preset.label}
                        type="button"
                        size="sm"
                        variant="outline"
                        className="h-7 rounded-full text-xs"
                        onClick={() => setRole(preset.text)}
                      >
                        套用「{preset.label}」
                      </Button>
                    ))}
                  </div>
                </div>

                <div className="space-y-1.5">
                  <label htmlFor="bot-model" className="text-[12.5px] font-semibold">模型偏好</label>
                  <select
                    id="bot-model"
                    aria-label="模型偏好"
                    value={model}
                    disabled={saving}
                    onChange={(event) => setModel(event.target.value)}
                    className="flex h-9 w-full rounded-[var(--radius-sm)] border border-border-strong bg-card px-3 text-sm text-foreground outline-none focus:border-focus/60 focus:ring-4 focus:ring-focus/12 disabled:opacity-50"
                  >
                    {[...MODEL_OPTIONS, ...modelOptions].map((option) => (
                      <option key={option} value={option}>{option}</option>
                    ))}
                  </select>
                </div>

                <div className="space-y-1.5">
                  <div className="text-[12.5px] font-semibold">权限</div>
                  <div className="glass-track inline-flex w-full p-[3px]" role="group" aria-label="权限">
                    {BOT_PERMISSIONS.map((item) => (
                      <button
                        key={item.value}
                        type="button"
                        aria-pressed={permission === item.value}
                        disabled={saving}
                        onClick={() => setPermission(item.value)}
                        className={cn(
                          'h-7 flex-1 rounded-full text-[12.5px] font-medium transition-colors duration-150 ease-[var(--ease-out)]',
                          permission === item.value
                            ? 'glass-thumb text-foreground'
                            : 'text-muted-foreground hover:text-foreground',
                        )}
                      >
                        {item.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="flex items-center justify-between gap-3 rounded-[var(--radius-md)] border border-border bg-subtle px-3.5 py-3">
                  <div className="min-w-0">
                    <label htmlFor="bot-enabled" className="text-[12.5px] font-semibold">暂停这个 Bot</label>
                    <div className="mt-0.5 text-[11.5px] text-muted-foreground">暂停后不再响应新会话，历史任务与记忆保留</div>
                  </div>
                  <input
                    id="bot-enabled"
                    type="checkbox"
                    aria-label="暂停这个 Bot"
                    checked={!enabled}
                    disabled={saving}
                    onChange={(event) => setEnabled(!event.target.checked)}
                    className="size-4 shrink-0 accent-[var(--color-primary)]"
                  />
                </div>
              </div>
            </TabsContent>

            <TabsContent value="memory" className="scrollbar-thin min-h-0 flex-1 overflow-y-auto px-5 py-4 sm:px-6">
              <div className="space-y-3">
                <div>
                  <div className="text-[12.5px] font-semibold">按项目分开记忆</div>
                  <div className="mt-1 text-[11.5px] text-muted-foreground">
                    这里的修改会在点击保存后生效，取消不会改动原内容。
                  </div>
                </div>

                {!bot ? (
                  <div className="rounded-[var(--radius-md)] border border-border bg-subtle p-3 text-xs text-muted-foreground">
                    创建 Bot 后可按项目编辑记忆。
                  </div>
                ) : (
                  <>
                    {repos.length > 0 && (
                      <div className="glass-track flex flex-wrap gap-[3px] p-[3px]" role="group" aria-label="记忆所属项目">
                        {repos.map((repo) => (
                          <button
                            key={repo.id}
                            type="button"
                            aria-pressed={memoryRepoId === repo.id}
                            disabled={memoryBusy}
                            onClick={() => setMemoryRepoId(repo.id)}
                            className={cn(
                              'h-7 rounded-full px-3 text-[12px] font-medium transition-colors duration-150 ease-[var(--ease-out)]',
                              memoryRepoId === repo.id
                                ? 'glass-thumb text-foreground'
                                : 'text-muted-foreground hover:text-foreground',
                            )}
                          >
                            {repo.name}
                          </button>
                        ))}
                      </div>
                    )}

                    {!memoryRepoId ? (
                      <div className="rounded-[var(--radius-md)] border border-border bg-subtle p-3 text-xs text-muted-foreground">
                        暂无项目，请先添加工作目录。
                      </div>
                    ) : memoryStatus?.oversized ? (
                      <div role="alert" className="rounded-[var(--radius-md)] border border-danger-border bg-danger-soft p-3 text-xs text-danger">
                        记忆超过 16 KiB，请先在文件中整理后重新打开设置。
                      </div>
                    ) : (
                      <>
                        <div className="flex flex-wrap items-baseline justify-between gap-2">
                          <span className="text-[12.5px] font-semibold">
                            记忆内容{activeRepo ? ` · ${activeRepo.name}` : ''}
                          </span>
                          <span className="text-[11.5px] tabular-nums text-muted-foreground">
                            {memoryBytes} / 16384 字节
                          </span>
                        </div>
                        {memoryOverLimit && (
                          <div role="alert" className="text-xs text-danger">记忆超过 16 KiB，无法保存。</div>
                        )}
                        <Textarea
                          aria-label="项目记忆内容"
                          maxLength={8000}
                          placeholder="记录这个项目里需要长期记住的偏好、约定或背景……"
                          value={memoryContent}
                          readOnly={memoryLoading || memoryBusy || !memoryAvailable}
                          disabled={!memoryAvailable}
                          onChange={(event) => setMemoryContent(event.target.value)}
                          className="min-h-[180px] font-mono text-xs leading-relaxed"
                        />
                        <div className="flex flex-wrap items-center gap-2">
                          <Button
                            type="button"
                            size="sm"
                            disabled={!memoryAvailable || memoryLoading || memoryBusy || memoryOverLimit}
                            onClick={() => void saveMemory(memoryContent, '已保存记忆')}
                          >
                            保存记忆
                          </Button>
                          <Button
                            type="button"
                            size="sm"
                            variant="secondary"
                            disabled={!memoryAvailable || memoryLoading || memoryBusy || !memoryContent}
                            onClick={() => void saveMemory('', '已清空当前项目记忆')}
                          >
                            清空当前项目
                          </Button>
                          {memoryLoading && <span className="text-xs text-muted-foreground">正在读取记忆…</span>}
                        </div>
                      </>
                    )}

                    {memoryNotice && (
                      <div role="status" className="break-words text-xs text-muted-foreground">{memoryNotice}</div>
                    )}
                  </>
                )}
              </div>
            </TabsContent>
          </Tabs>

          <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-border bg-subtle px-5 py-3 sm:px-6">
            <div className="flex min-w-0 flex-1 items-center gap-2">
              {error && <span role="alert" className="min-w-0 break-words text-xs text-danger">{error}</span>}
              {!isNew && bot && (
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="text-danger"
                  disabled={saving}
                  onClick={removeBot}
                >
                  删除 Bot
                </Button>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <Button type="button" variant="secondary" disabled={saving} onClick={() => onOpenChange(false)}>
                取消
              </Button>
              <Button type="submit" disabled={saving}>
                {isNew ? '创建 Bot' : '保存修改'}
              </Button>
            </div>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}
