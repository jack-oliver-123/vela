import { expect, test } from 'vitest';
import { handoffContent, handoffTargets, sessionDraftKey, sessionDraftScope, SessionDraftStore } from './sessionHandoff';
import type { EnvironmentInfo, Task } from './types';

const local: EnvironmentInfo = {
  home:'C:/test/vela', environment:'', generation:0, disconnected:false, distros:[], distroError:null, mcpError:null, version:'fixture',
};
const task = (id: string, repo: string, state: string): Task => ({
  id, repo, state, title:'task', path:'', branch:'main', base:'main', slot:1, ports:{}, managed:true,
  engine:'fixture', updated:0, accepting_prompts:true, terminal_open:false,
});

test('handoff accepts only other active sessions from the current project', () => {
  const source = task('source','repo-a','WORKING');
  expect(handoffTargets(source, [
    source, task('target','repo-a','READY_FOR_REVIEW'), task('wrong','repo-b','WORKING'),
    task('sleep','repo-a','SLEEPING_DONE'), task('archive','repo-a','ARCHIVED'),
  ]).map(({id})=>id)).toEqual(['target']);
});

test('scopes same-ID drafts to their connected environment and repo', () => {
  const windows = sessionDraftScope(local)!;
  const wsl = sessionDraftScope({...local, environment:'Ubuntu'})!;
  expect(sessionDraftScope({...local, disconnected:true})).toBeNull();
  expect(sessionDraftScope({...local, home:''})).toBeNull();
  const store = new SessionDraftStore();
  store.set(sessionDraftKey(windows, {id:'same',repo:'repo-a'}),'Windows draft');
  expect(store.read(sessionDraftKey(wsl, {id:'same',repo:'repo-a'})).text).toBe('');
  expect(store.read(sessionDraftKey(windows, {id:'same',repo:'repo-b'})).text).toBe('');
});

test('preview content is typed only and guards the empty and unusually long cases', () => {
  expect(handoffContent('   ')).toBeNull();
  expect(handoffContent('abc\0')).toBeNull();
  expect(handoffContent('a'.repeat(8001))).toBeNull();
  expect(handoffContent('  明确交接事项  ')).toBe('明确交接事项');
});

test('existing text is never overwritten; stale revision fails; explicit append can be undone exactly', () => {
  const store = new SessionDraftStore();
  store.set('target', '现有草稿  ');
  const preview = store.read('target').revision;
  expect(store.placeHandoff('target', preview, '  手写交接  ', false)).toBe(false);
  expect(store.read('target').text).toBe('现有草稿  ');
  store.set('target', '修改后的草稿');
  expect(store.placeHandoff('target', preview, '手写交接', true)).toBe(false);
  expect(store.read('target').text).toBe('修改后的草稿');
  expect(store.placeHandoff('target', store.read('target').revision, '手写交接', true)).toBe(true);
  expect(store.read('target').text).toBe('修改后的草稿\n\n手写交接');
  expect(store.undoHandoff('target')).toBe(true);
  expect(store.read('target').text).toBe('修改后的草稿');
});

test('empty target accepts exact preview; later edits cannot be undone or erased by a stale send completion', () => {
  const store = new SessionDraftStore();
  expect(store.placeHandoff('target', 0, '新草稿', false)).toBe(true);
  const sent = store.read('target').revision;
  expect(store.read('target').beforeHandoff).toBe('');
  store.set('target', '用户编辑');
  expect(store.undoHandoff('target')).toBe(false);
  store.clearIfUnchanged('target', sent);
  expect(store.read('target').text).toBe('用户编辑');
  store.clearIfUnchanged('target', store.read('target').revision);
  expect(store.read('target').text).toBe('');
});

test('review placement stays local, needs explicit append and cannot undo a later edit', () => {
  const store = new SessionDraftStore();
  store.set('current', '原文  ');
  const first = store.read('current').revision;
  expect(store.placeReview('current', first, '行审查反馈', false)).toBe(false);
  store.set('current', '手改原文  ');
  expect(store.placeReview('current', first, '过期预览', true)).toBe(false);
  const second = store.read('current').revision;
  expect(store.placeReview('current', second, '行审查反馈', true)).toBe(true);
  expect(store.read('current').text).toBe('手改原文  \n\n行审查反馈');
  expect(store.read('other').text).toBe('');
  expect(store.undoHandoff('current')).toBe(false);
  expect(store.undoReview('current')).toBe(true);
  expect(store.read('current').text).toBe('手改原文  ');
  expect(store.placeReview('current', store.read('current').revision, '行审查反馈', true)).toBe(true);
  store.set('current', '新的手稿');
  expect(store.undoReview('current')).toBe(false);
  expect(store.read('current').text).toBe('新的手稿');
});
