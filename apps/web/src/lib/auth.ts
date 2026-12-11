/**
 * The daemon-served page carries a single-use bootstrap code. Exchange it for
 * the daemon token and keep that token in this module only: never in the URL,
 * storage, cookies, or logs. A reload receives a fresh code and exchanges it
 * again, so the user never copies a token.
 */
let token: string | null = null;
let pending: Promise<void> | null = null;

export function getAuthToken(): string | null {
  return token;
}

export function bootstrapAuth(): Promise<void> {
  if (pending) return pending;
  const meta = document.querySelector<HTMLMetaElement>('meta[name="vela-bootstrap"]');
  if (!meta) {
    // Vite dev/preview proxies inject credentials; the page itself holds none.
    pending = Promise.resolve();
    return pending;
  }
  const nonce = meta.content;
  meta.remove();
  pending = (async () => {
    const response = await fetch('/api/v1/bootstrap', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ nonce }),
    });
    if (!response.ok) {
      throw new Error(`Web bootstrap failed (HTTP ${response.status})`);
    }
    const body = (await response.json()) as { token?: unknown };
    if (typeof body.token !== 'string' || !body.token) {
      throw new Error('Web bootstrap returned no token');
    }
    token = body.token;
  })();
  return pending;
}
