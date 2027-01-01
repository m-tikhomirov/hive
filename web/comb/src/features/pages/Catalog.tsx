import type { Summary } from '@comb/api/schema';
import { sections, type Section } from '@comb/lib/sections';
import { verdict } from '@comb/lib/verdict';
import { usePages } from '@comb/live/knowledge';
import { Cell } from '@comb/ui/Cell';
import { useLink } from '@comb/ui/link';
import { describe } from '@shared/api/errors';
import { plural } from '@shared/lib/words';
import { Button } from '@shared/ui/Button';
import { Icon } from '@shared/ui/Icon';
import { Empty, Page, Problem } from '@shared/ui/Page';
import { useMemo, useState } from 'react';
import styles from './Catalog.module.css';
import { Results } from './Results';

interface Props {
  query: string;
  onQuery: (query: string) => void;
}

/** Every page by section, or what a search finds. */
export function Catalog({ query, onQuery }: Props) {
  const { data, error, refetch } = usePages();
  const filed = useMemo(() => sections(data ?? []), [data]);
  const summary = data ? plural(data.length, 'page') : 'Opening the comb';
  return (
    <Page title="Pages" summary={summary}>
      <div className={styles.body}>
        <label className={styles.search}>
          <Icon name="search" />
          <input
            type="search"
            aria-label="Search"
            placeholder="Ask a question or search for words"
            autoComplete="off"
            value={query}
            onChange={(event) => onQuery(event.target.value)}
          />
        </label>
        {error && !data && <Problem onRetry={() => void refetch()}>{describe(error)}</Problem>}
        {query.trim() !== '' ? (
          <Results query={query.trim()} />
        ) : (
          <div className={styles.sections}>
            {filed.map((section) => (
              <Shelf key={section.name} {...section} />
            ))}
          </div>
        )}
        {data?.length === 0 && (
          <Empty title="This comb is empty">
            <span>
              Agents fill it while they work. You can add a note yourself with{' '}
              <code>comb capture</code>.
            </span>
          </Empty>
        )}
      </div>
    </Page>
  );
}

/** More than this is a wall of names. */
const AT_ONCE = 12;

function Shelf({ name, pages }: Section<Summary>) {
  const link = useLink();
  const [whole, setWhole] = useState(false);
  const shown = whole ? pages : pages.slice(0, AT_ONCE);
  return (
    <section className={styles.shelf} aria-label={name}>
      <h2>
        {name} <span>{pages.length}</span>
      </h2>
      <ul>
        {shown.map(({ slug, title, reviewed, known }) => (
          <li key={slug}>
            <a {...link({ view: 'pages', slug })} title={verdict({ reviewed, known })}>
              <Cell capped={reviewed} known={known} />
              <span>{title.replaceAll('`', '')}</span>
            </a>
          </li>
        ))}
      </ul>
      {pages.length > shown.length && (
        <Button onClick={() => setWhole(true)}>Show all {pages.length}</Button>
      )}
    </section>
  );
}
