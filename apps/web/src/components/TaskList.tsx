import { useState } from 'react';
import { ArrowUpRight, CircleCheck, CircleDashed, CirclePause, Clock3, GitBranch, Hand, ListChecks } from 'lucide-react';
import type { Task } from '../lib/types';
import { cn, relativeTime } from '../lib/utils';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs';

const states: Record<string, { label: string; icon: typeof Hand; tone: string }> = {
  NEEDS_YOU: { label: '需要你', icon: Hand, tone: 'text-amber' },
  WORKING: { label: '运行中', icon: CircleDashed, tone: 'text-info' },
  VERIFYING: { label: '验收中', icon: ListChecks, tone: 'text-info' },
  READY_FOR_REVIEW: { label: '待审查', icon: CircleCheck, tone: 'text-success' },
  SLEEPING_DONE: { label: '已休眠', icon: CirclePause, tone: 'text-muted-foreground' },
};

export function TaskList({ tasks, onOpen }: { tasks: Task[]; onOpen: (id: string) => void }) {
  const [filter, setFilter] = useState('all');
  const groups = [
    { id: 'all', title: '全部会话', rows: tasks },
    { id: 'active', title: '进行中', rows: tasks.filter((task) => ['WORKING', 'VERIFYING'].includes(task.state)) },
    { id: 'pending', title: '需要你', rows: tasks.filter((task) => task.state === 'NEEDS_YOU') },
  ];
  if (!tasks.length) return null;
  return (
    <Tabs value={filter} onValueChange={setFilter} className="mt-7">
      <TabsList aria-label="筛选会话">
        {groups.map(({ id, title, rows }) => (
          <TabsTrigger key={id} value={id}>
            {title}
            <span className={cn('ml-2 tabular-nums', id === 'pending' && rows.length > 0 ? 'text-amber' : 'text-muted-foreground')}>
              {rows.length}
            </span>
          </TabsTrigger>
        ))}
      </TabsList>
      {groups.map(({ id, rows }) => (
        <TabsContent key={id} value={id}>
          {!rows.length && <p className="py-8 text-sm text-muted-foreground">{id === 'pending' ? '没有需要处理的会话' : '没有进行中的会话'}</p>}
          {rows.map((task) => {
            const state = states[task.state] ?? { label: task.state, icon: Clock3, tone: 'text-muted-foreground' };
            const Icon = state.icon;
            return (
              <button
                key={task.id}
                className="task-line group"
                onClick={() => onOpen(task.id)}
                title={task.title}
              >
                <Icon className={state.tone} size={17} />
                <span className="truncate font-medium">{task.title}</span>
                <span className="task-branch flex min-w-0 items-center gap-1.5 font-mono text-xs text-muted-foreground">
                  <GitBranch size={13} />
                  <span className="truncate">{task.branch || 'local'}</span>
                </span>
                <span className={cn('text-xs', state.tone)}>{state.label}</span>
                <span className="text-right text-xs tabular-nums text-muted-foreground">{relativeTime(task.updated)}</span>
                <ArrowUpRight size={15} className="text-muted-foreground group-hover:text-foreground" />
              </button>
            );
          })}
        </TabsContent>
      ))}
    </Tabs>
  );
}
