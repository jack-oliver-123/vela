/// <reference types="vite/client" />

interface Window {
  velaDesktop?: (action: 'minimize' | 'maximize' | 'hide' | 'drag' | 'toast' | 'attention' | 'clear') => Promise<void>;
}

declare module '*.vue' {
  import type { DefineComponent } from 'vue';
  const component: DefineComponent<Record<string, unknown>, Record<string, unknown>, unknown>;
  export default component;
}
