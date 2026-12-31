import { useEffect, useRef, useState } from 'react';
import { api, PROVIDERS_CHANGED_EVENT } from '../lib/api';
import type { ModelSelection, Provider } from '../lib/types';

interface Props {
  taskId?: string;
  disabled?: boolean;
  onChanged: () => void;
  onError?: (message: string) => void;
}

export function ModelPicker({ taskId, disabled, onChanged, onError }: Props) {
  const [providers, setProviders] = useState<Provider[]>([]);
  const [selection, setSelection] = useState<ModelSelection | null>(null);
  const [effort, setEffort] = useState('');
  const [effortError, setEffortError] = useState('');
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  useEffect(() => {
    let active = true;
    const load = () => {
      void Promise.all([
        api.providers(),
        taskId ? api.taskModel(taskId) : api.defaultModel(),
        taskId ? api.taskReasoningEffort(taskId) : Promise.resolve(null),
      ])
        .then(([list, current, savedEffort]) => {
          if (!active) return;
          setProviders(list);
          setSelection(current);
          setEffort(savedEffort ?? '');
        })
        .catch((error) => {
          if (active) onErrorRef.current?.(String(error));
        });
    };
    load();
    const onProvidersChanged = () => load();
    window.addEventListener(PROVIDERS_CHANGED_EVENT, onProvidersChanged);
    return () => {
      active = false;
      window.removeEventListener(PROVIDERS_CHANGED_EVENT, onProvidersChanged);
    };
  }, [taskId]);

  const options = providers.flatMap((provider) =>
    provider.models.map((model) => ({
      providerId: provider.id,
      modelId: model.id,
      label: `${provider.name} · ${model.id}`,
    })),
  );
  const value = selection ? `${selection.providerId}::${selection.modelId}` : '';
  const hasValue = options.some(
    (option) => `${option.providerId}::${option.modelId}` === value,
  );

  const choose = (next: string) => {
    const [providerId, modelId] = next.split('::');
    if (!providerId || !modelId) return;
    const chosen: ModelSelection = { providerId, modelId };
    const previous = selection;
    setSelection(chosen);
    const action = taskId
      ? api.setTaskModel(taskId, chosen)
      : api.setDefaultModel(chosen);
    void action.then(onChanged).catch((error) => {
      setSelection(previous);
      onErrorRef.current?.(String(error));
    });
  };

  return (
    <div className="flex flex-col gap-1">
    <div className="flex items-center gap-1.5">
      <select
        aria-label="选择模型"
        className="h-7 max-w-[220px] rounded-[var(--radius-sm)] border border-border bg-card px-2 text-[12px] text-foreground"
        value={hasValue ? value : ''}
        disabled={disabled}
        onChange={(event) => choose(event.target.value)}
      >
        {!hasValue && (
          <option value="">{options.length === 0 ? '未配置模型' : '选择模型'}</option>
        )}
        {options.map((option) => (
          <option key={`${option.providerId}::${option.modelId}`} value={`${option.providerId}::${option.modelId}`}>
            {option.label}
          </option>
        ))}
      </select>
      {taskId && (
        <select
          aria-label="思考强度"
          className="h-7 rounded-[var(--radius-sm)] border border-border bg-card px-2 text-[12px] text-muted-foreground"
          value={effort}
          disabled={disabled}
          title="思考强度随下一次对话生效"
          onChange={(event) => {
            const next = event.target.value;
            const previousEffort = effort;
            setEffortError('');
            void api
              .setTaskReasoningEffort(taskId, next || null)
              .then(() => setEffort(next))
              .catch((error) => {
                event.currentTarget.value = previousEffort;
                setEffortError('思考强度未保存');
                onErrorRef.current?.(String(error));
              });
          }}
        >
          <option value="">思考：自动</option>
          <option value="low">思考：低</option>
          <option value="medium">思考：中</option>
          <option value="high">思考：高</option>
        </select>
      )}
    </div>
    {effortError && <span role="alert" className="text-[11px] text-danger">{effortError}</span>}
    </div>
  );
}
