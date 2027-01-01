// First, so that a component's own styles win.
import '@shared/styles/tokens.css';
import '@shared/styles/base.css';
import { createClient } from '@/api/client';
import { browserNavigation } from '@shared/lib/navigation';
import { createAttempts } from '@/live/attempts';
import { createOutbox } from '@/live/outbox';
import { createLiveStore } from '@/live/store';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App, type Connection } from './app/App';
import { HIVE } from './app/product';
import { createQueries } from '@shared/page/queries';
import { createKeyring, enter } from '@shared/page/session';

async function start(root: HTMLElement) {
  const keyring = createKeyring(localStorage, HIVE);
  const now = () => Date.now() / 1000;
  // What the person is doing outlives the key it was begun with.
  const page = {
    product: HIVE,
    navigation: browserNavigation(window),
    outbox: createOutbox(),
    attempts: createAttempts(() => crypto.randomUUID()),
    storage: localStorage,
    now,
  };
  const connect = (key: string | null): Connection => {
    const api = createClient({ key });
    const live = createLiveStore(api);
    return {
      services: { ...page, api, live, findNeighbour: api.neighbour },
      queries: createQueries(),
    };
  };
  const entry = await enter(window, createClient({ key: null }).signIn, keyring);
  createRoot(root).render(
    <StrictMode>
      <App connect={connect} keyring={keyring} entry={entry} />
    </StrictMode>,
  );
}

const root = document.getElementById('root');
if (root) void start(root);
