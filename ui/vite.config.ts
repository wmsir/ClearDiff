import { readFileSync } from 'node:fs';
import { defineConfig } from 'vite';
import vue from '@vitejs/plugin-vue';

const pkg = JSON.parse(
  readFileSync(new URL('./package.json', import.meta.url), 'utf-8'),
) as { version?: string };

export default defineConfig({
  plugins: [vue()],
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version || '1.0.16'),
  },
  clearScreen: false,
  esbuild: {
    drop: ['debugger'],
    legalComments: 'none',
  },
  build: {
    target: 'es2020',
    minify: 'esbuild',
    cssMinify: true,
    sourcemap: false,
    reportCompressedSize: false,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('node_modules/vue') || id.includes('node_modules/@vue')) {
            return 'vue';
          }
          if (id.includes('/src/i18n/locales/') || id.includes('\\src\\i18n\\locales\\')) {
            return 'i18n-locales';
          }
          return undefined;
        },
      },
    },
  },
  server: {
    port: 1425,
    strictPort: true,
  },
});
