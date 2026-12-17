import eslint from '@eslint/js';
import tseslint from 'typescript-eslint';
import reactPlugin from 'eslint-plugin-react';
import reactHooksPlugin from 'eslint-plugin-react-hooks';

export default tseslint.config(
  {
    ignores: [
      '.github/modernize/**',
      'out/**',
      'dist/**',
      'coverage/**',
      'node_modules/**',
      'package-lock.json',
      'pnpm-lock.yaml',
      'src-tauri/target/**',
      'src-tauri/gen/**',
      'src-tauri/icons/**',
    ],
  },
  eslint.configs.recommended,
  ...tseslint.configs.recommended,
  {
    languageOptions: {
      ecmaVersion: 'latest',
      sourceType: 'module',
    },
    settings: {
      react: { version: 'detect' },
    },
    plugins: {
      react: reactPlugin,
      'react-hooks': reactHooksPlugin,
    },
    rules: {
      'react/react-in-jsx-scope': 'off',
      'react-hooks/rules-of-hooks': 'error',
      'react-hooks/exhaustive-deps': 'warn',
      'no-console': ['warn', { allow: ['warn', 'error'] }],
      '@typescript-eslint/no-explicit-any': 'warn',
      '@typescript-eslint/no-unused-vars': [
        'warn',
        { argsIgnorePattern: '^_', varsIgnorePattern: '^_' },
      ],
    },
  },
  {
    files: ['src/renderer/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          paths: [
            {
              name: 'electron',
              message: 'Renderer must not import electron. Use window.api via Shared.',
            },
            { name: 'node:fs', message: 'Renderer must not import Node.js APIs.' },
            { name: 'node:path', message: 'Renderer must not import Node.js APIs.' },
          ],
          patterns: [
            { group: ['electron/*'], message: 'Renderer must not import electron.' },
            { group: ['node:*'], message: 'Renderer must not import Node.js APIs.' },
            {
              group: ['@tauri-apps/*'],
              message: 'Renderer must not import @tauri-apps/*. Use window.api via Shared.',
            },
          ],
        },
      ],
    },
  },
  {
    files: ['src/renderer/src/applicationApi.ts'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          paths: [
            { name: 'react', message: 'Application API Adapter must not import React.' },
            { name: 'react-dom', message: 'Application API Adapter must not import React.' },
            { name: 'electron', message: 'Application API Adapter must not import Electron.' },
          ],
          patterns: [
            { group: ['react/*'], message: 'Application API Adapter must not import React.' },
            { group: ['electron/*'], message: 'Application API Adapter must not import Electron.' },
            { group: ['node:*'], message: 'Application API Adapter must not import Node.js APIs.' },
            {
              group: ['@electron-toolkit/*'],
              message: 'Application API Adapter must not import Electron toolkit.',
            },
            {
              group: ['@tauri-apps/plugin-*'],
              message: 'Application API Adapter must not import Tauri JS plugins.',
            },
          ],
        },
      ],
    },
  },
  {
    files: ['src/shared/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          paths: [
            {
              name: 'electron',
              message: 'Shared must not import electron. Keep Shared runtime-free.',
            },
          ],
          patterns: [
            { group: ['electron/*'], message: 'Shared must not import electron.' },
            { group: ['node:*'], message: 'Shared must not import Node.js APIs.' },
            {
              group: ['@tauri-apps/*'],
              message: 'Shared must not import @tauri-apps/*. Keep Shared runtime-free.',
            },
          ],
        },
      ],
    },
  },
  {
    files: ['src/main/**/*.{ts,tsx}', 'src/preload/**/*.{ts,tsx}'],
    rules: {
      'no-restricted-imports': [
        'error',
        {
          patterns: [
            {
              group: ['@tauri-apps/*'],
              message: 'Legacy Electron layers must not import @tauri-apps/*.',
            },
          ],
        },
      ],
    },
  },
  {
    files: ['scripts/**/*.{js,mjs,cjs}'],
    languageOptions: {
      globals: {
        console: 'readonly',
        process: 'readonly',
      },
    },
    rules: {
      'no-undef': 'off',
      'no-console': 'off',
      '@typescript-eslint/no-unused-vars': 'off',
    },
  }
);
