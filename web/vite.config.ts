import { defineConfig } from 'vitest/config';
import { page } from './scripts/page.ts';

/** The page of `hivectl web`, and the tests of both pages. */
export default defineConfig({
  ...page({ name: 'Hive', port: 5273, server: process.env.HIVE_WEB ?? 'http://127.0.0.1:4483' }),
  test: {
    environment: 'jsdom',
    environmentOptions: { jsdom: { url: 'http://127.0.0.1:4483/' } },
    include: ['{src,shared,comb/src}/**/*.test.{ts,tsx}', 'scripts/**/*.test.ts'],
    setupFiles: ['shared/testing/setup.ts'],
    restoreMocks: true,
  },
});
