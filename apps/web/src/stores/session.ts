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

const projections = new WeakMap<TypedNormalizedEvent[], { items: RenderItem[]; index: Map<string, number>; consumed: number; snapshot: RenderItem[] }>();

function buildItems(events: TypedNormalizedEvent[]): RenderItem[] {
  let projection = projections.get(events);
  if (!projection || projection.consumed > events.length) {
    projection = { items: [], index: new Map(), consumed: 0, snapshot: [] };
    projections.set(events, projection);
  }
  if (projection.consumed === events.length) return projection.snapshot;
  const { items, index } = projection;
  for (; projection.consumed < events.length; projection.consumed++) {
    const event = events[projection.consumed]!;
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
      const position = index.get(event.payload.reqId);
      const current = position === undefined ? undefined : items[position];
      if (current?.type === 'elicitation') {
        current.payload = event.payload;
        continue;
      }
      index.set(event.payload.reqId, items.length);
      items.push({
        type: 'elicitation',
        id: event.payload.reqId,
        payload: event.payload,
      });
      continue;
    }
    if (event.kind === 'verify.result') {
      const id = event.payload.runId ? `${event.payload.runId}:${event.payload.stepIndex}` : `verify-${event.seq}`;
      const position = index.get(id);
      const current = position === undefined ? undefined : items[position];
      if (current?.type === 'verify') {
        current.payload = event.payload;
        continue;
      }
      index.set(id, items.length);
      items.push({
        type: 'verify',
        id,
        payload: event.payload,
      });
    }
  }
  projection.snapshot = items.slice();
  return projection.snapshot;
}

export const useSessionStore = defineStore('session', {
  getters: {
    itemsFor() {
      const runtime = useRuntimeStore();
      return (taskId: string) => buildItems(runtime.eventsFor(taskId));
    },
  },
});
