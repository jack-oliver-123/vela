import { defineConfig, mergeConfig } from 'vitest/config';
import viteConfig from './vite.config';

// Merge the Vite config so the react/tailwind plugins apply to
// tests too; a standalone vitest config would shadow them.
export default mergeConfig(
  viteConfig,
  defineConfig({
    test: {
      // tests/*.test.cjs are node --test suites (run in the
      // ade-headless CI job), not vitest suites; vitest's default
      // include pattern picks them up and fails with "No test
      // suite found", which the pwsh step previously swallowed
      // behind the following build command.
      exclude: ['**/node_modules/**', '**/dist/**', 'tests/**/*.test.cjs'],
    },
  }),
);
