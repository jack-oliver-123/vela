import { defineStore } from 'pinia';
import type {
  HealthResponse,
  TypedNormalizedEvent,
  WebSocketClientMessage,
  WebSocketServerMessage,
} from '@vela/protocol';
import { api } from '../lib/api';
import { getAuthToken } from '../lib/auth';
import { useWorkspaceStore } from './workspace';

export const useRuntimeStore = defineStore('runtime', {
  state: () => ({
    connected: false,
    reconnecting: false,
    health: null as HealthResponse | null,
    lastSeq: Number(localStorage.getItem('vela:last_seq') ?? 0),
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
    connect() {
      this.manualClose = false;
      this.socket?.close();
      const protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
      this.reconnecting = true;
      const token = getAuthToken();
      const socket = new WebSocket(
        `${protocol}//${location.host}/ws?after_seq=${this.lastSeq}`,
        token ? ['vela', `token.${token}`] : ['vela'],
      );
      this.socket = socket;
      socket.onopen = () => {
        this.connected = true;
        this.reconnecting = false;
        this.reconnectAttempt = 0;
        this.error = '';
        void this.refreshHealth();
      };
      socket.onmessage = (event) => {
        try {
          this.handleMessage(JSON.parse(event.data) as WebSocketServerMessage);
        } catch (error) {
          this.error = `事件解析失败：${(error as Error).message}`;
        }
      };
      socket.onerror = () => {
        this.connected = false;
        this.error = '无法连接 velad，请先在终端运行 vela start';
      };
      socket.onclose = () => {
        this.connected = false;
        if (this.manualClose) return;
        this.reconnecting = true;
        const delays = [500, 1000, 2000, 5000];
        const delay = delays[Math.min(this.reconnectAttempt, delays.length - 1)]!;
        this.reconnectAttempt += 1;
        window.setTimeout(() => this.connect(), delay);
      };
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
        void this.refreshHealth();
        void useWorkspaceStore().refresh();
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
        if (event.seq > this.lastSeq) {
          this.lastSeq = event.seq;
          localStorage.setItem('vela:last_seq', String(event.seq));
        }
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
    async loadTaskEvents(taskId: string) {
      const current = this.events[taskId] ?? [];
      const after = current.at(-1)?.seq ?? 0;
      const events = await api.events(taskId, after);
      this.handleMessage({ type: 'events', events });
    },
  },
});
