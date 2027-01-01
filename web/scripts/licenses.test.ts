import { describe, expect, it } from 'vitest';
import { notice, packageDirectory } from './licenses';

describe('the licenses of bundled packages', () => {
  it.each([
    ['/w/node_modules/react/index.js', '/w/node_modules/react'],
    ['/w/node_modules/@scope/font/files/a.woff2?url', '/w/node_modules/@scope/font'],
    ['\0/w/node_modules/a/node_modules/b/b.js', '/w/node_modules/a/node_modules/b'],
    ['/w/src/main.tsx', null],
  ])('belong to the package around %s', (file, directory) => {
    expect(packageDirectory(file)).toBe(directory);
  });

  it('are listed by name, each with its text', () => {
    const one = (name: string) => ({ name, version: '1.0.0', license: 'MIT', text: `${name}!` });
    const text = notice('Hive', [one('zod'), one('react')]);
    expect(text).toMatch(/react 1\.0\.0 \(MIT\)\n\nreact![^]*zod 1\.0\.0 \(MIT\)\n\nzod!\n$/);
  });
});
