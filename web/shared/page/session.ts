/** Signing in: the link from the terminal holds a key, and the page keeps one. */
import { signedOut } from '@shared/api/errors';
import type { Product } from './services';

export interface Keyring {
  get: () => string | null;
  set: (key: string) => void;
}

export function createKeyring(storage: Storage, product: Pick<Product, 'id'>): Keyring {
  const name = `${product.id}.key`;
  return { get: () => storage.getItem(name), set: (key) => storage.setItem(name, key) };
}

/** Exchange a link's key for the key to keep. */
export type SignIn = (key: string) => Promise<string>;

const LOOPBACK = ['127.0.0.1', 'localhost'];

/**
 * The key in a pasted link, or the text itself when it is a bare key. Null for
 * a link to another port: a key for somebody else is none of this one's business.
 */
export function keyIn(text: string, port: string): string | null {
  const [, host, key] = /^(?:http:\/\/([^/]*)\/[^#]*)?#key=([\w-]+)$/.exec(text.trim()) ?? [];
  const here = LOOPBACK.map((name) => (port ? `${name}:${port}` : name));
  if (key) return !host || here.includes(host) ? key : null;
  return /^[\w-]+$/.test(text.trim()) ? text.trim() : null;
}

export type Entry = 'signed-in' | 'signed-out' | 'link-expired';

/** Use the key in the address, if any, and take it out of the address. */
export async function enter(
  target: Pick<Window, 'location' | 'history'>,
  signIn: SignIn,
  keyring: Keyring,
): Promise<Entry> {
  const { hash, pathname, port } = target.location;
  const kept = () => (keyring.get() === null ? 'signed-out' : 'signed-in');
  const key = keyIn(hash, port);
  if (!hash || key === null) return kept();
  target.history.replaceState(null, '', pathname);
  try {
    keyring.set(await signIn(key));
    return 'signed-in';
  } catch (error) {
    // An old link in a browser that is signed in already is no reason to stop.
    return signedOut(error) && keyring.get() === null ? 'link-expired' : kept();
  }
}
