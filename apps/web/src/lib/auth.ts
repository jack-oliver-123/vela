let token: string | null = null;
let pending: Promise<string> | null = null;
let hosted = false;

export function authToken(): string | null {
  return token;
}

export function authHeaders(): Record<string, string> {
  return token ? { 'X-Vela-Token': token } : {};
}

export function clearAuthToken(): void {
  token = null;
  pending = null;
}

export async function bootstrapAuth(): Promise<string> {
  if (token) return token;
  if (pending) return pending;
  const meta = document.querySelector<HTMLMetaElement>('meta[name="vela-bootstrap"]');
  if (!meta) {
    return hosted ? refreshAuth() : '';
  }
  hosted = true;
  const nonce = meta.content;
  meta.remove();
  pending = exchange(nonce)
    .finally(() => {
      pending = null;
    });
  return pending;
}

export async function renewRejectedToken(rejected: string): Promise<void> {
  if (token && token !== rejected) return;
  token = null;
  await refreshAuth();
}

function refreshAuth(): Promise<string> {
  pending ??= (async () => {
    const response = await fetch('/', { cache: 'no-store', mode: 'same-origin', redirect: 'error' });
    if (!response.ok) throw new Error(`重新获取本地授权失败：HTTP ${response.status}`);
    const html = new DOMParser().parseFromString(await response.text(), 'text/html');
    const nonce = html.querySelector<HTMLMetaElement>('meta[name="vela-bootstrap"]')?.content;
    if (!nonce) throw new Error('生产页面缺少本地引导码');
    return exchange(nonce);
  })().finally(() => { pending = null; });
  return pending;
}

async function exchange(nonce: string): Promise<string> {
  let response: Response;
  try {
    response = await fetch('/api/v1/bootstrap', {
      method: 'POST',
      mode: 'same-origin',
      redirect: 'error',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ nonce }),
    });
  } catch (error) {
    throw new Error(
      `无法连接本地 velad，请确认 vela start 正在运行（${(error as Error).message}）`,
    );
  }
  if (!response.ok) {
    throw new Error(`获取本地授权失败：HTTP ${response.status}`);
  }
  let body: { token?: unknown };
  try {
    body = await response.json() as { token?: unknown };
  } catch {
    throw new Error('获取本地授权失败：响应不是合法 JSON');
  }
  if (typeof body.token !== 'string' || !body.token) {
    throw new Error('获取本地授权失败：响应缺少 token');
  }
  token = body.token;
  return body.token;
}
