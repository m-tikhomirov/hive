import { formatRoute, HOME, parseRoute, type Route } from '@/lib/routes';
import { useQuery } from '@tanstack/react-query';
import { usePath } from '@shared/page/link';
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import { useServices } from './services';
import type { LiveState } from './store';
import { byId, type Agent, type Workspace } from './workspace';

/** One part of the live state; renders only when that part changes. */
export function useLive<T>(select: (state: LiveState) => T): T {
  const { live } = useServices();
  return useSyncExternalStore(live.subscribe, () => select(live.get()));
}

export const useWorkspace = (): Workspace => useLive((state) => state.workspace);

/** An agent the workspace lists, or null. */
export const useAgent = (id: string): Agent | null =>
  useLive((state) => byId(state.workspace.agents).get(id) ?? null);

/** What hivectl web says about itself. */
export function useSession() {
  const { api } = useServices();
  return useQuery({ queryKey: ['session'], queryFn: () => api.session() });
}

/** The current address; an unknown one counts as the hive. */
export function useRoute(): Route {
  const path = usePath();
  return useMemo(() => parseRoute(path) ?? HOME, [path]);
}

export function useGo(): (route: Route) => void {
  const { navigation } = useServices();
  return useCallback((route) => navigation.go(formatRoute(route)), [navigation]);
}

/** The time, kept fresh to within `every` seconds. */
export function useNow(every = 30): number {
  const { now } = useServices();
  const [time, setTime] = useState(now);
  useEffect(() => {
    const timer = setInterval(() => setTime(now()), every * 1000);
    return () => clearInterval(timer);
  }, [every, now]);
  return time;
}
