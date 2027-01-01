/** How both pages are built: the same tools, and file names that never change. */
import react from '@vitejs/plugin-react';
import { fileURLToPath } from 'node:url';
import type { UserConfig } from 'vite';
import { licenses } from './licenses.ts';

const at = (path: string) => fileURLToPath(new URL(path, import.meta.url));

/** The commands embed these names, and browsers check content tags. */
const ASSET_NAMES: Record<string, string> = {
  'figtree-latin-wght-normal.woff2': 'figtree.woff2',
  'montserrat-latin-600-normal.woff2': 'montserrat.woff2',
  'jetbrains-mono-latin-wght-normal.woff2': 'jetbrains-mono.woff2',
  'index.css': 'app.css',
};

export const alias = { '@comb': at('../comb/src'), '@shared': at('../shared'), '@': at('../src') };

interface Page {
  name: string;
  /** Where `npm run dev` serves the sources. */
  port: number;
  /** A running command with the page's API, for `npm run dev`. */
  server: string;
}

export const page = ({ name, port, server }: Page): UserConfig => ({
  plugins: [react(), licenses(name)],
  resolve: { alias },
  publicDir: false,
  server: {
    host: '127.0.0.1',
    port,
    strictPort: true,
    fs: { allow: [at('..')] },
    proxy: { '/api': { target: server, changeOrigin: true } },
  },
  build: {
    outDir: 'bundle',
    emptyOutDir: true,
    assetsInlineLimit: 0,
    modulePreload: false,
    chunkSizeWarningLimit: 700,
    rolldownOptions: {
      output: {
        entryFileNames: 'assets/app.js',
        chunkFileNames: 'assets/[name].js',
        assetFileNames: ({ names }) => {
          const name = names[0] ?? '[name][extname]';
          return `assets/${ASSET_NAMES[name] ?? name}`;
        },
      },
    },
  },
});
