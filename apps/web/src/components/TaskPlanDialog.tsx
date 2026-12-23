import { useEffect, useRef, useState } from 'react';
import { ListTodo } from 'lucide-react';
import { buildTaskPlanPrompt, type TaskPlan } from '../lib/taskPlan';
import { Button } from './ui/button';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from './ui/dialog';
import { Textarea } from './ui/input';

interface TaskPlanDialogProps {
  draft: string;
  applied: TaskPlan | null;
  disabled: boolean;
  onApply: (plan: TaskPlan) => void;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}

export function TaskPlanDialog({
  draft,
  applied,
  disabled,
  onApply,
  open: controlledOpen,
  onOpenChange,
}: TaskPlanDialogProps) {
  const [internalOpen, setInternalOpen] = useState(false);
  const controlled = controlledOpen !== undefined;
  const open = controlled ? controlledOpen : internalOpen;
  const [reviewing, setReviewing] = useState(false);
  const [plan, setPlan] = useState<TaskPlan>({ goal: '', steps: '', acceptance: '' });
  const prevOpenRef = useRef(false);
  const prompt = buildTaskPlanPrompt(plan);
  useEffect(() => {
    if (controlled && open && !prevOpenRef.current) {
      setPlan(applied ?? { goal: draft, steps: '', acceptance: '' });
      setReviewing(false);
    }
    prevOpenRef.current = open;
  }, [controlled, open, applied, draft]);
  const setOpenFresh = (next: boolean) => {
    if (next) {
      setPlan(applied ?? { goal: draft, steps: '', acceptance: '' });
      setReviewing(false);
    }
    if (!controlled) setInternalOpen(next);
    onOpenChange?.(next);
  };

  return (
    <Dialog open={open} onOpenChange={setOpenFresh}>
      {!controlled && (
        <DialogTrigger asChild>
          <Button type="button" variant="ghost" size="sm" disabled={disabled}>
            <ListTodo size={14} /> {applied ? '编辑计划' : '制定计划'}
          </Button>
        </DialogTrigger>
      )}
      <DialogContent className="block max-w-[600px] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>{reviewing ? '审阅任务计划' : '制定任务计划'}</DialogTitle>
          <DialogDescription>
            {reviewing ? '这是开始会话时将发送给 Agent 的完整消息。' : '写下目标，再补充执行步骤或验收条件。'}
          </DialogDescription>
        </DialogHeader>
        {reviewing ? (
          <pre aria-label="完整计划消息" className="my-4 max-h-[48vh] overflow-auto whitespace-pre-wrap break-words rounded-[var(--radius-md)] border border-border bg-subtle p-3 font-mono text-xs">
            {prompt}
          </pre>
        ) : (
          <div className="my-4 grid gap-3">
            {([
              ['goal', '任务目标', '用一句话描述要完成的事'],
              ['steps', '执行步骤', '每行一个步骤'],
              ['acceptance', '验收条件', '每行一个验收条件'],
            ] as const).map(([key, label, placeholder]) => (
              <label key={key} className="grid gap-1 text-sm font-medium">
                {label}
                <Textarea
                  value={plan[key]}
                  onChange={(event) => setPlan({ ...plan, [key]: event.currentTarget.value })}
                  placeholder={placeholder}
                  rows={key === 'goal' ? 2 : 3}
                  className="min-h-0"
                />
              </label>
            ))}
          </div>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" variant="ghost" onClick={() => setOpenFresh(false)}>取消</Button>
          {reviewing ? (
            <>
              <Button type="button" variant="secondary" onClick={() => setReviewing(false)}>返回编辑</Button>
              <Button type="button" disabled={disabled || !prompt} onClick={() => {
                if (!prompt) return;
                onApply(plan);
                setOpenFresh(false);
              }}>
                应用计划
              </Button>
            </>
          ) : (
            <Button type="button" disabled={!prompt} onClick={() => setReviewing(true)}>审阅计划</Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
