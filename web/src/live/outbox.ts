/**
 * What the person is writing to each agent, and what of it is on its way. It
 * belongs to the page: a view that opens meanwhile shows the same.
 */
export interface Outgoing {
  text: string;
  sending: boolean;
  /** Why it was not sent the last time. */
  error: Error | null;
}

export interface Outbox {
  get: (agent: string) => Outgoing;
  change: (agent: string, news: Partial<Outgoing>) => void;
  subscribe: (listener: () => void) => () => void;
}

const NOTHING: Outgoing = { text: '', sending: false, error: null };

export function createOutbox(): Outbox {
  const messages = new Map<string, Outgoing>();
  const listeners = new Set<() => void>();
  const get = (agent: string) => messages.get(agent) ?? NOTHING;
  return {
    get,
    change(agent, news) {
      messages.set(agent, { ...get(agent), ...news });
      listeners.forEach((listener) => listener());
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}
