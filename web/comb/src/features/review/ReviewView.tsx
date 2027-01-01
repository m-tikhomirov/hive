import type { Summary } from '@comb/api/schema';
import { inOrder, useQueue, type Queue } from '@comb/live/knowledge';
import { Article } from '@comb/ui/Article';
import { Cell } from '@comb/ui/Cell';
import { useGo, useLink } from '@comb/ui/link';
import { PageLoader } from '@comb/ui/PageLoader';
import { PageMenu } from '@comb/ui/PageMenu';
import { ReviewBar } from '@comb/ui/ReviewBar';
import { plural, spaced } from '@shared/lib/words';
import { Icon } from '@shared/ui/Icon';
import { Empty } from '@shared/ui/Page';
import { useState } from 'react';
import styles from './ReviewView.module.css';

/** What agents wrote and nobody has looked at, one after the other. */
export function ReviewView({ slug }: { slug: string | null }) {
  const queue = useQueue();
  const go = useGo();
  const [outcome, setOutcome] = useState<string | null>(null);
  // Without a page in the address, the first one opens. It stays when others get ahead of it.
  const [first, setFirst] = useState<string | null>(null);
  const waiting = queue ? inOrder(queue) : [];
  const open = slug ?? first ?? waiting[0]?.slug;
  if (!queue) return <Reading />;
  const opened = slug === null ? (open ?? null) : null;
  if (opened !== first) setFirst(opened);
  if (open === undefined) return queue.complete ? <Done outcome={outcome} /> : <Reading />;

  const next = (said: string) => {
    const at = waiting.findIndex((page) => page.slug === open);
    setOutcome(said);
    setFirst(null);
    go({ view: 'review', slug: (waiting[at + 1] ?? waiting[at - 1])?.slug ?? null });
  };
  return (
    <div className={styles.split} data-open={slug !== null || undefined}>
      <List queue={queue} open={open} outcome={outcome} />
      <Reader key={open} slug={open} moved={outcome !== null} onDone={next} />
    </div>
  );
}

/** What waits is not known yet, so this must not look as if nothing did. */
function Reading() {
  return (
    <section className={styles.done}>
      <p role="status">Reading the pages…</p>
    </section>
  );
}

function Done({ outcome }: { outcome: string | null }) {
  return (
    <section className={styles.done}>
      <Empty title="Everything is reviewed">
        <span role="status">{outcome ?? 'New pages and changes by agents show up here.'}</span>
        <Cell capped size={64} />
      </Empty>
    </section>
  );
}

interface ListProps {
  queue: Queue;
  open: string;
  outcome: string | null;
}

function List({ queue, open, outcome }: ListProps) {
  const link = useLink();
  const groups = [
    { name: 'Proposals', pages: queue.proposals },
    { name: 'Pages', pages: queue.pages },
    { name: 'Notes', pages: queue.notes },
  ].filter(({ pages }) => pages.length > 0);
  const summary = `${plural(inOrder(queue).length, 'thing')} to read.`;
  return (
    <section className={styles.list} aria-labelledby="queue-title">
      <header>
        <h1 id="queue-title">To review</h1>
        <p role="status">{outcome ?? summary}</p>
      </header>
      {groups.map(({ name, pages }) => (
        <section key={name} aria-label={name}>
          <h2>
            {name} <span>{pages.length}</span>
          </h2>
          <ul>
            {pages.map((page) => (
              <li key={page.slug}>
                <a
                  {...link({ view: 'review', slug: page.slug })}
                  aria-current={page.slug === open ? 'true' : undefined}
                >
                  <Cell capped={false} asks={name === 'Proposals'} />
                  <Name page={page} note={name === 'Notes'} />
                </a>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </section>
  );
}

function Name({ page, note }: { page: Summary; note: boolean }) {
  return (
    <span>
      <b>{page.title.replaceAll('`', '')}</b>{' '}
      {!note && page.kind !== 'proposal' && <small>{spaced(page.kind)}</small>}
    </span>
  );
}

interface ReaderProps {
  slug: string;
  /** Whether the one before was just done with. */
  moved: boolean;
  onDone: (outcome: string) => void;
}

function Reader({ slug, moved, onDone }: ReaderProps) {
  const link = useLink();
  const go = useGo();
  return (
    <section className={styles.reader} aria-label="The page to review">
      <a className={styles.back} {...link({ view: 'review', slug: null })}>
        <Icon name="back" /> To review
      </a>
      <PageLoader slug={slug}>
        {(page) => (
          <>
            <div className={styles.scroll}>
              <Article
                page={page}
                focused={moved}
                actions={
                  <PageMenu
                    page={page}
                    items={[{ label: 'Open page', onPick: () => go({ view: 'pages', slug }) }]}
                    onRemoved={onDone}
                  />
                }
              />
            </div>
            <ReviewBar page={page} onDone={onDone} />
          </>
        )}
      </PageLoader>
    </section>
  );
}
