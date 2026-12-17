import { resolve } from 'path';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import type { Plugin } from 'vite';

// Dev-исключение для CSP: Vite dev-сервер и HMR (@vitejs/plugin-react) требуют
// инлайн-преамбулы, несовместимой с `script-src 'self'` из meta-тега index.html.
// Плагин вырезает meta только при serve (ctx.server), прод-сборка не меняется.
function stripCspMetaInDev(): Plugin {
  return {
    name: 'systemdeck-strip-csp-meta-in-dev',
    transformIndexHtml(html, ctx) {
      if (ctx.server) {
        return html.replace(/<meta[^>]*http-equiv=["']Content-Security-Policy["'][^>]*>\s*/i, '');
      }
      return html;
    },
  };
}

export default defineConfig({
  root: resolve(__dirname, 'src/renderer'),
  plugins: [react(), stripCspMetaInDev()],
  server: {
    host: '127.0.0.1',
    port: 1420,
    strictPort: true,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
  resolve: {
    alias: {
      '@renderer': resolve(__dirname, 'src/renderer/src'),
      '@shared': resolve(__dirname, 'src/shared'),
    },
  },
  build: {
    outDir: resolve(__dirname, 'dist'),
    emptyOutDir: true,
  },
});
