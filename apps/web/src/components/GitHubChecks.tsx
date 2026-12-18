import { invoke } from '@tauri-apps/api/core';
import { useState } from 'react';
import type { RemoteChecks } from '../lib/delivery-summary';
import { Button } from './ui/button';
import { Input } from './ui/input';

interface PullChecks extends RemoteChecks {
  title: string;
  head: string;
}

const states = { merged: '已合并', closed: '已关闭', draft: '草稿', open: '开放' };
const checkStates: Record<string, string> = {
  success: '通过', failure: '失败', pending: '等待中', queued: '排队中',
  in_progress: '进行中', completed: '已完成', cancelled: '已取消', skipped: '已跳过',
  timed_out: '超时', action_required: '需要处理', error: '出错', neutral: '中立',
};

export function GitHubChecks({ onResult }: { onResult?: (result: RemoteChecks | null) => void }) {
  const [url, setUrl] = useState('');
  const [loading, setLoading] = useState(false);
  const [result, setResult] = useState<PullChecks | null>(null);
  const [error, setError] = useState('');

  async function query() {
    setLoading(true);
    setResult(null);
    onResult?.(null);
    setError('');
    try {
      const queried = await invoke<PullChecks>('vela_github_pr_checks', { url });
      setResult(queried);
      onResult?.(queried);
    } catch (reason) {
      setError(typeof reason === 'string' ? reason : 'GitHub 查询未完成。');
    } finally {
      setLoading(false);
    }
  }

  return (
    <details className="shrink-0 space-y-2 text-xs">
      <summary className="cursor-pointer text-muted-foreground">GitHub PR / CI</summary>
      <form onSubmit={(event) => { event.preventDefault(); if (!loading && url.trim()) void query(); }}>
        <div className="flex gap-2">
          <Input aria-label="GitHub PR 链接" placeholder="https://github.com/owner/repo/pull/123"
            disabled={loading} value={url} maxLength={250}
            onChange={(event) => { setUrl(event.target.value); setResult(null); onResult?.(null); setError(''); }} />
          <Button type="submit" size="sm" variant="secondary" disabled={loading || !url.trim()}>
            {loading ? '查询中…' : '查询 PR / CI'}
          </Button>
        </div>
      </form>
      {!result && <p role="status" className="text-muted-foreground">
        {error || (loading ? '正在查询 GitHub…' : '未查询。仅支持公开 PR。')}
      </p>}
      {result && (
        <section aria-label="GitHub 查询结果" className="space-y-1">
          <p className="break-all">#{result.number} {result.title} · {states[result.state]}</p>
          <p className="text-muted-foreground">提交 <code>{result.head.slice(0, 12)}</code></p>
          {result.checks.length === 0 ? <p>暂无 CI 检查</p> : (
            <ul className="max-h-36 space-y-1 overflow-auto">
              {result.checks.map((check, index) => (
                <li key={index} className="break-all">{check.name} · {checkStates[check.state] ?? check.state}</li>
              ))}
            </ul>
          )}
          {result.truncated && <p>仅显示每类前 100 项。</p>}
        </section>
      )}
    </details>
  );
}
