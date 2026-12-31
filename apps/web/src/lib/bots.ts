import type { Bot, BotTask, Task } from './types';

export const BOT_PERMISSIONS = [
  { value: 'discuss', label: '仅讨论' },
  { value: 'ask', label: '操作前询问' },
] as const;

export const BOT_ROLE_PRESETS = [
  { label: '代码协作', text: '你是我的开发搭档。先读懂代码再动手，优先最小改动；给出结论、依据和验证方式，涉及文件写入或命令执行前先询问我。' },
  { label: '资料整理', text: '帮我把材料整理成结构化中文笔记，提炼要点与待办，注明来源与不确定之处，不编造内容。' },
  { label: '简洁讨论', text: '用简短、直接的中文和我讨论。先给结论，再给一条理由；需要我决策时列出选项，不擅自执行操作。' },
] as const;

export const BOT_QUICK_PRESETS = [
  {
    label: '代码搭档',
    name: '代码搭档',
    model: null,
    permission: 'ask',
    role: '你是我的代码搭档，负责阅读仓库、定位问题并提出最小改动方案。先给结论，再给依据；修改代码前先说明影响范围，不确定时先问我。',
  },
  {
    label: '笔记整理',
    name: '笔记整理',
    model: null,
    permission: 'discuss',
    role: '帮我把零散想法整理成清晰的中文笔记：保留原意，按主题归纳，标出待办和未决问题。不要替我扩写事实。',
  },
  {
    label: '独立顾问',
    name: '独立顾问',
    model: 'Claude Sonnet 4.6',
    permission: 'discuss',
    role: '在独立会话里陪我梳理决策。每次只问一个关键问题，给两三个可执行的选项和取舍，不替我下结论。',
  },
] as const;

export function validateBotName(
  name: string,
  bots: readonly Pick<Bot, 'id' | 'name'>[],
  editingId?: string,
): string | null {
  const trimmed = name.trim();
  if (!trimmed) return '请填写 Bot 名称。';
  if (trimmed.length > 40) return 'Bot 名称不能超过 40 个字符。';
  const duplicate = bots.some(
    (entry) => entry.id !== editingId && entry.name.trim().toLowerCase() === trimmed.toLowerCase(),
  );
  if (duplicate) return '已有同名 Bot，请换一个名称。';
  return null;
}

export interface BotMentionQuery {
  query: string;
  /** 起始 @ 在文本中的下标，用于仅移除被选中的 @ 片段。 */
  start: number;
}

/** 只识别光标前的尾随 @ 查询，邮箱与普通文本不产生候选查询。 */
export function botMentionQuery(text: string, cursor = text.length): BotMentionQuery | null {
  const before = text.slice(0, cursor);
  const match = /(?:^|\s)@([^\s@]*)$/u.exec(before);
  if (!match) return null;
  return { query: match[1], start: cursor - match[1].length - 1 };
}

/** 用户明确选中候选后才产生委派目标：仅输入 @ 文本不会调用这里。 */
export function botMentionCandidates(
  bots: readonly Bot[],
  query: string,
  selectedIds: readonly string[] = [],
): Bot[] {
  const normalized = query.trim().toLowerCase();
  return bots.filter(
    (bot) =>
      bot.enabled &&
      !selectedIds.includes(bot.id) &&
      bot.name.toLowerCase().includes(normalized),
  );
}

export function stripBotMentionQuery(text: string, cursor = text.length): string {
  const match = botMentionQuery(text, cursor);
  if (!match) return text;
  return text.slice(0, match.start) + text.slice(cursor);
}

/** 中文 IME 组合期间不抢 Enter / 方向键 / Esc。 */
export function isComposingKey(
  event: { isComposing?: boolean; keyCode?: number },
  composing = false,
): boolean {
  return composing || event.isComposing === true || event.keyCode === 229;
}

export function botRepoTasks(
  botId: string,
  repoId: string,
  botTasks: readonly BotTask[],
  tasks: readonly Task[],
): Task[] {
  const ids = new Set(
    botTasks.filter((link) => link.bot_id === botId && link.repo_id === repoId).map((link) => link.task_id),
  );
  return tasks.filter((task) => ids.has(task.id));
}

export function botSidebarStatus(tasks: readonly Task[]): { running: boolean; unread: number } {
  const running = tasks.some((task) =>
    ['WORKING', 'NEEDS_YOU', 'VERIFYING', 'READY_FOR_REVIEW'].includes(task.state),
  );
  const unread = tasks.filter((task) =>
    ['NEEDS_YOU', 'READY_FOR_REVIEW', 'VERIFY_FAILED'].includes(task.state),
  ).length;
  return { running, unread };
}
