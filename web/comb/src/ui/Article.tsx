import type { Page } from '@comb/api/schema';
import { isNote } from '@comb/lib/sections';
import { spaced } from '@shared/lib/words';
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import styles from './Article.module.css';
import { Cell } from './Cell';
import { CitationsContext, number } from './citations';
import { Evidence } from './Evidence';
import { Prose } from './Prose';
import { When } from './When';
import { Who, who } from './Who';

interface Props {
  page: Page;
  /** Move the focus here, because what had it is gone. */
  focused?: boolean;
  actions?: ReactNode;
  /** Below the evidence. */
  aside?: ReactNode;
}

/** A page to read: what it says, and beside it what that is based on. */
export function Article({ page, focused = false, actions, aside }: Props) {
  const title = useRef<HTMLHeadingElement>(null);
  const [shown, show] = useState<string | null>(null);
  const numbers = useMemo(() => number(page), [page]);
  const citations = useMemo(() => ({ page, numbers, shown, show }), [page, numbers, shown]);
  useEffect(() => {
    if (focused) title.current?.focus();
  }, [focused]);
  const note = isNote(page.slug);
  return (
    <CitationsContext value={citations}>
      <article className={styles.article} aria-labelledby="article-title">
        <header>
          <div>
            <p className={styles.kind}>
              <Cell capped={page.reviewed} />
              {spaced(page.kind)}
            </p>
            <h1 id="article-title" ref={title} tabIndex={-1}>
              {note ? `A note from ${who(page.author)}` : page.title}
            </h1>
            <Standing page={page} />
          </div>
          {actions}
        </header>
        <div className={styles.columns}>
          <div className={styles.text}>
            <Prose text={page.text} />
          </div>
          <div className={styles.beside}>
            {!(note && page.timeline.length === 0) && <Evidence />}
            {aside}
          </div>
        </div>
      </article>
    </CitationsContext>
  );
}

/** Who wrote it, and whether somebody has looked at it since. */
function Standing({ page }: { page: Page }) {
  return (
    <p className={styles.standing}>
      <span>
        Changed by <Who actor={page.author} />, <When at={page.updated} />.
      </span>{' '}
      <Verdict page={page} />
    </p>
  );
}

function Verdict({ page: { decision, review, reviewed, external } }: { page: Page }) {
  if (decision) {
    const word = decision.decision === 'accept' ? 'Accepted' : 'Rejected';
    return `${word} by ${who(decision.by)}: ${decision.reason}`;
  }
  if (!reviewed && external)
    return 'It was edited outside Comb, so earlier reviews do not count any more.';
  if (!review) return !reviewed && 'Nobody has reviewed it yet.';
  const words = reviewed ? `Reviewed by ${who(review.by)},` : 'Last reviewed';
  return (
    <>
      {words} <When at={review.at} />.
    </>
  );
}
