/** A built page in a real browser, with its product in memory behind it. */
import { LINK_KEY, type PageServer } from '@shared/testing/page-server';
import { expect, type Page } from '@playwright/test';
import { createReadStream, readFileSync } from 'node:fs';
import { access } from 'node:fs/promises';
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { Readable } from 'node:stream';
import { fileURLToPath } from 'node:url';

const TYPES: Record<string, string> = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.svg': 'image/svg+xml',
  '.woff2': 'font/woff2',
};
/** The real server's, so a page that breaks the policy fails here. */
const POLICY = readFileSync(
  new URL('../../../web-host/src/content-policy.txt', import.meta.url),
  'utf8',
).trim();

/** Opens a path as someone who followed the link from the terminal. */
export type Open = (path?: string) => Promise<Page>;

/**
 * Serve a bundle while `provide` runs. It fails if the browser complains about
 * anything on the page.
 */
export async function served(
  page: Page,
  server: PageServer,
  bundle: string,
  provide: (open: Open) => Promise<void>,
) {
  const folder = fileURLToPath(new URL(`../../${bundle}`, import.meta.url));
  const complaints = collectComplaints(page);
  const http = createServer((request, response) => void answer(server, folder, request, response));
  await new Promise<void>((resolve) => http.listen(0, '127.0.0.1', resolve));
  const { port } = http.address() as AddressInfo;
  await provide(async (path = '/') => {
    await page.goto(`http://127.0.0.1:${port}${path}#key=${LINK_KEY}`);
    await expect(page.getByRole('navigation', { name: 'Views' })).toBeVisible();
    return page;
  });
  await stop(http);
  expect(complaints).toEqual([]);
}

/** Uncaught errors, policy violations and warnings from React. */
function collectComplaints(page: Page): string[] {
  const complaints: string[] = [];
  page.on('pageerror', (error) => complaints.push(error.message));
  page.on('console', (message) => {
    // Lost connections are what some of the tests are about.
    const expected = /Failed to load resource|ERR_/.test(message.text());
    if (message.type() === 'error' && !expected) complaints.push(message.text());
  });
  return complaints;
}

async function stop(http: Server) {
  http.closeAllConnections();
  await new Promise((resolve) => http.close(resolve));
}

async function answer(
  server: PageServer,
  folder: string,
  request: IncomingMessage,
  response: ServerResponse,
) {
  const path = request.url ?? '/';
  if (!path.startsWith('/api/')) return file(folder, path, response);
  const leaving = new AbortController();
  response.on('close', () => leaving.abort());
  const body = request.method === 'POST' ? await text(request) : null;
  try {
    const reply = await server.fetch(`http://${request.headers.host ?? ''}${path}`, {
      method: request.method ?? 'GET',
      headers: request.headers as Record<string, string>,
      body,
      signal: leaving.signal,
    });
    response.writeHead(reply.status, Object.fromEntries(reply.headers));
    if (reply.body)
      Readable.fromWeb(reply.body as never)
        .on('error', () => undefined)
        .pipe(response);
    else response.end();
  } catch {
    // The mock lost this answer on purpose.
    response.destroy();
  }
}

async function text(request: IncomingMessage): Promise<string> {
  const parts: Buffer[] = [];
  for await (const part of request) parts.push(part as Buffer);
  return Buffer.concat(parts).toString();
}

async function file(folder: string, path: string, response: ServerResponse) {
  const name = path.startsWith('/assets/') ? path : '/index.html';
  const full = join(folder, name);
  const found = await access(full).then(
    () => true,
    () => false,
  );
  response.writeHead(found ? 200 : 404, {
    'content-type': TYPES[extname(name)] ?? 'text/plain',
    'content-security-policy': POLICY,
  });
  if (found) createReadStream(full).pipe(response);
  else response.end();
}
