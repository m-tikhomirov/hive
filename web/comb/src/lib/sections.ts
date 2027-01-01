/** Where pages are filed: the first part of a slug. */
import { spaced } from '@shared/lib/words';

const NAMES: Record<string, string> = { inbox: 'Notes', review: 'Proposals', '': 'Other' };
const FIRST = ['components', 'concepts', 'decisions', 'operations', 'incidents', 'people'];
const LAST = ['', 'reports', 'review', 'inbox'];

export const isNote = (slug: string): boolean => slug.startsWith('inbox/');
export const isProposal = (slug: string): boolean => slug.startsWith('review/');

export interface Section<Page> {
  name: string;
  pages: Page[];
}

/** The usual sections in a fixed order, with any others between them. */
export function sections<Page extends { slug: string; title: string }>(
  pages: Page[],
): Section<Page>[] {
  const filed = Map.groupBy(pages, ({ slug }) => slug.slice(0, Math.max(0, slug.indexOf('/'))));
  const place = (prefix: string): number => {
    if (FIRST.includes(prefix)) return FIRST.indexOf(prefix) - FIRST.length;
    return LAST.indexOf(prefix) + 1;
  };
  return [...filed]
    .toSorted(([a], [b]) => place(a) - place(b) || a.localeCompare(b))
    .map(([prefix, filedHere]) => ({
      name: NAMES[prefix] ?? spaced(prefix),
      pages: filedHere.toSorted((a, b) => a.title.localeCompare(b.title)),
    }));
}
