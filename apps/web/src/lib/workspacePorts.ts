import type { Task } from './types';

// This is an allocation snapshot, never proof that a service is listening.
export function workspacePortRows(task: Pick<Task, 'managed' | 'slot' | 'ports'>, local: boolean) {
  if (!task.managed || task.slot == null) return [];
  return Object.entries(task.ports ?? {})
    .filter(([, port]) => Number.isInteger(port) && port >= 1 && port <= 65535)
    .map(([name, port]) => ({ name, value: local ? `127.0.0.1:${port}` : String(port) }));
}
