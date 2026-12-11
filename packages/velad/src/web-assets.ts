import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync, realpathSync, statSync } from 'node:fs';
import { extname, resolve, sep } from 'node:path';

const BOOTSTRAP_TTL_MS = 60_000;
const BOOTSTRAP_MAX_ENTRIES = 512;

/**
 * Single-use, short-lived codes that can be exchanged for the daemon token.
 * Each index.html response gets a fresh code, so a page reload always receives
 * a new one; the code is deleted on the first exchange attempt.
 */
export class BootstrapNonces {
  private readonly entries = new Map<string, number>();

  constructor(
    private readonly ttlMs = BOOTSTRAP_TTL_MS,
    private readonly maxEntries = BOOTSTRAP_MAX_ENTRIES,
    private readonly now: () => number = Date.now,
  ) {}

  issue(): string {
    const now = this.now();
    for (const [nonce, expiresAt] of this.entries) {
      if (expiresAt <= now) this.entries.delete(nonce);
    }
    while (this.entries.size >= this.maxEntries) {
      const oldest = this.entries.keys().next().value;
      if (oldest === undefined) break;
      this.entries.delete(oldest);
    }
    const nonce = randomBytes(24).toString('base64url');
    this.entries.set(nonce, now + this.ttlMs);
    return nonce;
  }

  consume(value: unknown): boolean {
    if (typeof value !== 'string' || value.length < 32 || value.length > 128) return false;
    const expiresAt = this.entries.get(value);
    if (expiresAt === undefined) return false;
    this.entries.delete(value);
    return expiresAt > this.now();
  }
}

const MIME: Record<string, string> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.map': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.webp': 'image/webp',
  '.ico': 'image/x-icon',
  '.woff': 'font/woff',
  '.woff2': 'font/woff2',
  '.txt': 'text/plain; charset=utf-8',
  '.wasm': 'application/wasm',
};

/** Read-only access to a built web bundle, scoped to its directory. */
export class WebAssets {
  readonly root: string;
  readonly indexPath: string;
  readonly nonces = new BootstrapNonces();
  private readonly indexHtml: string;

  constructor(directory: string) {
    const root = realpathSync(resolve(directory));
    const index = resolve(root, 'index.html');
    if (!existsSync(index) || !statSync(index).isFile()) {
      throw new Error(`VELA_WEB_DIR has no index.html: ${index}`);
    }
    this.root = root;
    this.indexPath = index;
    this.indexHtml = readFileSync(index, 'utf8');
  }

  /** Index HTML with a fresh bootstrap meta tag for this response. */
  index(): string {
    const nonce = this.nonces.issue();
    const meta = `<meta name="vela-bootstrap" content="${nonce}">`;
    return this.indexHtml.includes('</head>')
      ? this.indexHtml.replace('</head>', `  ${meta}\n  </head>`)
      : `${meta}\n${this.indexHtml}`;
  }

  /** Resolve a URL path to a real file inside the bundle, or null. */
  file(urlPath: string): { path: string; mime: string } | null {
    let decoded: string;
    try {
      decoded = decodeURIComponent(urlPath);
    } catch {
      return null;
    }
    if (!decoded.startsWith('/') || decoded.includes('\0')) return null;
    const target = resolve(this.root, `.${decoded}`);
    if (target !== this.root && !target.startsWith(this.root + sep)) return null;
    try {
      const real = realpathSync(target);
      if (real !== this.root && !real.startsWith(this.root + sep)) return null;
      if (!statSync(real).isFile()) return null;
      return { path: real, mime: MIME[extname(real).toLowerCase()] ?? 'application/octet-stream' };
    } catch {
      return null;
    }
  }

  /** SPA fallback only for extensionless client routes. */
  isClientRoute(urlPath: string): boolean {
    const last = urlPath.slice(urlPath.lastIndexOf('/') + 1);
    return last === '' || extname(last) === '';
  }
}
