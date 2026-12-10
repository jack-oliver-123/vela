import { defineStore } from 'pinia';
import type { Checkpoint, DiffResponse, VerifyStepResult } from '@vela/protocol';
import { api } from '../lib/api';
import { useWorkspaceStore } from './workspace';

export interface DraftComment {
  id: string;
  path: string;
  line: number;
  code: string;
  comment: string;
}

export const useReviewStore = defineStore('review', {
  state: () => ({
    taskId: null as string | null,
    diff: null as DiffResponse | null,
    checkpoints: [] as Checkpoint[],
    comments: [] as DraftComment[],
    verifyResults: [] as VerifyStepResult[],
    loading: false,
    error: '',
  }),
  getters: {
    commentCount: (state) => state.comments.filter((comment) => comment.comment.trim()).length,
  },
  actions: {
    async load(taskId: string) {
      this.taskId = taskId;
      this.loading = true;
      this.error = '';
      try {
        const [diff, checkpoints] = await Promise.all([
          api.diff(taskId),
          api.checkpoints(taskId),
        ]);
        this.diff = diff;
        this.checkpoints = checkpoints;
      } catch (error) {
        this.error = (error as Error).message;
      } finally {
        this.loading = false;
      }
    },
    addComment(path: string, line: number, code: string) {
      this.comments.push({
        id: `${path}:${line}:${Date.now()}`,
        path,
        line,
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
            `\n${index + 1}. \`${comment.path}:${comment.line}\`\n\`\`\`\n${comment.code}\n\`\`\`\n修改要求：${comment.comment.trim()}`,
        ),
      ].join('\n');
    },
    async sendComments() {
      if (!this.taskId) return;
      const prompt = this.commentsAsPrompt();
      if (!prompt) throw new Error('请先填写批注意见');
      await api.prompt(this.taskId, prompt);
      this.comments = [];
      await this.load(this.taskId);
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
