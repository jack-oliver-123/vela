export const stateLabels: Record<string, { label: string; variant: 'info' | 'warning' | 'secondary' | 'outline' | 'success' }> = {
  WORKING: { label: '运行中', variant: 'info' },
  NEEDS_YOU: { label: '需要你', variant: 'warning' },
  VERIFYING: { label: '验收中', variant: 'info' },
  READY_FOR_REVIEW: { label: '待审查', variant: 'secondary' },
  SLEEPING_DONE: { label: '已休眠', variant: 'outline' },
};
