import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import tailwindcss from '@tailwindcss/vite';
import vue from '@vitejs/plugin-vue';
import type { ProxyOptions } from 'vite';
import { defineConfig } from 'vitest/config';

function velaToken(): string {
  try {
    return JSON.parse(
      readFileSync(join(homedir(), '.vela', 'velad.lock.json'), 'utf8'),
    ).token as string;
  } catch {
    return '';
  }
}

function addAuthHeader(proxyRequest: { setHeader(name: string, value: string): void }) {
  const token = velaToken();
  if (token) proxyRequest.setHeader('X-Vela-Token', token);
}

const target = process.env.VELA_URL || 'http://127.0.0.1:47810';
const proxy: Record<string, ProxyOptions> = {
  '/api': {
    target,
    configure(instance) {
      instance.on('proxyReq', addAuthHeader);
    },
  },
  '/ws': {
    target,
    ws: true,
    configure(instance) {
      instance.on('proxyReq', addAuthHeader);
      instance.on('proxyReqWs', (proxyRequest) => {
        const token = velaToken();
        if (token) {
          proxyRequest.setHeader(
            'Sec-WebSocket-Protocol',
            `vela, token.${token}`,
          );
        }
      });
    },
  },
};

export default defineConfig({
  plugins: [vue({ template: { transformAssetUrls: { includeAbsolute: false } } }), tailwindcss()],
  test: {
    environment: 'jsdom',
    environmentOptions: { jsdom: { url: 'http://127.0.0.1:47810/' } },
  },
  server: {
    host: '127.0.0.1',
    port: 15173,
    strictPort: true,
    proxy,
  },
});
