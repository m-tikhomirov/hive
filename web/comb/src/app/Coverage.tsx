import { isNote, isProposal } from '@comb/lib/sections';
import { usePages } from '@comb/live/knowledge';
import styles from './Coverage.module.css';

const COLUMNS = 9;
const ROWS = 5;
const WIDTH = 22;
const HEIGHT = 19;
const CELL = 'M11 1.2 19.9 6.3V16.6L11 21.8 2.1 16.6V6.3Z';

/** A piece of comb that fills as people review pages. */
export function Coverage() {
  const { data } = usePages();
  const pages = (data ?? []).filter(({ slug }) => !isNote(slug) && !isProposal(slug));
  if (pages.length === 0) return null;
  const reviewed = pages.filter((page) => page.known && page.reviewed).length;
  const count = Math.min(pages.length, COLUMNS * ROWS);
  const capped = Math.round((reviewed / pages.length) * count);
  const rows = Math.ceil(count / COLUMNS);
  return (
    <aside className={styles.coverage} aria-label="Reviewed pages">
      <svg viewBox={`0 0 ${(COLUMNS + 0.5) * WIDTH} ${rows * HEIGHT + 5}`} aria-hidden>
        {Array.from({ length: count }, (_, at) => {
          const row = Math.floor(at / COLUMNS);
          const x = ((at % COLUMNS) + (row % 2) / 2) * WIDTH;
          return (
            <path
              key={at}
              d={CELL}
              transform={`translate(${x} ${row * HEIGHT})`}
              className={at < capped ? styles.capped : undefined}
            />
          );
        })}
      </svg>
      <p>
        {pages.every(({ known }) => known) ? '' : 'At least '}
        {reviewed} of {pages.length} pages reviewed
      </p>
    </aside>
  );
}
