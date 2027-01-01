/** The web server's side of the requests, answered from a `MockHive`. */
import type { Command } from '@/api/commands';
import { failure, PageServer } from '@shared/testing/page-server';
import type { MockHive } from './mock-hive';

export class MockServer extends PageServer {
  /** Changing it is starting another Hive at the same address. */
  hive: MockHive;
  readonly #streams = new Set<() => void>();

  constructor(hive: MockHive) {
    super();
    this.hive = hive;
  }

  /** Cut every open event stream; with `up` false, new ones fail too. */
  cut({ up }: { up: boolean }) {
    this.up = up;
    [...this.#streams].forEach((close) => close());
  }

  protected async answer(request: Request, [resource, id = '', part]: string[], url: URL) {
    switch (resource) {
      case 'session':
        return Response.json({ version: '0.3.0', directory: '/work/project' });
      case 'events':
        return this.#events(url.searchParams.get('agent'), request.signal);
      case 'choices':
        return Response.json(this.hive.choices);
      case 'logins':
        return Response.json(this.hive.logins);
      case 'approvals': {
        const approval = this.hive.approval(id);
        return approval ? Response.json({ approval }) : unknown();
      }
      case 'agents': {
        const before = Number(url.searchParams.get('before'));
        const history = part === 'history' ? this.hive.history(id, before) : null;
        return history ? Response.json(history) : unknown();
      }
      case 'commands': {
        const write = (await request.json()) as { id: string; command: Command };
        const reply = this.hive.run(write.id, write.command);
        if (reply === 'conflict')
          return failure(409, 'request_conflict', 'Request ID was used with different arguments.');
        return reply ? Response.json(reply) : unknown();
      }
      default:
        return unknown();
    }
  }

  #events(agent: string | null, signal: AbortSignal): Response {
    const encoder = new TextEncoder();
    let close: () => void = () => undefined;
    const body = new ReadableStream<Uint8Array>({
      start: (controller) => {
        const stop = this.hive.watch(agent, (frame) =>
          controller.enqueue(encoder.encode(`${JSON.stringify(frame)}\n`)),
        );
        close = () => {
          if (!this.#streams.delete(close)) return;
          stop();
          controller.close();
        };
        this.#streams.add(close);
        signal.addEventListener('abort', () => close());
      },
      cancel: () => {
        this.#streams.delete(close);
      },
    });
    return new Response(body, { headers: { 'content-type': 'application/x-ndjson' } });
  }
}

const unknown = () => failure(404, 'unknown_agent', 'No such agent.');
