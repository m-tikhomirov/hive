import { useServices } from '@/live/services';
import { useEffect, useState } from 'react';

/** How long a hidden page stays connected. */
const PATIENCE = 10_000;
/** How long a page waits for a place before it says so. */
const SHORTLY = 500;

/** Held by the one page that stays connected while hidden. */
const KEEPER = ['hive.keeper'];
/**
 * A browser opens six connections to one server, for all its pages together.
 * Each page that follows along keeps one, so only this many do at a time and
 * every request still gets through.
 */
const PLACES = ['hive.place-1', 'hive.place-2', 'hive.place-3', 'hive.place-4'];

export interface Following {
  /** Whether what is on screen is kept up to date. */
  following: boolean;
  /** Whether other pages have taken every place. */
  crowded: boolean;
}

/**
 * Follow the workspace and the open conversation while the page is visible.
 * One hidden page keeps going, for the count in its title.
 */
export function useFollow(agent: string | null): Following {
  const { live } = useServices();
  const keeper = useLock(KEEPER, true);
  const seen = useSeen();
  const wanted = seen || keeper;
  const following = useLock(PLACES, wanted);
  useEffect(() => {
    if (!following) return;
    live.open(agent);
    return live.close;
  }, [agent, following, live]);
  return { following, crowded: useLasting(wanted && !following) };
}

/** Whether the page is visible, or was a moment ago. */
function useSeen(): boolean {
  const [seen, setSeen] = useState(() => document.visibilityState === 'visible');
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const update = () => {
      clearTimeout(timer);
      if (document.visibilityState === 'visible') setSeen(true);
      else timer = setTimeout(() => setSeen(false), PATIENCE);
    };
    document.addEventListener('visibilitychange', update);
    return () => {
      clearTimeout(timer);
      document.removeEventListener('visibilitychange', update);
    };
  }, []);
  return seen;
}

/** Hold one of these locks, which this browser's pages share, while `wanted`. */
function useLock(names: string[], wanted: boolean): boolean {
  const [held, setHeld] = useState(false);
  useEffect(() => {
    if (!wanted) return;
    const waiting = new AbortController();
    const release = Promise.withResolvers<undefined>();
    const hold = () => {
      if (waiting.signal.aborted) return;
      waiting.abort();
      setHeld(true);
      return release.promise;
    };
    for (const name of names) {
      navigator.locks.request(name, { signal: waiting.signal }, hold).catch(() => {
        // Another one was free first, or none is wanted any more.
      });
    }
    return () => {
      waiting.abort();
      release.resolve(undefined);
      setHeld(false);
    };
  }, [names, wanted]);
  return held;
}

/** True once `now` has been true for a moment. */
function useLasting(now: boolean): boolean {
  const [lasting, setLasting] = useState(false);
  useEffect(() => {
    if (!now) return;
    const timer = setTimeout(() => setLasting(true), SHORTLY);
    return () => {
      clearTimeout(timer);
      setLasting(false);
    };
  }, [now]);
  return lasting;
}
