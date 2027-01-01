import { createClient } from '@/api/client';
import { App } from '@/app/App';
import { HIVE } from '@/app/product';
import { createQueries } from '@shared/page/queries';
import { createKeyring, type Entry } from '@shared/page/session';
import { memoryNavigation } from '@shared/lib/navigation';
import { createAttempts } from '@/live/attempts';
import { createOutbox } from '@/live/outbox';
import { createLiveStore } from '@/live/store';
import { render } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MockHive, NOW } from './mock-hive';
import { KEPT_KEY } from '@shared/testing/page-server';
import { MockServer } from './mock-server';

interface Options {
  path?: string;
  entry?: Entry;
  /** Prepare Hive before the page opens. */
  hive?: MockHive;
  /** Change what the web server does before the page asks it. */
  prepare?: (server: MockServer) => void;
}

/** The whole app against a `MockHive`, as the browser would run it, but without pauses. */
export function openApp({ path = '/', entry = 'signed-in', ...options }: Options = {}) {
  const hive = options.hive ?? new MockHive();
  const server = new MockServer(hive);
  options.prepare?.(server);
  let count = 0;
  const page = {
    product: HIVE,
    navigation: memoryNavigation(path),
    outbox: createOutbox(),
    attempts: createAttempts(() => `id-${(count += 1)}`),
    storage: localStorage,
    now: () => NOW,
  };
  const connect = (key: string | null) => {
    const api = createClient({ key, fetch: server.fetch });
    const live = createLiveStore(api);
    const services = { ...page, api, live, findNeighbour: api.neighbour };
    return { services, queries: createQueries(0) };
  };
  const keyring = createKeyring(localStorage, HIVE);
  if (entry === 'signed-in') keyring.set(KEPT_KEY);
  const view = render(<App connect={connect} keyring={keyring} entry={entry} />);
  return { ...view, ...page, hive, server, keyring, user: userEvent.setup() };
}
