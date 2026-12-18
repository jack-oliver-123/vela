export interface TaskPlan {
  goal: string;
  steps: string;
  acceptance: string;
}

const trimmedLines = (value: string) => value.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);

export function buildTaskPlanPrompt(plan: TaskPlan): string | null {
  const goal = plan.goal.trim();
  const steps = trimmedLines(plan.steps);
  const acceptance = trimmedLines(plan.acceptance);
  if (!goal || (!steps.length && !acceptance.length)) return null;
  return [
    goal,
    steps.length ? '执行步骤：\n' + steps.map((line, index) => `${index + 1}. ${line}`).join('\n') : '',
    acceptance.length ? '验收条件：\n' + acceptance.map((line) => `- ${line}`).join('\n') : '',
  ].filter(Boolean).join('\n\n');
}
