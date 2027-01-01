// First, so that a component's own styles win.
import '@shared/styles/tokens.css';
import '@shared/styles/base.css';
import { createClient } from '@comb/api/client';
import { browserNavigation } from '@shared/lib/navigation';
import { createQueries } from '@shared/page/queries';
import { createKeyring, enter } from '@shared/page/session';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { App, type Connection } from './app/App';
import { COMB } from './app/product';

async function start(root: HTMLElement) {
  const keyring = createKeyring(localStorage, COMB);
  const page = {
    product: COMB,
    navigation: browserNavigation(window),
    storage: localStorage,
    newId: () => crypto.randomUUID(),
    now: () => Date.now() / 1000,
  };
  const connect = (key: string | null): Connection => {
    const api = createClient({ key });
    return { services: { ...page, api, findNeighbour: api.neighbour }, queries: createQueries() };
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
