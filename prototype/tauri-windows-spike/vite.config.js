import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// PROTOTYPE (issue #85): throwaway config, not a production build setup.
export default defineConfig({
  plugins: [react()],
  server: { host: '127.0.0.1', port: 1420, strictPort: true },
  build: { outDir: 'dist', emptyOutDir: true }
})
