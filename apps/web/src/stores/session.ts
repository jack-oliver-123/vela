import { defineStore } from 'pinia';
import type { EventPayloadMap, TypedNormalizedEvent } from '@vela/protocol';
import { useRuntimeStore } from './runtime';

export type RenderItem =
  | {
      type: 'message';
      id: string;
      role: 'agent' | 'user' | 'system';
      text: string;
      turnId: string;
      createdAt: number;
    }
  | {
      type: 'tool';
      id: string;
      name: string;
      summary: string;
      argsPreview?: string;
      status: 'running' | 'completed' | 'failed' | 'cancelled';
      durationMs?: number;
      outputPreview?: string;
    }
  | {
      type: 'approval';
      id: string;
      payload: EventPayloadMap['permission.request'];
      decision?: EventPayloadMap['permission.decision'];
    }
  | {
      type: 'elicitation';
      id: string;
      payload: EventPayloadMap['elicitation.request'];
    }
  | {
      type: 'verify';
      id: string;
      payload: EventPayloadMap['verify.result'];
    };

function buildItems(events: TypedNormalizedEvent[]): RenderItem[] {
  const items: RenderItem[] = [];
  const index = new Map<string, number>();
  for (const event of events) {
    if (event.kind === 'message.delta') {
      const previous = items.at(-1);
      if (
        previous?.type === 'message' &&
        previous.role === event.payload.role &&
        previous.turnId === event.payload.turnId
      ) {
        previous.text += event.payload.chunk;
      } else {
        items.push({
          type: 'message',
          id: `message-${event.seq}`,
          role: event.payload.role,
          text: event.payload.chunk,
          turnId: event.payload.turnId,
          createdAt: event.createdAt,
        });
      }
      continue;
    }
    if (event.kind === 'tool.call') {
      index.set(event.payload.callId, items.length);
      items.push({
        type: 'tool',
        id: event.payload.callId,
        name: event.payload.name,
        summary: event.payload.summaryLabel,
        argsPreview: event.payload.argsPreview,
        status: 'running',
      });
      continue;
    }
    if (event.kind === 'tool.result') {
      const position = index.get(event.payload.callId);
      const current = position === undefined ? undefined : items[position];
      if (current?.type === 'tool') {
        current.status = event.payload.status;
        current.durationMs = event.payload.durationMs;
        current.outputPreview = event.payload.outputPreview;
      }
      continue;
    }
    if (event.kind === 'permission.request') {
      index.set(event.payload.reqId, items.length);
      items.push({
        type: 'approval',
        id: event.payload.reqId,
        payload: event.payload,
      });
      continue;
    }
    if (event.kind === 'permission.decision') {
      const position = index.get(event.payload.reqId);
      const current = position === undefined ? undefined : items[position];
      if (current?.type === 'approval') current.decision = event.payload;
      continue;
    }
    if (event.kind === 'elicitation.request') {
      items.push({
        type: 'elicitation',
        id: event.payload.reqId,
        payload: event.payload,
      });
      continue;
    }
    if (event.kind === 'verify.result') {
      items.push({
        type: 'verify',
        id: `verify-${event.seq}`,
        payload: event.payload,
      });
    }
  }
  return items;
}

export const useSessionStore = defineStore('session', {
  getters: {
    itemsFor() {
      const runtime = useRuntimeStore();
      return (taskId: string) => buildItems(runtime.eventsFor(taskId));
    },
    latestApproval() {
      const runtime = useRuntimeStore();
      return (taskId: string) => {
        const items = buildItems(runtime.eventsFor(taskId));
        return [...items].reverse().find(
          (item): item is Extract<RenderItem, { type: 'approval' }> =>
            item.type === 'approval' && !item.decision,
        ) ?? null;
      };
    },
  },
});
