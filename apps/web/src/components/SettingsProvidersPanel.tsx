import { useCallback, useEffect, useState } from 'react';
import { api } from '../lib/api';
import type { ModelInfo, Provider, ProviderInput, ProviderTestResult } from '../lib/types';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Input } from './ui/input';

const PRESETS = [
  { id: 'openai', name: 'OpenAI' },
  { id: 'anthropic', name: 'Anthropic' },
  { id: 'deepseek', name: 'DeepSeek' },
  { id: 'kimi', name: 'Kimi (Moonshot)' },
  { id: 'qwen', name: 'Qwen (DashScope)' },
  { id: 'glm', name: 'GLM (Zhipu)' },
  { id: 'openrouter', name: 'OpenRouter' },
  { id: 'siliconflow', name: 'SiliconFlow' },
  { id: 'ollama', name: 'Ollama (Local)' },
];

const WIRE_APIS = [
  { id: 'openai_chat', name: 'OpenAI Chat Completions' },
  { id: 'openai_responses', name: 'OpenAI Responses' },
  { id: 'anthropic_messages', name: 'Anthropic Messages' },
];

const WIRE_LABELS: Record<string, string> = {
  openai_chat: 'OpenAI Chat',
  openai_responses: 'OpenAI Responses',
  anthropic_messages: 'Anthropic Messages',
};

const STATUS_LABELS: Record<string, string> = {
  untested: '未测试',
  verified: '已验证',
  failed: '失败',
};

interface Props {
  busy: boolean;
  onChanged: () => void;
  onBusy: (value: boolean) => void;
}

function parseLines(text: string): string[] {
  return text
    .split(/[\n,]/)
    .map((line) => line.trim())
    .filter(Boolean);
}

export function SettingsProvidersPanel({ busy, onChanged, onBusy }: Props) {
  const [providers, setProviders] = useState<Provider[]>([]);
  const [notice, setNotice] = useState<{ error: boolean; text: string } | null>(null);
  const [presetId, setPresetId] = useState('openai');
  const [presetKey, setPresetKey] = useState('');
  const [name, setName] = useState('');
  const [baseUrl, setBaseUrl] = useState('');
  const [wireApi, setWireApi] = useState('openai_chat');
  const [apiKey, setApiKey] = useState('');
  const [authHeader, setAuthHeader] = useState('');
  const [extraHeaders, setExtraHeaders] = useState('{}');
  const [extraQuery, setExtraQuery] = useState('{}');
  const [extraBody, setExtraBody] = useState('{}');
  const [sendReasoning, setSendReasoning] = useState(false);
  const [modelIds, setModelIds] = useState('');
  const [advanced, setAdvanced] = useState(false);
  const [keyDrafts, setKeyDrafts] = useState<Record<string, string>>({});

  const refresh = useCallback(async () => {
    try {
      setProviders(await api.providers());
    } catch (error) {
      setNotice({ error: true, text: String(error) });
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const run = async (action: () => Promise<void>) => {
    onBusy(true);
    setNotice(null);
    try {
      await action();
      await refresh();
      onChanged();
    } catch (error) {
      setNotice({ error: true, text: String(error) });
    } finally {
      onBusy(false);
    }
  };

  const addPreset = () =>
    void run(async () => {
      const provider = await api.createPresetProvider(presetId, presetKey.trim() || null);
      setPresetKey('');
      setNotice({ error: false, text: `已添加 ${provider.name}（${provider.models.length} 个预设模型）。` });
    });

  const addCustom = () =>
    void run(async () => {
      const models: ModelInfo[] = parseLines(modelIds).map((id) => ({ id }));
      const input: ProviderInput = {
        name: name.trim(),
        baseUrl: baseUrl.trim(),
        wireApi,
        apiKey: apiKey.trim() || null,
        authHeader: authHeader.trim() || null,
        extraHeaders: JSON.parse(extraHeaders || '{}'),
        extraQuery: JSON.parse(extraQuery || '{}'),
        extraBody: JSON.parse(extraBody || '{}'),
        sendReasoning,
        models,
      };
      await api.saveProvider(input);
      setName('');
      setBaseUrl('');
      setApiKey('');
      setModelIds('');
      setNotice({ error: false, text: '自定义提供商已保存。' });
    });

  const test = (id: string) =>
    void run(async () => {
      const result: ProviderTestResult = await api.testProvider(id);
      setNotice({ error: result.status !== 'verified', text: result.reason });
    });

  return (
    <div className="space-y-4 text-xs">
      {notice && (
        <div role={notice.error ? 'alert' : 'status'} className={`break-words ${notice.error ? 'text-danger' : 'text-muted-foreground'}`}>
          {notice.text}
        </div>
      )}

      <div className="space-y-2">
        <div className="font-medium">添加预设提供商</div>
        <div className="flex gap-2">
          <select
            aria-label="预设提供商"
            className="h-8 rounded-[var(--radius-sm)] border border-border bg-card px-2 text-xs"
            value={presetId}
            onChange={(event) => setPresetId(event.target.value)}
          >
            {PRESETS.map((item) => (
              <option key={item.id} value={item.id}>{item.name}</option>
            ))}
          </select>
          <Input
            aria-label="预设 API Key"
            type="password"
            placeholder="API Key（Ollama 可留空）"
            value={presetKey}
            disabled={busy}
            onChange={(event) => setPresetKey(event.target.value)}
          />
          <Button size="sm" disabled={busy} onClick={addPreset}>添加</Button>
        </div>
      </div>

      <div className="space-y-2 border-t border-border pt-3">
        <div className="font-medium">添加自定义提供商</div>
        <div className="grid grid-cols-2 gap-2">
          <Input aria-label="提供商名称" placeholder="名称" value={name} disabled={busy} onChange={(event) => setName(event.target.value)} />
          <select
            aria-label="Wire API"
            className="h-8 rounded-[var(--radius-sm)] border border-border bg-card px-2 text-xs"
            value={wireApi}
            onChange={(event) => setWireApi(event.target.value)}
          >
            {WIRE_APIS.map((item) => (
              <option key={item.id} value={item.id}>{item.name}</option>
            ))}
          </select>
          <Input aria-label="接口地址" className="col-span-2" placeholder="https://example.com/v1" value={baseUrl} disabled={busy} onChange={(event) => setBaseUrl(event.target.value)} />
          <Input aria-label="自定义 API Key" type="password" placeholder="API Key（本地服务可留空）" value={apiKey} disabled={busy} onChange={(event) => setApiKey(event.target.value)} />
          <Input aria-label="模型 ID 列表" placeholder="模型 ID，逗号或换行分隔" value={modelIds} disabled={busy} onChange={(event) => setModelIds(event.target.value)} />
        </div>
        <label className="flex items-center gap-2 text-muted-foreground">
          <input type="checkbox" checked={sendReasoning} onChange={(event) => setSendReasoning(event.target.checked)} />
          回传思考内容（reasoning_content，DeepSeek/Kimi 必需）
        </label>
        <button type="button" className="text-muted-foreground underline" onClick={() => setAdvanced((value) => !value)}>
          {advanced ? '收起高级设置' : '高级设置（鉴权头 / Query / 请求体）'}
        </button>
        {advanced && (
          <div className="grid grid-cols-2 gap-2">
            <Input aria-label="鉴权请求头" placeholder="鉴权头名，如 api-key" value={authHeader} disabled={busy} onChange={(event) => setAuthHeader(event.target.value)} />
            <Input aria-label="附加请求头 JSON" placeholder='{"X-Org":"..."}' value={extraHeaders} disabled={busy} onChange={(event) => setExtraHeaders(event.target.value)} />
            <Input aria-label="附加 Query JSON" placeholder='{"api-version":"2024-10-21"}' value={extraQuery} disabled={busy} onChange={(event) => setExtraQuery(event.target.value)} />
            <Input aria-label="附加请求体 JSON" placeholder='{"enable_thinking":false}' value={extraBody} disabled={busy} onChange={(event) => setExtraBody(event.target.value)} />
          </div>
        )}
        <Button size="sm" disabled={busy || !name.trim() || !baseUrl.trim()} onClick={addCustom}>保存自定义提供商</Button>
      </div>

      <div className="space-y-2 border-t border-border pt-3">
        <div className="font-medium">已配置提供商（{providers.length}）</div>
        {providers.length === 0 && <div className="text-muted-foreground">尚未添加提供商，添加后即可在 Vela 中选择模型对话。</div>}
        {providers.map((provider) => (
          <div key={provider.id} className="space-y-2 rounded-[var(--radius-md)] border border-border bg-card p-3">
            <div className="flex items-center gap-2">
              <span className="font-medium">{provider.name}</span>
              <Badge variant={provider.status === 'verified' ? 'success' : provider.status === 'failed' ? 'danger' : 'outline'}>{STATUS_LABELS[provider.status] ?? provider.status}</Badge>
              <span className="text-muted-foreground">{WIRE_LABELS[provider.wireApi] ?? provider.wireApi} · {provider.models.length} 个模型</span>
              <div className="ml-auto flex gap-1">
                <Button size="sm" variant="secondary" disabled={busy} onClick={() => test(provider.id)}>测试连接</Button>
                <Button size="sm" variant="ghost" className="text-danger" disabled={busy} onClick={() => void run(() => api.deleteProvider(provider.id))}>删除</Button>
              </div>
            </div>
            <div className="break-all text-muted-foreground">{provider.baseUrl}</div>
            {provider.reason && <div className="text-muted-foreground">{provider.reason}</div>}
            <div className="flex items-center gap-2">
              <Input
                aria-label={`更新 ${provider.name} API Key`}
                type="password"
                placeholder={provider.apiKeyConfigured ? '已保存密钥，输入新值以替换' : '输入 API Key'}
                value={keyDrafts[provider.id] ?? ''}
                disabled={busy}
                onChange={(event) => setKeyDrafts((current) => ({ ...current, [provider.id]: event.target.value }))}
              />
              <Button
                size="sm"
                variant="secondary"
                disabled={busy || !(keyDrafts[provider.id] ?? '').trim()}
                onClick={() =>
                  void run(async () => {
                    await api.setProviderApiKey(provider.id, (keyDrafts[provider.id] ?? '').trim());
                    setKeyDrafts((current) => ({ ...current, [provider.id]: '' }));
                  })
                }
              >
                保存密钥
              </Button>
              {provider.apiKeyConfigured && (
                <Button
                  size="sm"
                  variant="ghost"
                  className="text-danger"
                  disabled={busy}
                  onClick={() => void run(() => api.setProviderApiKey(provider.id, ''))}
                >
                  清除密钥
                </Button>
              )}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
