import { createClient } from '@comb/api/client';
import { App, type Connection } from '@comb/app/App';
import { COMB } from '@comb/app/product';
import { memoryNavigation } from '@shared/lib/navigation';
import { createQueries } from '@shared/page/queries';
import { createKeyring, type Entry } from '@shared/page/session';
import { KEPT_KEY } from '@shared/testing/page-server';
import { render } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MockComb, NOW } from './mock-comb';
import { MockServer } from './mock-server';

interface Options {
  path?: string;
  entry?: Entry;
  /** Prepare Comb before the page opens. */
  comb?: MockComb;
  prepare?: (server: MockServer) => void;
}

/** The whole app against a `MockComb`, as the browser would run it, but without pauses. */
export function openApp({ path = '/', entry = 'signed-in', ...options }: Options = {}) {
  const comb = options.comb ?? new MockComb();
  const server = new MockServer(comb);
  options.prepare?.(server);
  let count = 0;
  const page = {
    product: COMB,
    navigation: memoryNavigation(path),
    storage: localStorage,
    newId: () => `id-${(count += 1)}`,
    now: () => NOW,
  };
  // One for each key; the page shows the last.
  const connections: Connection[] = [];
  const connect = (key: string | null) => {
    const api = createClient({ key, fetch: server.fetch });
    const services = { ...page, api, findNeighbour: api.neighbour };
    const connection = { services, queries: createQueries(0) };
    connections.push(connection);
    return connection;
  };
  const keyring = createKeyring(localStorage, COMB);
  if (entry === 'signed-in') keyring.set(KEPT_KEY);
  const view = render(<App connect={connect} keyring={keyring} entry={entry} />);
  return {
    ...view,
    comb,
    server,
    keyring,
    ...page,
    get queries() {
      return connections.at(-1)!.queries;
    },
    user: userEvent.setup(),
  };
}
