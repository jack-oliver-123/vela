import { useId, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { clampReviewWidth, reviewPaneBounds, reviewPaneLayout } from '../lib/reviewPaneLayout';

export function ReviewSplit({ conversation, review }: { conversation: ReactNode; review: ReactNode }) {
  const container = useRef<HTMLDivElement | null>(null);
  const drag = useRef<{ pointer: number; x: number; width: number } | null>(null);
  const reviewId = useId();
  const [workspaceWidth, setWorkspaceWidth] = useState(0);
  const [preferredWidth, setPreferredWidth] = useState<number>(reviewPaneLayout.defaultWidth);
  const bounds = reviewPaneBounds(workspaceWidth);
  const reviewWidth = bounds ? clampReviewWidth(preferredWidth, bounds) : 0;
  const canFitSideBySide = bounds !== null;
  const hasReview = Boolean(review);
  const changeWidth = (requested: number) => {
    if (!bounds) return;
    const next = clampReviewWidth(requested, bounds);
    if (next !== reviewWidth) setPreferredWidth(next);
  };

  useLayoutEffect(() => {
    const root = container.current;
    if (!root) return;
    const measure = () => setWorkspaceWidth(root.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    return () => observer.disconnect();
  }, []);

  // If responsive reflow takes away the handle, pointer capture ends with it.
  useLayoutEffect(() => {
    if (!canFitSideBySide || !hasReview) drag.current = null;
  }, [canFitSideBySide, hasReview]);

  return (
    <div ref={container} className={`flex min-h-0 min-w-0 flex-1 overflow-hidden ${bounds ? '' : 'flex-col'}`}>
      {conversation}
      {review && bounds && (
        <div
          role="separator"
          aria-label="审查区宽度"
          aria-orientation="vertical"
          aria-controls={reviewId}
          aria-valuemin={bounds.min}
          aria-valuemax={bounds.max}
          aria-valuenow={reviewWidth}
          aria-valuetext={`${reviewWidth} 像素`}
          aria-disabled={bounds.min === bounds.max || undefined}
          tabIndex={bounds.min === bounds.max ? -1 : 0}
          className="group relative grid shrink-0 touch-none cursor-col-resize select-none place-items-center bg-transparent focus-visible:z-10 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary"
          style={{ width: reviewPaneLayout.separator }}
          onKeyDown={(event) => {
            const delta = event.key === 'ArrowLeft' ? reviewPaneLayout.keyStep : -reviewPaneLayout.keyStep;
            let requested: number;
            switch (event.key) {
              case 'ArrowLeft':
              case 'ArrowRight': requested = reviewWidth + delta; break;
              case 'Home': requested = bounds.min; break;
              case 'End': requested = bounds.max; break;
              default: return;
            }
            event.preventDefault();
            changeWidth(requested);
          }}
          onPointerDown={(event) => {
            if (!event.isPrimary || event.button !== 0 || bounds.min === bounds.max) return;
            event.preventDefault();
            event.currentTarget.focus();
            event.currentTarget.setPointerCapture(event.pointerId);
            drag.current = { pointer: event.pointerId, x: event.clientX, width: reviewWidth };
          }}
          onPointerMove={(event) => {
            const start = drag.current;
            if (start?.pointer !== event.pointerId) return;
            changeWidth(start.width + start.x - event.clientX);
          }}
          onLostPointerCapture={(event) => {
            if (drag.current?.pointer === event.pointerId) drag.current = null;
          }}
        >
          <span aria-hidden className="absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-border transition-colors duration-150 group-hover:bg-border-strong group-focus-visible:bg-primary" />
          <span aria-hidden className="relative h-6 w-[3px] rounded-full bg-transparent transition-colors duration-150 group-hover:bg-faint/60 group-focus-visible:bg-primary" />
        </div>
      )}
      {review && (
        <div
          id={reviewId}
          className={`flex min-h-0 min-w-0 shrink-0 overflow-hidden ${bounds ? '' : 'basis-[42%] border-t border-border'}`}
          style={bounds ? {width: reviewWidth} : undefined}
        >
          {review}
        </div>
      )}
    </div>
  );
}
