import { createTransport, type Neighbour, type TransportOptions } from '@shared/api/transport';
import { z } from 'zod';
import type { Command } from './commands';
import { allLinks, type Links } from './links';
import * as schema from './schema';

/** Every request the page makes. Components get it from context. */
export interface Api {
  session: () => Promise<schema.Session>;
  pages: () => Promise<schema.Summary[]>;
  page: (slug: string) => Promise<schema.Page>;
  links: (slug: string, incoming: boolean) => Promise<Links>;
  search: (query: string) => Promise<schema.Found>;
  problems: () => Promise<schema.Problems>;
  /** Repeating a command with the same ID never acts twice. */
  command: (id: string, command: Command) => Promise<void>;
  signIn: (key: string) => Promise<string>;
  /** Hive's page, when it runs on this computer. */
  neighbour: () => Promise<Neighbour | null>;
}

const PRODUCT = { name: 'Comb', command: 'comb web' };

export function createClient(options: Omit<TransportOptions, 'product'>): Api {
  const { get, post, signIn, neighbour } = createTransport({ product: PRODUCT, ...options });
  const ask = <T>(type: z.ZodType<T>, question: object) => post('/api/questions', type, question);
  return {
    signIn,
    neighbour,
    session: () => get('/api/session', schema.session),
    pages: () => ask(z.array(schema.summary), { op: 'pages' }),
    page: (slug) => ask(schema.page, { op: 'page', slug }),
    links: (slug, incoming) =>
      allLinks((after) => ask(schema.links, { op: 'links', slug, incoming, after })),
    search: (query) => ask(schema.found, { op: 'search', query }),
    problems: () => ask(schema.problems, { op: 'problems' }),
    command: async (id, command) => {
      await post('/api/commands', z.unknown(), { id, command });
    },
  };
}
