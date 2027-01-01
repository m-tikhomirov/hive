/** Everything Comb has told this page, under one key, so one action can refresh it all. */
import type { Links } from '@comb/api/links';
import type { Page, Summary } from '@comb/api/schema';
import { isNote, isProposal } from '@comb/lib/sections';
import { useQuery, type UseQueryResult } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import { useServices } from './services';

export const KNOWLEDGE = 'knowledge';
const PAGES = [KNOWLEDGE, 'pages'];
/** Comb tells nobody about changes, so the page asks now and then. */
const INTERVAL = 10_000;
/** While it is still reading what many pages say. */
const SOON = 50;

const settled = (pages: Summary[] = []): boolean => pages.every(({ known }) => known);

/** Every page, as one component keeps asking for them. */
export function usePages(): UseQueryResult<Summary[]> {
  const { api } = useServices();
  return useQuery({ queryKey: PAGES, queryFn: api.pages, staleTime: INTERVAL });
}

/** Keep asking for the pages. One component does this for all. */
export function useWatch(enabled: boolean): UseQueryResult<Summary[]> {
  const { api } = useServices();
  return useQuery({
    queryKey: PAGES,
    queryFn: api.pages,
    refetchInterval: ({ state }) => (settled(state.data) ? INTERVAL : SOON),
    enabled,
  });
}

/**
 * What a page says. `hash` is the one that Comb lists for it. What came with exactly that
 * hash never changes; anything else is newer than the list, and asked for again.
 */
export function usePage(slug: string, hash: string | undefined): UseQueryResult<Page> {
  const { api } = useServices();
  return useQuery({
    queryKey: [KNOWLEDGE, 'page', slug, hash],
    queryFn: () => api.page(slug),
    staleTime: ({ state }) => (state.data?.hash === hash ? Infinity : 0),
    refetchInterval: ({ state }) => (state.data && state.data.hash !== hash ? INTERVAL : false),
    // The text stays on the screen while its next version arrives.
    placeholderData: (before) => (before?.slug === slug ? before : undefined),
  });
}

/** Other pages change these too, so they are asked for now and then. */
export function useLinks({ slug, hash }: Page, incoming: boolean): UseQueryResult<Links> {
  const { api } = useServices();
  return useQuery({
    queryKey: [KNOWLEDGE, 'links', slug, incoming, hash],
    queryFn: () => api.links(slug, incoming),
    refetchInterval: INTERVAL,
    placeholderData: (before, query) => (query?.queryKey[2] === slug ? before : undefined),
  });
}

/** What waits for a person, in the order in which to read it. */
export interface Queue {
  proposals: Summary[];
  pages: Summary[];
  notes: Summary[];
  /** False while Comb still reads pages, which may wait as well. */
  complete: boolean;
}

/** Undefined until it is known what waits. */
export function useQueue(): Queue | undefined {
  const { data } = usePages();
  // Afterwards, the queue stays while Comb reads what has changed.
  const [ready, setReady] = useState(false);
  if (!ready && data && settled(data)) setReady(true);
  return useMemo(() => {
    if (!ready) return undefined;
    const open = (data ?? []).filter(({ known, waits }) => known && waits);
    return {
      proposals: open.filter(({ slug }) => isProposal(slug)),
      pages: open.filter(({ slug }) => !isProposal(slug) && !isNote(slug)),
      notes: open.filter(({ slug }) => isNote(slug)),
      complete: settled(data),
    };
  }, [data, ready]);
}

export const inOrder = ({ proposals, pages, notes }: Queue): Summary[] => [
  ...proposals,
  ...pages,
  ...notes,
];
