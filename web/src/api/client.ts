import { createTransport, type Neighbour, type TransportOptions } from '@shared/api/transport';
import type { Command } from './commands';
import { lines } from './lines';
import * as schema from './schema';

/** Every request the page makes. Components get it from context. */
export interface Api {
  session(): Promise<schema.Session>;
  /** The workspace and one open conversation, until `signal` aborts. */
  events(agent: string | null, signal: AbortSignal): AsyncGenerator<schema.Frame | null>;
  history(agent: string, before: number): Promise<schema.EventPage>;
  approval(id: string): Promise<schema.Approval>;
  choices(): Promise<schema.SpawnChoices>;
  logins(): Promise<schema.LoginsReply>;
  /** Repeating a command with the same ID never acts twice. */
  command(id: string, command: Command): Promise<schema.CommandReply>;
  signIn: (key: string) => Promise<string>;
  /** Comb's page, when it runs on this computer. */
  neighbour: () => Promise<Neighbour | null>;
}

const PRODUCT = { name: 'Hive', command: 'hivectl web' };

export function createClient(options: Omit<TransportOptions, 'product'>): Api {
  const { request, get, post, read, signIn, neighbour } = createTransport({
    product: PRODUCT,
    ...options,
  });
  return {
    signIn,
    neighbour,
    session: () => get('/api/session', schema.session),
    async *events(agent, signal) {
      const query = agent ? `?agent=${encodeURIComponent(agent)}` : '';
      const { body } = await request(`/api/events${query}`, { signal });
      if (!body) return;
      for await (const line of lines(body)) yield line ? read(line, schema.frame) : null;
    },
    history: async (agent, before) => {
      const path = `/api/agents/${encodeURIComponent(agent)}/history?before=${before}`;
      return (await get(path, schema.historyReply)).events;
    },
    approval: async (id) =>
      (await get(`/api/approvals/${encodeURIComponent(id)}`, schema.approvalReply)).approval,
    choices: () => get('/api/choices', schema.spawnChoices),
    logins: () => get('/api/logins', schema.loginsReply),
    command: (id, command) => post('/api/commands', schema.commandReply, { id, command }),
  };
}
