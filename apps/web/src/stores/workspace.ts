import { defineStore } from 'pinia';
import type { CreateTaskRequest, Repository, RepositoryConfigPreview, Task } from '@vela/protocol';
import { api } from '../lib/api';

export const useWorkspaceStore = defineStore('workspace', {
  state: () => ({
    repos: [] as Repository[],
    tasks: [] as Task[],
    activeTaskId: null as string | null,
    pendingRepo: null as RepositoryConfigPreview | null,
    loading: false,
    error: '',
  }),
  getters: {
    activeTask(state): Task | null {
      return state.tasks.find((task) => task.id === state.activeTaskId) ?? null;
    },
    needsYou(state): Task[] {
      return state.tasks.filter((task) => task.state === 'NEEDS_YOU');
    },
  },
  actions: {
    async refresh() {
      this.loading = true;
      this.error = '';
      try {
        const [repos, tasks] = await Promise.all([api.repos(), api.tasks()]);
        this.repos = repos;
        this.tasks = tasks;
        if (!this.activeTaskId || !tasks.some((task) => task.id === this.activeTaskId)) {
          this.activeTaskId = tasks[0]?.id ?? null;
        }
      } catch (error) {
        this.error = (error as Error).message;
      } finally {
        this.loading = false;
      }
    },
    async addRepo(path: string, defaultBaseRef?: string) {
      this.error = '';
      try {
        this.pendingRepo = await api.addRepo({ path, defaultBaseRef });
        if (!this.pendingRepo.needsTrust) {
          await this.refresh();
        }
        return this.pendingRepo;
      } catch (error) {
        this.error = (error as Error).message;
        throw error;
      }
    },
    async trustPendingRepo() {
      if (!this.pendingRepo) return;
      const { repoId, configHash } = this.pendingRepo;
      try {
        await api.trustRepo(repoId, configHash);
        this.pendingRepo = null;
        await this.refresh();
      } catch (error) {
        this.error = (error as Error).message;
        this.pendingRepo = await api.config(repoId).catch(() => this.pendingRepo);
      }
    },
    async createTask(input: CreateTaskRequest) {
      this.error = '';
      try {
        const task = await api.createTask(input);
        this.tasks.unshift(task);
        this.activeTaskId = task.id;
        return task;
      } catch (error) {
        this.error = (error as Error).message;
        throw error;
      }
    },
    selectTask(id: string) {
      this.activeTaskId = id;
      if (this.tasks.find((task) => task.id === id)?.unreadAttention) {
        void api.markRead(id).then((task) => this.updateTask(task)).catch((error: Error) => { this.error = error.message; });
      }
    },
    applyState(taskId: string, nextState: Task['state'], unreadAttention?: number) {
      const task = this.tasks.find((item) => item.id === taskId);
      if (task) {
        task.state = nextState;
        if (unreadAttention !== undefined) task.unreadAttention = unreadAttention;
      }
    },
    updateTask(task: Task) {
      const index = this.tasks.findIndex((item) => item.id === task.id);
      if (index >= 0) this.tasks[index] = task;
      else this.tasks.unshift(task);
    },
  },
});
