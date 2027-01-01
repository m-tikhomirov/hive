/**
 * Who is signed in. Every key gets connections of its own, so a request that is
 * still on its way only ever reaches the server it was meant for. Another key may
 * belong to another installation on the same port.
 */
import { useCallback, useEffect, useState } from 'react';
import { enter, type Entry, type Keyring, type SignIn } from './session';

export type Reason = 'new' | 'ended' | 'link-expired';

interface Session<Connection> {
  /** Another one for each connection, so that nothing of the last one stays on the page. */
  id: number;
  key: string | null;
  /** Everything that uses this key, and what it has brought so far. */
  connection: Connection;
}

export interface Access<Connection> extends Session<Connection> {
  /** Start over with a key that the server just gave. */
  start: (key: string) => void;
  /** Start over if another page of this browser has signed in since. */
  renew: () => void;
}

export function useAccess<Connection>(
  connect: (key: string | null) => Connection,
  keyring: Keyring,
): Access<Connection> {
  const [session, setSession] = useState<Session<Connection>>(() => {
    const key = keyring.get();
    return { id: 0, key, connection: connect(key) };
  });
  const open = useCallback(
    (key: string) => {
      const connection = connect(key);
      setSession(({ id }) => ({ id: id + 1, key, connection }));
    },
    [connect],
  );
  const renew = useCallback(() => {
    const kept = keyring.get();
    if (kept !== null && kept !== session.key) open(kept);
  }, [keyring, open, session.key]);
  const start = (key: string) => {
    keyring.set(key);
    open(key);
  };
  return { ...session, start, renew };
}

/**
 * Sign in with a link that is opened in this tab. When only the end of the address
 * changes, the browser does not load the page again.
 */
export function useNewLink(signIn: SignIn, keyring: Keyring, renew: () => void): void {
  useEffect(() => {
    const open = () => void enter(window, signIn, keyring).then(renew);
    window.addEventListener('hashchange', open);
    return () => window.removeEventListener('hashchange', open);
  }, [signIn, keyring, renew]);
}

/** Why somebody has to sign in. */
export function reasonFor(key: string | null, entry: Entry): Reason {
  if (key !== null) return 'ended';
  return entry === 'link-expired' ? 'link-expired' : 'new';
}
