import { defineConfig } from 'vite';
export default defineConfig({
  server: {
    proxy: { '/api': { target: process.env.LIVE_MD_SERVER || 'http://127.0.0.1:3000', ws: true } },
  },
  build: { chunkSizeWarningLimit: 2000 },
});
