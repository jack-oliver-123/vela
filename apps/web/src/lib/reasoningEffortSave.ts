/** 思考强度保存的乐观更新与陈旧响应判定。 */

export interface EffortSaveRequest {
  seq: number;
  taskId: string;
  previousEffort: string;
}

export interface EffortView {
  effort: string;
  error: string;
}

/** 乐观更新：先显示新选择并清除上一次错误。 */
export function startEffortSave(next: string): EffortView {
  return { effort: next, error: '' };
}

/**
 * 只有任务未切换且仍是最新一次保存时，异步响应才允许回滚或报错；
 * 旧 Promise 不得覆盖后续修改或新任务的思考强度。
 */
export function isCurrentEffortSave(
  request: Pick<EffortSaveRequest, 'seq' | 'taskId'>,
  current: { seq: number; taskId: string | undefined },
): boolean {
  return request.seq === current.seq && request.taskId === current.taskId;
}

/** 保存失败时回滚到修改前的可见值，并给出可见错误。 */
export function failEffortSave(request: EffortSaveRequest): EffortView {
  return { effort: request.previousEffort, error: '思考强度未保存' };
}
