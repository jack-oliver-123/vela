import { defineStore } from 'pinia';
import type { Checkpoint, DiffResponse, VerifyStepResult } from '@vela/protocol';
import { api } from '../lib/api';
import { useWorkspaceStore } from './workspace';

export interface DraftComment {
  id: string;
  path: string;
  line: number;
  side: 'old' | 'new';
  code: string;
  comment: string;
}

export const useReviewStore = defineStore('review', {
  state: () => ({
    taskId: null as string | null,
    activeTab: 'diff' as 'diff' | 'verify' | 'shell',
    diff: null as DiffResponse | null,
    checkpoints: [] as Checkpoint[],
    comments: [] as DraftComment[],
    drafts: {} as Record<string, DraftComment[]>,
    verifyResults: [] as VerifyStepResult[],
    loading: false,
    loadGeneration: 0,
    error: '',
  }),
  getters: {
    commentCount: (state) => state.comments.filter((comment) => comment.comment.trim()).length,
  },
  actions: {
    async load(taskId: string) {
      const generation = ++this.loadGeneration;
      if (this.taskId !== taskId) {
        if (this.taskId) this.drafts[this.taskId] = this.comments;
        this.comments = this.drafts[taskId] ?? [];
        this.diff = null;
        this.checkpoints = [];
      }
      this.taskId = taskId;
      this.loading = true;
      this.error = '';
      try {
        const [diff, checkpoints] = await Promise.all([
          api.diffList(taskId),
          api.checkpoints(taskId),
        ]);
        if (generation === this.loadGeneration) {
          this.diff = diff;
          this.checkpoints = checkpoints;
        }
      } catch (error) {
        if (generation === this.loadGeneration) this.error = (error as Error).message;
      } finally {
        if (generation === this.loadGeneration) this.loading = false;
      }
    },
    addComment(path: string, line: number, side: DraftComment['side'], code: string) {
      if (this.comments.some((comment) => comment.path === path && comment.line === line && comment.side === side)) return;
      this.comments.push({
        id: `${path}:${line}:${Date.now()}`,
        path,
        line,
        side,
        code,
        comment: '',
      });
    },
    removeComment(id: string) {
      this.comments = this.comments.filter((comment) => comment.id !== id);
    },
    commentsAsPrompt(): string {
      const comments = this.comments.filter((comment) => comment.comment.trim());
      if (!comments.length) return '';
      return [
        '请根据以下行级审查意见修改代码：',
        ...comments.map(
          (comment, index) =>
            `\n${index + 1}. \`${comment.path}:${comment.line}\`（${comment.side === 'old' ? '原文件' : '修改后'}）\n    ${comment.code}\n修改要求：${comment.comment.trim()}`,
        ),
      ].join('\n');
    },
    async sendComments() {
      if (!this.taskId) return;
      const prompt = this.commentsAsPrompt();
      if (!prompt) throw new Error('请先填写批注意见');
      const taskId = this.taskId;
      const submitted = new Set(this.comments.filter((comment) => comment.comment.trim()).map((comment) => comment.id));
      const task = await api.prompt(taskId, prompt);
      useWorkspaceStore().updateTask(task);
      if (task.state === 'NEEDS_YOU') throw new Error('Agent 未完成批注处理。批注已保留，请查看任务提示。');
      if (this.taskId === taskId) {
        this.comments = this.comments.filter((comment) => !submitted.has(comment.id));
        await this.load(taskId);
      } else {
        this.drafts[taskId] = (this.drafts[taskId] ?? []).filter((comment) => !submitted.has(comment.id));
      }
    },
    async verify(tier: 'fast' | 'full') {
      if (!this.taskId) return;
      this.error = '';
      try {
        const task = await api.verify(this.taskId, tier);
        useWorkspaceStore().updateTask(task);
        await this.load(this.taskId);
      } catch (error) {
        this.error = (error as Error).message;
      }
    },
    async rollback(checkpointId: string) {
      if (!this.taskId) return;
      const task = await api.rollback(this.taskId, checkpointId);
      useWorkspaceStore().updateTask(task);
      await this.load(this.taskId);
    },
    async commit(message?: string) {
      if (!this.taskId) return;
      await api.commit(this.taskId, message);
      await this.load(this.taskId);
    },
  },
});
