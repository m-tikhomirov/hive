import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { page } from '../scripts/page.ts';

/** The page of `comb web`. */
export default defineConfig({
  ...page({ name: 'Comb', port: 5266, server: process.env.COMB_WEB ?? 'http://127.0.0.1:2662' }),
  root: fileURLToPath(new URL('.', import.meta.url)),
});
