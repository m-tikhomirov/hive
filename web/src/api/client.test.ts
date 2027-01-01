import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import { createClient } from './client';
import {
  ApiError,
  ContractError,
  describe as say,
  NetworkError,
  unconfirmed,
} from '@shared/api/errors';
import { lines } from './lines';

const answer =
  (body: BodyInit, status = 200) =>
  () =>
    Promise.resolve(new Response(body, { status }));
const client = (reply: () => Promise<Response>, seen: Request[] = []) =>
  createClient({
    key: 'secret',
    origin: 'http://hive.test',
    fetch: (input, init) => {
      seen.push(new Request(input, init));
      return reply();
    },
  });

describe('requests', () => {
  it('carry the key in a header and never in the address', async () => {
    const seen: Request[] = [];
    await client(answer('{"version":"1","directory":"/"}'), seen).session();
    expect(seen[0]?.headers.get('authorization')).toBe('Bearer secret');
    expect(seen[0]?.url).not.toContain('secret');
  });

  it('send a command with its ID', async () => {
    const seen: Request[] = [];
    await client(answer('{}'), seen).command('id-1', { op: 'stop', target: 'a' });
    expect(await seen[0]?.json()).toEqual({ id: 'id-1', command: { op: 'stop', target: 'a' } });
  });
});

describe('failures', () => {
  const failing = (reply: () => Promise<Response>) =>
    client(reply)
      .session()
      .catch((error: unknown) => error);

  it("keep the daemon's own words, code and field", async () => {
    const busy = { code: 'agent_busy', message: 'The agent is busy.' };
    expect(say(await failing(answer(JSON.stringify({ error: busy }), 409)))).toBe(busy.message);
    const rejected = { code: 'invalid_path', field: '/cwd' };
    const error = { ...rejected, message: 'Invalid operation arguments.', expected: 'a directory' };
    const caught = await failing(answer(JSON.stringify({ error }), 422));
    expect(caught).toMatchObject({ status: 422, ...rejected });
    expect(say(caught)).toBe('Hive expects a directory.');
  });

  it('are unconfirmed when nobody can tell whether it happened', async () => {
    const lost = await failing(() => Promise.reject(new TypeError('Failed to fetch')));
    expect(lost).toBeInstanceOf(NetworkError);
    expect(unconfirmed(lost)).toBe(true);
    expect(unconfirmed(await failing(answer('oops', 500)))).toBe(true);
    expect(unconfirmed(await failing(answer('{}', 409)))).toBe(false);
  });

  it('say so when the answer has an unexpected shape', async () => {
    expect(await failing(answer('<html>'))).toBeInstanceOf(ContractError);
    expect(await failing(answer('{"version":1}'))).toBeInstanceOf(ContractError);
    expect(await failing(answer('<html>', 502))).toBeInstanceOf(ApiError);
  });
});

describe('streamed lines', () => {
  it('do not depend on how the network cuts them', async () => {
    const text = fc.array(fc.string({ unit: 'grapheme' }).map((line) => line.replaceAll('\n', '')));
    await fc.assert(
      fc.property(text, fc.integer({ min: 1, max: 9 }), async (expected, size) => {
        const bytes = new TextEncoder().encode(expected.map((line) => `${line}\n`).join(''));
        const body = new ReadableStream<Uint8Array>({
          start(controller) {
            for (let from = 0; from < bytes.length; from += size) {
              controller.enqueue(bytes.slice(from, from + size));
            }
            controller.close();
          },
        });
        const received: string[] = [];
        for await (const line of lines(body)) received.push(line);
        expect(received).toEqual(expected);
      }),
    );
  });
});
