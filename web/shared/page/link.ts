import { useCallback, useSyncExternalStore, type MouseEvent } from 'react';
import { usePage } from './services';

export interface LinkProps {
  href: string;
  onClick: (event: MouseEvent) => void;
}

/** The current path. */
export function usePath(): string {
  const { navigation } = usePage();
  return useSyncExternalStore(navigation.subscribe, navigation.path);
}

/** A real address of this page, followed without loading the page again. */
export function usePathLink(): (path: string) => LinkProps {
  const { navigation } = usePage();
  return useCallback(
    (path) => ({
      href: path,
      onClick: (event) => {
        const elsewhere = event.metaKey || event.ctrlKey || event.shiftKey || event.button !== 0;
        if (elsewhere) return;
        event.preventDefault();
        navigation.go(path);
      },
    }),
    [navigation],
  );
}
