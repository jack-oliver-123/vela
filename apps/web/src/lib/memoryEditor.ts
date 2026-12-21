/**
 * 设置页记忆编辑器的作用域隔离状态机。
 *
 * 记忆有会话/项目两个作用域，文本与 CAS 期望值必须始终绑定同一作用域：
 * 切换作用域后旧文本不得写入新作用域，后台刷新也不得覆盖未保存编辑。
 */

export interface MemoryScope {
  taskId: string;
  project: boolean;
}

export interface MemoryDraft {
  text: string;
  /** 加载时读到的原文，保存时作为 CAS 期望值。 */
  expected: string;
}

export type MemoryEditorStatus = 'loading' | 'ready' | 'failed';

export interface MemoryEditorState extends MemoryDraft {
  scope: MemoryScope;
  status: MemoryEditorStatus;
  /** 本作用域是否存在已加载/已编辑的草稿；无草稿时 text 为隔离用的空文本。 */
  hasDraft: boolean;
}

export const memoryScopeKey = (scope: MemoryScope): string =>
  `${scope.taskId}:${scope.project ? 'project' : 'session'}`;

export const sameMemoryScope = (a: MemoryScope, b: MemoryScope): boolean =>
  a.taskId === b.taskId && a.project === b.project;

export const isMemoryDirty = (state: MemoryEditorState): boolean =>
  state.hasDraft && state.text !== state.expected;

/**
 * 开始加载某作用域：立即隔离到该作用域（无缓存草稿时文本为空），
 * 加载完成前 canSaveMemory 为 false，旧作用域文本无从串写。
 */
export function beginMemoryLoad(
  scope: MemoryScope,
  cached?: MemoryDraft,
): MemoryEditorState {
  return {
    scope,
    status: 'loading',
    hasDraft: cached !== undefined,
    text: cached?.text ?? '',
    expected: cached?.expected ?? '',
  };
}

/**
 * 应用加载结果。作用域已切换（迟到响应）时原样返回当前状态；
 * 本作用域有未保存修改时保留草稿与原 CAS 期望值，不被刷新覆盖
 * （后端内容若已变化，保存时 CAS 会拒绝，不会静默覆盖）。
 */
export function applyMemoryLoad(
  state: MemoryEditorState,
  scope: MemoryScope,
  loadedText: string,
): MemoryEditorState {
  if (!sameMemoryScope(state.scope, scope)) return state;
  if (isMemoryDirty(state)) return { ...state, status: 'ready' };
  return { scope, status: 'ready', hasDraft: true, text: loadedText, expected: loadedText };
}

/** 加载失败：保留本作用域草稿供查看，但禁止保存，直到重新加载成功。 */
export function applyMemoryLoadFailure(
  state: MemoryEditorState,
  scope: MemoryScope,
): MemoryEditorState {
  if (!sameMemoryScope(state.scope, scope)) return state;
  return { ...state, status: 'failed' };
}

export function editMemoryText(
  state: MemoryEditorState,
  text: string,
): MemoryEditorState {
  return { ...state, text, hasDraft: true };
}

/** 只有当前作用域已成功加载时才允许保存。 */
export function canSaveMemory(
  state: MemoryEditorState | null,
  scope: MemoryScope,
): boolean {
  return state !== null && state.status === 'ready' && sameMemoryScope(state.scope, scope);
}

/**
 * 保存成功后只推进保存作用域的 CAS 期望值；保存期间切换了作用域时
 * 不得把期望值写进新作用域。保存期间继续编辑的文本保持 dirty。
 */
export function applyMemorySaveSuccess(
  state: MemoryEditorState,
  scope: MemoryScope,
  savedText: string,
): MemoryEditorState {
  if (!sameMemoryScope(state.scope, scope)) return state;
  return { ...state, expected: savedText, hasDraft: true };
}

export interface MemoryToggleState {
  taskId: string;
  enabled: boolean;
  /** 是否已成功读到该任务的开关状态；未读到前不允许切换。 */
  loaded: boolean;
}

/** 应用开关加载结果；任务已切换时丢弃迟到响应。 */
export function applyMemoryEnabledLoad(
  state: MemoryToggleState | null,
  taskId: string,
  enabled: boolean,
): MemoryToggleState | null {
  if (state !== null && state.taskId !== taskId) return state;
  return { taskId, enabled, loaded: true };
}

/** 开关写入失败时回滚乐观更新；期间已切换任务或再次切换则不回滚。 */
export function rollbackMemoryToggle(
  state: MemoryToggleState | null,
  taskId: string,
  attempted: boolean,
  previous: boolean,
): MemoryToggleState | null {
  if (state === null || state.taskId !== taskId || state.enabled !== attempted) {
    return state;
  }
  return { ...state, enabled: previous };
}
