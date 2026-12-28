import { readFileSync } from 'node:fs';
import { defineConfig } from 'vitest/config';
import vue from '@vitejs/plugin-vue';

const pkg = JSON.parse(
  readFileSync(new URL('./package.json', import.meta.url), 'utf-8'),
) as { version?: string };

export default defineConfig({
  plugins: [vue()],
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version || '1.7.0'),
  },
  test: {
    environment: 'happy-dom',
    include: ['tests/**/*.vitest.ts'],
    globals: false,
    restoreMocks: true,
    clearMocks: true,
  },
});
