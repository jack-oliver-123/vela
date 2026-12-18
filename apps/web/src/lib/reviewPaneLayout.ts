export const reviewPaneLayout = {
  defaultWidth: 440,
  minReview: 260,
  minConversation: 280,
  separator: 24,
  keyStep: 24,
} as const;

export function reviewPaneBounds(workspace: number) {
  const min = reviewPaneLayout.minReview;
  const max = Math.floor(workspace) - reviewPaneLayout.minConversation - reviewPaneLayout.separator;
  return max < min ? null : { min, max };
}

export function clampReviewWidth(width: number, {min, max}: {min: number; max: number}) {
  return Math.min(max, Math.max(min, Math.round(width)));
}
