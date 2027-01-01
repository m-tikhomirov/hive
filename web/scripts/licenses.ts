import { readdirSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import type { Plugin } from 'vite';

interface Package {
  name: string;
  version: string;
  license: string;
  text: string;
}

const LICENSE_FILE = /^(licen[cs]e|copying|notice)/i;

/** The installed package that contains a bundled file, or null for our own. */
export function packageDirectory(file: string): string | null {
  const path = file.replace(/^\0+/, '').split('?')[0] ?? '';
  const match = /^.*\/node_modules\/(?:@[^/]+\/)?[^/]+/.exec(path);
  return match?.[0] ?? null;
}

function read(directory: string): Package {
  const manifest = JSON.parse(readFileSync(join(directory, 'package.json'), 'utf8')) as {
    name: string;
    version: string;
    license?: string;
  };
  const files = readdirSync(directory).filter((file) => LICENSE_FILE.test(file));
  const text = files.map((file) => readFileSync(join(directory, file), 'utf8').trim()).join('\n\n');
  if (!text) throw new Error(`${manifest.name} ships no license text`);
  return { ...manifest, license: manifest.license ?? 'See below', text };
}

export function notice(name: string, packages: Package[]): string {
  const sections = packages
    .toSorted((a, b) => a.name.localeCompare(b.name, 'en'))
    .map((entry) => `${entry.name} ${entry.version} (${entry.license})\n\n${entry.text}`);
  const title = `The ${name} web interface includes these packages and fonts.`;
  return [title, ...sections].join(`\n\n${'-'.repeat(72)}\n\n`) + '\n';
}

/** Write the license of every bundled package and font beside the bundle. */
export function licenses(product: string): Plugin {
  let root = '';
  return {
    name: 'hive-licenses',
    apply: 'build',
    configResolved: (config) => void (root = config.root),
    generateBundle(_options, bundle) {
      const files = Object.values(bundle).flatMap((output) =>
        output.type === 'chunk' ? Object.keys(output.modules) : output.originalFileNames,
      );
      const directories = files
        .map((file) => packageDirectory(file.startsWith('/') ? file : resolve(root, file)))
        .filter((directory) => directory !== null);
      const source = notice(product, [...new Set(directories)].map(read));
      this.emitFile({ type: 'asset', fileName: 'assets/licenses.txt', source });
    },
  };
}
