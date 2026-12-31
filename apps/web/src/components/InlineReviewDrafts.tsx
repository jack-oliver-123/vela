import { useState, useSyncExternalStore } from 'react';
import {
  exportReviewFeedback,
  formatReviewPlacement,
  inlineDraftStore,
  MAX_REVIEW_COMMENT_LENGTH,
  reviewAnchorLabel,
  type ReviewAnchor,
  type ReviewDraft,
  type ReviewDraftPlacement,
} from '../lib/inlineReview';
import { Button } from './ui/button';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './ui/dialog';
import { Textarea } from './ui/input';

export type InlineReviewStart = { anchor: ReviewAnchor; revision: number } | true;

export function InlineReviewDrafts({ start, scope, diff, revision, ready, drafts, reviewPlacement, returnFocus, onClose }: {
  start: InlineReviewStart;
  scope: string;
  diff: string;
  revision: number;
  ready: boolean;
  drafts: readonly ReviewDraft[];
  reviewPlacement?: ReviewDraftPlacement;
  returnFocus: HTMLElement | null;
  onClose: () => void;
}) {
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogContent
        className="w-[min(92vw,540px)] gap-3"
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          if (returnFocus?.isConnected) returnFocus.focus();
        }}
      >
        <InlineReviewContents start={start} scope={scope} diff={diff} revision={revision} ready={ready} drafts={drafts}
          reviewPlacement={reviewPlacement} onClose={onClose} />
      </DialogContent>
    </Dialog>
  );
}

function InlineReviewContents({ start, scope, diff, revision, ready, drafts, reviewPlacement, onClose }: {
  start: InlineReviewStart;
  scope: string;
  diff: string;
  revision: number;
  ready: boolean;
  drafts: readonly ReviewDraft[];
  reviewPlacement?: ReviewDraftPlacement;
  onClose: () => void;
}) {
  const [selected, setSelected] = useState<Exclude<InlineReviewStart, true> | ReviewDraft | null>(
    start === true ? null : start,
  );
  const [comment, setComment] = useState('');
  const [feedback, setFeedback] = useState('');
  const [showManualCopy, setShowManualCopy] = useState(false);
  const fresh = draftCanSave(selected);
  const exportText = ready ? exportReviewFeedback(drafts) : '';
  const [preview, setPreview] = useState<{
    draftList: readonly ReviewDraft[];
    diffRevision: number;
    messageRevision: number;
    text: string;
  } | null>(null);
  const [append, setAppend] = useState(false);
  const message = useSyncExternalStore(
    reviewPlacement?.subscribe ?? (() => () => {}),
    () => reviewPlacement?.read(),
  );
  const currentPreview = preview && ready && !selected && reviewPlacement
    && preview.diffRevision === revision && preview.draftList === drafts
    && preview.messageRevision === message?.revision ? preview : null;
  const proposedText = ready ? formatReviewPlacement(drafts) : null;

  function previewPlacement() {
    if (!proposedText || !message || selected) return;
    setAppend(false);
    setFeedback('');
    setPreview({draftList: drafts, diffRevision: revision, messageRevision: message.revision, text: proposedText});
  }

  function place() {
    if (!currentPreview || !reviewPlacement || (message?.text && !append)) return;
    // Check the live review store as well as the projected props; the draft store
    // separately compare-and-swaps the current composer revision.
    if (inlineDraftStore.read(scope) !== currentPreview.draftList
      || !reviewPlacement.apply(currentPreview.messageRevision, currentPreview.text, append)) {
      setPreview(null);
      setFeedback('审查草稿或消息已变化，请重新预览。');
      return;
    }
    onClose();
  }


  function draftCanSave(draft: typeof selected) {
    return draft && ('id' in draft || (ready && draft.revision === revision));
  }

  const saveDraft = () => {
    if (!draftCanSave(selected) || !selected || !comment.trim()) return;
    if ('id' in selected) {
      inlineDraftStore.edit(scope, selected.id, comment.trim());
    } else if (!inlineDraftStore.add(scope, diff, selected.anchor, comment.trim())) {
      setFeedback('本窗口草稿已达上限，请先删除不需要的草稿。');
      return;
    }
    setSelected(null);
    setComment('');
    setFeedback('已保存草稿。');
  };

  const copy = async () => {
    if (!exportText) return;
    try {
      await navigator.clipboard.writeText(exportText);
      setFeedback(drafts.some((draft) => draft.stale) ? '已复制可用草稿，未包含过期草稿。' : '已复制审查反馈。');
    } catch {
      setShowManualCopy(true);
      setFeedback('无法访问剪贴板，可手动复制。');
    }
  };

  return (
    <>
      <DialogHeader>
        <DialogTitle>行审查草稿</DialogTitle>
        <DialogDescription>仅保留在当前窗口，不会发送给 Agent。</DialogDescription>
      </DialogHeader>
      <div className="min-h-0 space-y-3 overflow-y-auto">
        {selected && (
          <form className="space-y-2" onSubmit={(event) => { event.preventDefault(); saveDraft(); }}>
            <div className="break-all text-xs text-muted-foreground">{reviewAnchorLabel(selected.anchor)}</div>
            <Textarea
              aria-label="审查评论"
              placeholder="写下建议"
              maxLength={MAX_REVIEW_COMMENT_LENGTH}
              value={comment}
              onChange={(event) => setComment(event.currentTarget.value)}
            />
            {!fresh && (
              <p role="status" className="text-xs text-muted-foreground">
                {ready ? '改动已变化，请关闭后重新选择行。' : '当前 Diff 尚未确认，暂不能保存。'}
              </p>
            )}
            <div className="flex gap-2">
              <Button size="sm" disabled={!fresh || !comment.trim()} type="submit">保存评论</Button>
              <Button size="sm" variant="ghost" type="button" onClick={() => { setSelected(null); setComment(''); }}>取消编辑</Button>
            </div>
          </form>
        )}
        {drafts.length === 0 && !selected && <p className="text-xs text-muted-foreground">还没有草稿。可从差异中的某一行开始。</p>}
        {drafts.length > 0 && (
          <ul className="space-y-2">
            {drafts.map((draft) => (
              <li key={draft.id} className="space-y-1 border-t border-border pt-2">
                <div className="break-all text-xs text-muted-foreground">
                  {reviewAnchorLabel(draft.anchor)}
                  {draft.stale && <span className="ml-2 font-medium text-danger">锚点已过期</span>}
                </div>
                <p className="whitespace-pre-wrap break-words text-sm">{draft.comment}</p>
                <div className="flex gap-2">
                  <Button size="sm" variant="ghost" onClick={() => { setSelected(draft); setComment(draft.comment); }}>编辑评论</Button>
                  <Button size="sm" variant="ghost" onClick={() => {
                    inlineDraftStore.remove(scope, draft.id);
                    if (selected && 'id' in selected && selected.id === draft.id) { setSelected(null); setComment(''); }
                    setFeedback('已删除草稿。');
                  }}>删除评论</Button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
      {drafts.length > 0 && (
        <div className="space-y-2 border-t border-border pt-2">
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="secondary" disabled={!exportText} onClick={copy}>复制审查反馈</Button>
            <Button size="sm" variant="ghost" disabled={!reviewPlacement || !proposedText || !!selected}
              onClick={previewPlacement}>预览到消息草稿</Button>
          </div>
          {exportText && !proposedText && <p className="text-xs text-muted-foreground">反馈太长或含无效字符，可先复制需要的部分。</p>}
          {preview && !currentPreview && <p role="status" className="text-xs text-muted-foreground">审查草稿或消息已变化，请重新预览。</p>}
          {currentPreview && (
            <div className="space-y-2">
              <Textarea aria-label="审查消息预览" value={currentPreview.text} readOnly rows={4} />
              <p className="text-xs text-muted-foreground">只放入当前会话，不会发送。</p>
              {message?.text && (
                <label className="flex items-center gap-2 text-xs">
                  <input type="checkbox" checked={append} onChange={(event) => setAppend(event.currentTarget.checked)} />
                  追加到现有消息草稿
                </label>
              )}
              <Button size="sm" disabled={!!message?.text && !append} onClick={place}>放入当前消息草稿</Button>
            </div>
          )}
          {!ready && <span className="ml-2 text-xs text-muted-foreground">当前 Diff 尚未确认。</span>}
          {showManualCopy && exportText && <Textarea aria-label="审查反馈" value={exportText} readOnly />}
        </div>
      )}
      {feedback && <p role="status" className="text-xs text-muted-foreground">{feedback}</p>}
    </>
  );
}
