import type { Page } from '@comb/api/schema';

/** Whether a person reads the same on both. Comb can save a page again without a new word. */
export const sameWords = (one: Page, other: Page): boolean => wordsOf(one) === wordsOf(other);

const wordsOf = ({ slug, title, kind, tags, aliases, text, timeline }: Page): string =>
  JSON.stringify([slug, title, kind, tags, aliases, text, timeline]);
