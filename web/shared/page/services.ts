import type { Neighbour } from '@shared/api/transport';
import type { Navigation } from '@shared/lib/navigation';
import { createContext, useContext } from 'react';

/** Which page this is, in the words that differ between them. */
export interface Product {
  /** For what the browser keeps. */
  id: string;
  name: string;
  /** The command that serves the page. */
  command: string;
  /** Above the form that asks for the link. */
  welcome: string;
  /** What still holds when the page does not work. */
  reassurance: string;
  /** What its link looks like. */
  link: string;
  logo: {
    viewBox: string;
    strokes: { path: string; width: number }[];
  };
}

/** What every page needs from outside, so tests can supply their own. */
export interface PageServices {
  product: Product;
  navigation: Navigation;
  /** Where this browser keeps its settings. */
  storage: Storage;
  /** The other product's page, when it runs on this computer. */
  findNeighbour: () => Promise<Neighbour | null>;
}

export const PageContext = createContext<PageServices | null>(null);

export function usePage(): PageServices {
  const services = useContext(PageContext);
  if (!services) throw new Error('Components need a PageContext');
  return services;
}
