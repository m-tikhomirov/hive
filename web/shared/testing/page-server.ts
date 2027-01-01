import type { Neighbour } from '@shared/api/transport';

export const LINK_KEY = 'link-key';
export const KEPT_KEY = 'kept-key';

interface Trouble {
  path: string;
  left: number;
  /** Null for a request that is acted on, but whose answer never arrives. */
  response: (() => Response) | null;
}

/** The part of a page's server that is the same for every product, in memory. */
export abstract class PageServer {
  #troubles: Trouble[] = [];
  readonly #held = new Map<string, Promise<void>>();
  /** What the page must present; changing it signs every page out. */
  key = KEPT_KEY;
  /** The other product's page, while it runs. */
  neighbour: Neighbour | null = null;
  /** False while nothing listens on the port. */
  up = true;

  /** What the product itself answers; `path` is without `/api`. */
  protected abstract answer(request: Request, path: string[], url: URL): Promise<Response>;

  /** Answer the next request to `path` with an error. */
  refuse(path: string, status: number, error: object) {
    const response = () => Response.json({ error: { code: 'refused', ...error } }, { status });
    this.#troubles.push({ path, left: 1, response });
  }

  /** Lose the answers to the next requests to `path`, after acting on them. */
  loseAnswers(path: string, times = 1) {
    this.#troubles.push({ path, left: times, response: null });
  }

  /** Act on requests to `path`, but answer them only once the returned function is called. */
  hold(path: string): () => void {
    let release: () => void = () => undefined;
    this.#held.set(path, new Promise((resolve) => (release = resolve)));
    return release;
  }

  readonly fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const target = input instanceof Request ? input : new URL(input, 'http://127.0.0.1');
    const request = new Request(target, init);
    if (!this.up) throw new TypeError('Failed to fetch');
    const url = new URL(request.url);
    const trouble = this.#troubles.find(({ path, left }) => left > 0 && path === url.pathname);
    if (trouble) trouble.left -= 1;
    if (trouble?.response) return trouble.response();
    const response = await this.#route(request, url);
    await this.#held.get(url.pathname);
    if (trouble) throw new TypeError('Failed to fetch');
    return response;
  };

  async #route(request: Request, url: URL): Promise<Response> {
    const path = url.pathname.split('/').slice(2).map(decodeURIComponent);
    if (request.method === 'POST' && path[0] === 'session') return this.#signIn(request);
    if (request.headers.get('authorization') !== `Bearer ${this.key}`) return unauthorized();
    if (path[0] === 'neighbour') return Response.json(this.neighbour);
    return this.answer(request, path, url);
  }

  async #signIn(request: Request): Promise<Response> {
    const { key } = (await request.json()) as { key: string };
    return key === LINK_KEY ? Response.json({ key: this.key }) : unauthorized();
  }
}

export const failure = (status: number, code: string, message: string) =>
  Response.json({ error: { code, message } }, { status });
const unauthorized = () => failure(401, 'signed_out', 'Open the link again.');
