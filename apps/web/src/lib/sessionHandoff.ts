import type { EnvironmentInfo, Task } from './types';

export const MAX_HANDOFF_LENGTH = 8000;
const unavailableStates = new Set(['SLEEPING_DONE', 'ARCHIVED', 'ARCHIVING']);

export function sessionDraftScope(environment: EnvironmentInfo | null): string | null {
  return environment?.home && !environment.disconnected
    ? JSON.stringify([environment.home, environment.environment]) : null;
}

export function sessionDraftKey(scope: string, task: Pick<Task, 'id' | 'repo'>): string {
  return JSON.stringify([scope, task.repo, task.id]);
}

export function handoffTargets(source: Pick<Task, 'id' | 'repo'>, tasks: readonly Task[]): Task[] {
  return tasks.filter((task) => task.id !== source.id && task.repo === source.repo && !unavailableStates.has(task.state));
}

export function handoffContent(value: string): string | null {
  const text = value.trim();
  return text && text.length <= MAX_HANDOFF_LENGTH && !text.includes('\0') ? text : null;
}

interface SessionDraft {
  revision: number;
  text: string;
  beforeHandoff?: string;
  beforeReview?: string;
  // A remounted composer must not send an expired approval reply as a message.
  approvalReply?: boolean;
}

const emptyDraft: SessionDraft = { revision: 0, text: '' };

// Composer and temporary handoff drafts remain in this window only.
export class SessionDraftStore {
  private readonly entries = new Map<string, SessionDraft>();
  private readonly listeners = new Set<() => void>();
  private version = 0;

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  snapshot = () => this.version;

  read(key: string | null): SessionDraft {
    return key ? this.entries.get(key) ?? emptyDraft : emptyDraft;
  }

  private replace(key: string, text: string, undo?: { kind: 'handoff' | 'review'; previous: string }, approvalReply = false) {
    this.entries.set(key, {
      text,
      revision: ++this.version,
      approvalReply,
      beforeHandoff: undo?.kind === 'handoff' ? undo.previous : undefined,
      beforeReview: undo?.kind === 'review' ? undo.previous : undefined,
    });
    for (const listener of this.listeners) listener();
  }

  set(key: string, text: string, approvalReply = false) {
    if (text !== this.read(key).text) this.replace(key, text, undefined, approvalReply);
    return this.read(key).revision;
  }

  clearIfUnchanged(key: string, expected: number) {
    if (this.read(key).revision === expected) this.replace(key, '');
  }

  placeHandoff(key: string, expected: number, input: string, append: boolean): boolean {
    return this.placeAppendix('handoff', key, expected, input, append);
  }

  placeReview(key: string, expected: number, input: string, append: boolean): boolean {
    return this.placeAppendix('review', key, expected, input, append);
  }

  private placeAppendix(kind: 'handoff' | 'review', key: string, expected: number, input: string, append: boolean): boolean {
    const previous = this.read(key);
    const text = handoffContent(input);
    if (previous.revision !== expected || !text || (previous.text !== '' && !append)) return false;
    const placed = previous.text === '' ? text : `${previous.text}\n\n${text}`;
    this.replace(key, placed, {kind, previous: previous.text}, previous.approvalReply);
    return true;
  }

  undoReview(key: string): boolean {
    const entry = this.read(key);
    if (entry.beforeReview === undefined) return false;
    this.replace(key, entry.beforeReview, undefined, entry.approvalReply);
    return true;
  }

  undoHandoff(key: string): boolean {
    const entry = this.read(key);
    if (entry.beforeHandoff === undefined) return false;
    this.replace(key, entry.beforeHandoff, undefined, entry.approvalReply);
    return true;
  }
}

export interface HandoffPlacement {
  targetId: string;
  text: string;
  revision: number;
  append: boolean;
}
