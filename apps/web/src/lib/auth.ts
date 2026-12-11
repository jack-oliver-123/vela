let token: string | null = null;
let pending: Promise<string> | null = null;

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
    // Vite dev/preview proxies inject credentials; the page itself holds none.
    return '';
  }
  const nonce = meta.content;
  pending = exchange(nonce)
    .then((value) => {
      meta.remove();
      return value;
    })
    .finally(() => {
      pending = null;
    });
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
