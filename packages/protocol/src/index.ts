export type TaskMode = 'vela' | 'agents';
export type ExecMode = 'worktree' | 'local';
export type SandboxTier = 'readOnly' | 'workspaceWrite' | 'externalSandbox';
export type TaskState =
  | 'WORKING'
  | 'NEEDS_YOU'
  | 'VERIFYING'
  | 'READY_FOR_REVIEW'
  | 'SLEEPING_DONE';

export type PolicyDecision = 'Allow' | 'Ask' | 'Deny';

export type NormalizedEventKind =
  | 'message.delta'
  | 'tool.call'
  | 'tool.result'
  | 'permission.request'
  | 'permission.decision'
  | 'elicitation.request'
  | 'verify.result'
  | 'checkpoint.created'
  | 'task.state_changed';

export interface NormalizedEvent<T = unknown> {
  seq: number;
  taskId: string;
  sessionId: string;
  kind: NormalizedEventKind;
  payload: T;
  createdAt: number;
}
