import { defineStore } from 'pinia';
import type {
  HealthResponse,
  TypedNormalizedEvent,
  WebSocketClientMessage,
  WebSocketServerMessage,
} from '@vela/protocol';
import { api } from '../lib/api';
import { authToken, bootstrapAuth } from '../lib/auth';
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
      if (!authToken()) {
        try {
          await bootstrapAuth();
        } catch (error) {
          if (this.manualClose) return;
          this.connected = false;
          this.error = (error as Error).message;
          this.scheduleReconnect();
          return;
        }
      }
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
        this.error = '无法连接 velad，请先在终端运行 vela start';
      };
      socket.onclose = () => {
        if (this.socket !== socket) return;
        this.connected = false;
        if (this.manualClose) return;
        this.reconnecting = true;
        this.scheduleReconnect();
      };
    },
    scheduleReconnect() {
      const delays = [500, 1000, 2000, 5000];
      const delay = delays[Math.min(this.reconnectAttempt, delays.length - 1)]!;
      this.reconnectAttempt += 1;
      window.setTimeout(() => {
        if (!this.manualClose) void this.connect();
      }, delay);
    },
    handleMessage(message: WebSocketServerMessage) {
      if (message.type === 'ping') {
        const pong: WebSocketClientMessage = { type: 'pong', ts: message.ts };
        this.socket?.send(JSON.stringify(pong));
        return;
      }
      if (message.type === 'sync.complete') {
        this.connected = true;
        this.reconnecting = false;
        const workspace = useWorkspaceStore();
        if (workspace.error) void workspace.refresh();
        return;
      }
      const batch = message.type === 'event' ? [message.event] : message.events;
      const workspace = useWorkspaceStore();
      for (const event of batch) {
        const list = this.events[event.taskId] ?? [];
        if (list.some((item) => item.seq === event.seq)) continue;
        list.push(event);
        list.sort((a, b) => a.seq - b.seq);
        this.events[event.taskId] = list;
        if (event.seq > this.lastSeq) this.lastSeq = event.seq;
        if (event.kind === 'task.state_changed') {
          workspace.applyState(event.taskId, event.payload.nextState);
        }
      }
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
      this.socket?.close();
      this.socket = null;
      this.connected = false;
    },
  },
});
