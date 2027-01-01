import { z } from 'zod';
import { ApiError, ContractError, NetworkError } from './errors';

export interface TransportOptions {
  /** Whom the page talks to, for messages to people. */
  product: { name: string; command: string };
  /** The key for every request, or null before there is one. */
  key: string | null;
  fetch?: typeof fetch;
  origin?: string;
}

/** Requests to the page's own server, with typed answers and errors. */
export interface Transport {
  request: (path: string, init?: RequestInit) => Promise<Response>;
  get: <T>(path: string, type: z.ZodType<T>) => Promise<T>;
  post: <T>(path: string, type: z.ZodType<T>, value: unknown) => Promise<T>;
  /** One JSON text, such as a line of a stream. */
  read: <T>(text: string, type: z.ZodType<T>) => T;
  /** Exchange a link's key for the key to keep. */
  signIn: (key: string) => Promise<string>;
  /** The other product's page, when it runs on this computer. */
  neighbour: () => Promise<Neighbour | null>;
}

/** Longer than the server waits for an answer of its own. Streams have no limit. */
const PATIENCE = 70_000;

const signInReply = z.object({ key: z.string() });
/** The page of the other product. Its address has no path, as in `http://127.0.0.1:2662`. */
const neighbour = z.object({ name: z.string(), address: z.string() });
export type Neighbour = z.infer<typeof neighbour>;

/** An error as the page's server sends it. */
export const failure = (name: string) =>
  z
    .object({
      code: z.string(),
      message: z.string(),
      field: z.string().nullish().default(null),
      expected: z.string().nullish(),
    })
    .transform(({ expected, message, ...rest }) => ({
      ...rest,
      // For a rejected input, only `expected` tells what is wrong with it.
      message: expected ? `${name} expects ${expected}.` : message,
    }));

export function createTransport(options: TransportOptions): Transport {
  const { product, key, origin = '' } = options;
  const failureReply = z.object({ error: failure(product.name) });
  const silent = (cause: unknown) =>
    new NetworkError(`${product.name} didn't answer. Is ${product.command} still running?`, {
      cause,
    });
  const strange = (cause: unknown) =>
    new ContractError(
      `${product.name} sent something this page does not understand. Reload to get the current version.`,
      { cause },
    );

  async function request(path: string, init: RequestInit = {}): Promise<Response> {
    const headers = new Headers(init.headers);
    if (key !== null) headers.set('authorization', `Bearer ${key}`);
    // Looked up per call, so a test or mock that replaces it is honored.
    const send = options.fetch ?? fetch;
    const response = await send(origin + path, { ...init, headers }).catch((cause: unknown) => {
      throw silent(cause);
    });
    if (!response.ok) throw await refusal(response);
    return response;
  }

  async function refusal(response: Response): Promise<Error> {
    const text = await response.text().catch(() => '');
    const reply = failureReply.safeParse(json(text));
    if (!reply.success)
      return new ApiError(response.status, 'unknown', `${product.name} refused the request.`);
    const { code, message, field } = reply.data.error;
    return new ApiError(response.status, code, message, field);
  }

  async function answer<T>(path: string, type: z.ZodType<T>, init?: RequestInit): Promise<T> {
    const response = await request(path, { ...init, signal: AbortSignal.timeout(PATIENCE) });
    const text = await response.text().catch((cause: unknown) => {
      throw silent(cause);
    });
    return read(text, type);
  }

  function read<T>(text: string, type: z.ZodType<T>): T {
    const result = type.safeParse(json(text));
    if (!result.success) throw strange(result.error);
    return result.data;
  }

  const post = <T>(path: string, type: z.ZodType<T>, value: unknown) =>
    answer(path, type, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(value),
    });
  return {
    request,
    read,
    post,
    get: (path, type) => answer(path, type),
    signIn: async (offered) => (await post('/api/session', signInReply, { key: offered })).key,
    neighbour: () => answer('/api/neighbour', neighbour.nullable()),
  };
}

/** What a text says as JSON; `undefined` fits no expected shape. */
function json(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}
