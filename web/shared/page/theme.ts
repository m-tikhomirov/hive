import { useEffect, useState, useSyncExternalStore } from 'react';
import { usePage } from './services';

type Theme = 'light' | 'dark';

/** The theme on the screen and a way to switch to the other one. */
export function useTheme(): [Theme, () => void] {
  const { product, storage } = usePage();
  const key = `${product.id}.theme`;
  const system = useSystemTheme();
  const [chosen, setChosen] = useState<Theme | null>(() => {
    const kept = storage.getItem(key);
    return kept === 'light' || kept === 'dark' ? kept : null;
  });
  useEffect(() => {
    const root = document.documentElement;
    if (chosen) root.dataset.theme = chosen;
    else delete root.dataset.theme;
  }, [chosen]);
  const shown = chosen ?? system;
  const toggle = () => {
    const other = shown === 'light' ? 'dark' : 'light';
    // Back at the system's own colors, the page follows them again.
    if (other === system) storage.removeItem(key);
    else storage.setItem(key, other);
    setChosen(other === system ? null : other);
  };
  return [shown, toggle];
}

const useSystemTheme = () => useSyncExternalStore(onSystemChange, systemTheme);
const darkSystem = () => window.matchMedia('(prefers-color-scheme: dark)');
const systemTheme = (): Theme => (darkSystem().matches ? 'dark' : 'light');

function onSystemChange(changed: () => void): () => void {
  const query = darkSystem();
  query.addEventListener('change', changed);
  return () => query.removeEventListener('change', changed);
}
