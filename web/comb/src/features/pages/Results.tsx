import type { Found, Result } from '@comb/api/schema';
import { verdict } from '@comb/lib/verdict';
import { excerpt } from '@comb/lib/snippet';
import { useDirectory } from '@comb/live/directory';
import { KNOWLEDGE } from '@comb/live/knowledge';
import { useServices } from '@comb/live/services';
import { Cell } from '@comb/ui/Cell';
import { useLink } from '@comb/ui/link';
import { describe } from '@shared/api/errors';
import { plural, spaced } from '@shared/lib/words';
import { Empty, Problem } from '@shared/ui/Page';
import { useQuery } from '@tanstack/react-query';
import { useEffect, useState } from 'react';
import styles from './Results.module.css';

/** How long to wait for the next letter. */
const PAUSE = 220;

export function Results({ query }: { query: string }) {
  const { api } = useServices();
  const wanted = useSettled(query);
  const { data, error, isFetching, refetch } = useQuery({
    queryKey: [KNOWLEDGE, 'search', wanted],
    queryFn: () => api.search(wanted),
    // The last results stay until there are better ones.
    placeholderData: (before) => before,
  });
  if (error) return <Problem onRetry={() => void refetch()}>{describe(error)}</Problem>;
  return (
    <section className={styles.results} aria-label="Results" aria-busy={isFetching}>
      <p role="status">{data ? said(data) : 'Searching…'}</p>
      {data?.results.length === 0 && (
        <Empty title="Nothing found">Try other words, or fewer of them.</Empty>
      )}
      <ul>
        {data?.results.map((result) => (
          <Hit key={result.slug} result={result} />
        ))}
      </ul>
    </section>
  );
}

const WHY_WORDS: Record<string, string> = {
  embeddings_busy: 'Searching by meaning takes too long right now.',
  embeddings_unavailable:
    'To search by meaning too, run Comb as a service with an embedding model.',
};
const BROKEN = 'Searching by meaning does not work right now.';

/** How much was found, and what the search could not do. */
function said({ results, fallback, coverage }: Found): string {
  const count = plural(results.length, 'page');
  if (fallback !== null) return `${count}, found by their words. ${WHY_WORDS[fallback] ?? BROKEN}`;
  if (coverage.pending > 0)
    return `${count}. Comb is still learning what everything means, so there may be more later.`;
  return count;
}

function Hit({ result }: { result: Result }) {
  const directory = useDirectory();
  const link = useLink();
  const { slug, title, type, snippet, highlights, matched_by } = result;
  // The list of pages can be older than what was found.
  const page = directory.get(slug);
  const unseen = result.unverified || result.page_unverified;
  const reviewed = page?.reviewed === true && !unseen;
  const known = page?.known === true || unseen;
  const pieces = excerpt(snippet, highlights, (target) => directory.get(target)?.title ?? target);
  const byMeaning = matched_by.includes('vector') && !matched_by.includes('text');
  return (
    <li>
      <a {...link({ view: 'pages', slug })} title={verdict({ reviewed, known })}>
        <Cell capped={reviewed} known={known} />
        <span>
          <b>{title.replaceAll('`', '')}</b>{' '}
          <small>
            {spaced(type)}
            {byMeaning && ' with a similar meaning'}
          </small>{' '}
          <span className={styles.excerpt}>
            {pieces.map(({ text, found }, at) => (found ? <mark key={at}>{text}</mark> : text))}
          </span>
        </span>
      </a>
    </li>
  );
}

/** A value once it has stopped changing. */
function useSettled(value: string): string {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), PAUSE);
    return () => clearTimeout(timer);
  }, [value]);
  return settled;
}
