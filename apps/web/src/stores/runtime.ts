import { defineStore } from 'pinia';
import { markRaw } from 'vue';
import type {
  HealthResponse,
  TypedNormalizedEvent,
  WebSocketClientMessage,
  WebSocketServerMessage,
} from '@vela/protocol';
import { api } from '../lib/api';
import { authToken, bootstrapAuth } from '../lib/auth';
import { useReviewStore } from './review';
import { useWorkspaceStore } from './workspace';

export const useRuntimeStore = defineStore('runtime', {
  state: () => ({
    connected: false,
    reconnecting: false,
    health: null as HealthResponse | null,
    lastSeq: 0,
    events: {} as Record<string, TypedNormalizedEvent[]>,
    error: '',
    socket: null as WebSocket | null,
    reconnectAttempt: 0,
    manualClose: false,
    pendingEvents: markRaw([] as TypedNormalizedEvent[]),
    frame: 0,
    retryTimer: 0,
    heartbeatTimer: 0,
    syncing: true,
    notifications: localStorage.getItem('vela:notifications') === 'true',
  }),
  getters: {
    eventsFor: (state) => (taskId: string) => state.events[taskId] ?? [],
  },
  actions: {
    async connect() {
      this.manualClose = false;
      this.socket?.close();
      this.socket = null;
      const protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
      this.reconnecting = true;
      this.syncing = true;
      if (!navigator.onLine) return;
      try {
        if (!authToken()) await bootstrapAuth();
        if (this.reconnectAttempt) {
          this.health = await api.health();
          if (this.health.eventSeq < this.lastSeq) {
            this.lastSeq = 0;
            this.events = {};
          }
        }
      } catch (error) {
        if (this.manualClose) return;
        this.connected = false;
        this.error = (error as Error).message;
        this.scheduleReconnect();
        return;
      }
      if (this.manualClose) return;
      const currentToken = authToken();
      const socket = new WebSocket(
        `${protocol}//${location.host}/ws?after_seq=${this.lastSeq}`,
        currentToken ? ['vela', `token.${currentToken}`] : ['vela'],
      );
      this.socket = socket;
      socket.onopen = () => {
        if (this.socket !== socket) return;
        this.connected = true;
        this.reconnecting = false;
        this.reconnectAttempt = 0;
        this.error = '';
        this.watchHeartbeat(socket);
        void this.refreshHealth();
      };
      socket.onmessage = (event) => {
        if (this.socket !== socket) return;
        try {
          this.handleMessage(JSON.parse(event.data) as WebSocketServerMessage);
        } catch (error) {
          this.error = `事件解析失败：${(error as Error).message}`;
        }
      };
      socket.onerror = () => {
        if (this.socket !== socket) return;
        this.connected = false;
        window.clearTimeout(this.heartbeatTimer);
        this.error = '无法连接 velad，请先在终端运行 vela start';
      };
      socket.onclose = () => {
        if (this.socket !== socket) return;
        this.connected = false;
        this.flushEvents();
        if (this.manualClose) return;
        this.reconnecting = true;
        this.scheduleReconnect();
      };
    },
    scheduleReconnect() {
      if (!navigator.onLine) return;
      const delays = [500, 1000, 2000, 5000];
      const delay = delays[Math.min(this.reconnectAttempt, delays.length - 1)]!;
      this.reconnectAttempt += 1;
      window.clearTimeout(this.retryTimer);
      this.retryTimer = window.setTimeout(() => {
        if (!this.manualClose) void this.connect();
      }, delay);
    },
    handleMessage(message: WebSocketServerMessage) {
      if (message.type === 'ping') {
        const pong: WebSocketClientMessage = { type: 'pong', ts: message.ts };
        this.socket?.send(JSON.stringify(pong));
        if (this.socket) this.watchHeartbeat(this.socket);
        return;
      }
      if (message.type === 'sync.complete') {
        this.flushEvents();
        this.syncing = false;
        this.lastSeq = Math.max(this.lastSeq, message.latest_seq);
        this.connected = true;
        this.reconnecting = false;
        const workspace = useWorkspaceStore();
        if (workspace.error) void workspace.refresh();
        const review = useReviewStore();
        if (review.error && workspace.activeTaskId) void review.load(workspace.activeTaskId);
        return;
      }
      const batch = message.type === 'event' ? [message.event] : message.events;
      this.pendingEvents.push(...batch);
      if (window.velaDesktop && document.hidden) return this.flushEvents();
      if (!this.frame) this.frame = window.requestAnimationFrame(() => this.flushEvents());
    },
    watchHeartbeat(socket: WebSocket) {
      window.clearTimeout(this.heartbeatTimer);
      this.heartbeatTimer = window.setTimeout(() => {
        if (this.socket === socket) socket.close();
      }, 35_000);
    },
    pauseOffline() {
      window.clearTimeout(this.retryTimer);
      window.clearTimeout(this.heartbeatTimer);
      this.socket?.close();
      this.socket = null;
      this.connected = false;
      this.reconnecting = true;
      this.flushEvents();
    },
    resumeOnline() {
      if (!this.manualClose && !this.connected) void this.connect();
    },
    flushEvents() {
      if (this.frame) window.cancelAnimationFrame(this.frame);
      this.frame = 0;
      const workspace = useWorkspaceStore();
      for (const event of this.pendingEvents.splice(0)) {
        if (event.seq <= this.lastSeq) continue;
        const list = this.events[event.taskId] ?? [];
        list.push(event);
        this.events[event.taskId] = list;
        this.lastSeq = event.seq;
        if (event.kind === 'task.state_changed') {
          workspace.applyState(event.taskId, event.payload.nextState, event.payload.unreadAttention);
          if (!this.syncing && event.payload.nextState === 'NEEDS_YOU' && event.payload.prevState !== 'NEEDS_YOU'
            && this.notifications) {
            if (window.velaDesktop) {
              if (document.hidden || !document.hasFocus()) {
                void window.velaDesktop('toast').catch((error) => { this.error = `桌面通知失败：${error}`; });
              }
            } else if (typeof Notification !== 'undefined' && Notification.permission === 'granted'
              && (document.hidden || workspace.activeTaskId !== event.taskId)) {
              new Notification('Vela 有任务需要处理', { tag: `vela:${event.taskId}` });
            }
          }
        }
      }
    },
    async toggleNotifications() {
      if (this.notifications) {
        this.notifications = false;
      } else if (window.velaDesktop) {
        this.notifications = true;
      } else {
        if (typeof Notification === 'undefined') throw new Error('此浏览器不支持通知。');
        if (await Notification.requestPermission() !== 'granted') throw new Error('浏览器未授予通知权限。');
        this.notifications = true;
      }
      localStorage.setItem('vela:notifications', String(this.notifications));
    },
    async refreshHealth() {
      try {
        this.health = await api.health();
      } catch {
        this.health = null;
      }
    },
    disconnect() {
      this.manualClose = true;
      window.clearTimeout(this.retryTimer);
      window.clearTimeout(this.heartbeatTimer);
      this.flushEvents();
      this.socket?.close();
      this.socket = null;
      this.connected = false;
    },
  },
});
