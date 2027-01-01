import type { Summary } from '@comb/api/schema';
import { createContext, useContext, useMemo } from 'react';
import { usePages } from './knowledge';

/** Every page by its slug. */
type Directory = ReadonlyMap<string, Summary>;

/** Made once, however many links on the page look into it. */
export const DirectoryContext = createContext<Directory>(new Map());

export const useDirectory = (): Directory => useContext(DirectoryContext);

export function useNewDirectory(): Directory {
  const { data } = usePages();
  return useMemo(() => new Map(data?.map((page) => [page.slug, page])), [data]);
}
