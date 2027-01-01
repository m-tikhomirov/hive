import type { Entry } from '@comb/api/schema';
import { classes, plural } from '@shared/lib/words';
import { anchor, useCitations } from './citations';
import styles from './Evidence.module.css';
import { PageLink, Prose } from './Prose';
import prose from './Prose.module.css';
import { When } from './When';
import { Who } from './Who';

/** What a page is based on, numbered as its text cites it. */
export function Evidence() {
  const { page, numbers } = useCitations();
  const inOrder = page.timeline.toSorted(
    (a, b) => (numbers.get(a.id) ?? 0) - (numbers.get(b.id) ?? 0),
  );
  return (
    <section className={styles.evidence} aria-label="Evidence">
      <h2>
        {inOrder.length === 0 ? 'No evidence' : `${plural(inOrder.length, 'piece')} of evidence`}
      </h2>
      {inOrder.map((entry) => (
        // Everything is new on a page that nobody has reviewed.
        <Piece
          key={entry.id}
          entry={entry}
          fresh={page.review !== null && page.unreviewed.has(entry.id)}
        />
      ))}
    </section>
  );
}

/** A source that Comb gives to what it writes itself. */
const NAMES: Record<string, string> = { 'review:explicit-decision': 'Decision' };

const Note = ({ slug }: { slug: string }) => (
  <>
    Copied from <PageLink slug={slug}>a note</PageLink>
  </>
);

function Piece({ entry, fresh }: { entry: Entry; fresh: boolean }) {
  const { numbers, shown } = useCitations();
  const { id, source, actor, at, note, text } = entry;
  return (
    <article
      id={anchor(id)}
      tabIndex={-1}
      aria-label={`Evidence ${numbers.get(id) ?? ''}`}
      className={classes(styles.piece, shown === id && styles.shown)}
    >
      <header>
        <span className={prose.number} aria-hidden>
          {numbers.get(id)}
        </span>
        <b>{note === null ? (NAMES[source] ?? source) : <Note slug={note} />}</b>
        {fresh && <span className={styles.fresh}>New</span>}
      </header>
      <Prose text={text} />
      <footer>
        Added by <Who actor={actor} />, <When at={at} />
      </footer>
    </article>
  );
}
