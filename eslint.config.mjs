import tsParser from '@typescript-eslint/parser';

/**
 * Root config for the TypeScript packages (`packages/*`). `apps/web` keeps its
 * own config with the Vue plugin; ESLint resolves the nearest config file.
 *
 * Rules stay deliberately narrow: tsc already covers types, so this gate only
 * catches mistakes the compiler accepts and the reviewer would otherwise miss.
 */
export default [
  { ignores: ['**/dist/**', '**/node_modules/**', 'release/**', '**/*.d.ts'] },
  {
    files: ['**/*.ts'],
    languageOptions: {
      parser: tsParser,
      ecmaVersion: 'latest',
      sourceType: 'module',
    },
    rules: {
      'no-debugger': 'error',
      'no-duplicate-imports': ['error', { allowSeparateTypeImports: true }],
      'no-unreachable': 'error',
      'no-unsafe-finally': 'error',
    },
  },
];
