/** Where the app is. The browser's address bar, or memory in tests. */
export interface Navigation {
  path: () => string;
  subscribe: (listener: () => void) => () => void;
  go: (path: string) => void;
}

export function browserNavigation(target: Window): Navigation {
  const listeners = new Set<() => void>();
  const notify = () => listeners.forEach((listener) => listener());
  return {
    path: () => target.location.pathname,
    subscribe(listener) {
      if (listeners.size === 0) target.addEventListener('popstate', notify);
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) target.removeEventListener('popstate', notify);
      };
    },
    go(path) {
      if (path === target.location.pathname) return;
      target.history.pushState(null, '', path);
      notify();
    },
  };
}

export function memoryNavigation(start = '/'): Navigation {
  let current = start;
  const listeners = new Set<() => void>();
  return {
    path: () => current,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    go(path) {
      current = path;
      listeners.forEach((listener) => listener());
    },
  };
}
