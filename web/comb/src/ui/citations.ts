import type { Page } from '@comb/api/schema';
import { cited } from '@comb/lib/references';
import { createContext, useContext } from 'react';

/** What the references in a text refer to. */
export interface Citations {
  page: Page;
  /** Each entry's number, in the order in which the text cites them. */
  numbers: ReadonlyMap<string, number>;
  /** The entry that somebody asked to see. */
  shown: string | null;
  show: (entry: string | null) => void;
}

export const CitationsContext = createContext<Citations | null>(null);

export function useCitations(): Citations {
  const citations = useContext(CitationsContext);
  if (!citations) throw new Error('References need a CitationsContext');
  return citations;
}

/** Cited entries first, then the others; newest first among those. */
export function number({ text, timeline }: Page): Map<string, number> {
  const ids = timeline.map(({ id }) => id);
  const known = cited(text).filter((id) => ids.includes(id));
  return new Map([...new Set([...known, ...ids])].map((id, at) => [id, at + 1]));
}

export const anchor = (entry: string): string => `evidence-${entry}`;
