import type { Links } from '@comb/api/links';
import type { Page, Reference } from '@comb/api/schema';
import { useLinks } from '@comb/live/knowledge';
import { useLink } from '@comb/ui/link';
import { PageLink } from '@comb/ui/Prose';
import { When } from '@comb/ui/When';
import { describe } from '@shared/api/errors';
import { listed, spaced } from '@shared/lib/words';
import { Button } from '@shared/ui/Button';
import { Problem } from '@shared/ui/Page';
import { useState } from 'react';
import styles from './Surroundings.module.css';

/** The pages around this one, and what else Comb knows about it. */
export function Surroundings({ page }: { page: Page }) {
  return (
    <>
      <LinkedPages page={page} />
      <dl className={styles.about} aria-label="About this page">
        {page.aliases.length > 0 && (
          <div>
            <dt>Also called</dt>
            <dd>{listed(page.aliases)}</dd>
          </div>
        )}
        {page.tags.length > 0 && (
          <div>
            <dt>Tags</dt>
            <dd>{listed(page.tags)}</dd>
          </div>
        )}
        <div>
          <dt>Created</dt>
          <dd>
            <When at={page.created} />
          </dd>
        </div>
        <div>
          <dt>Name in Comb</dt>
          <dd>
            <code>{page.slug}</code>
          </dd>
        </div>
      </dl>
    </>
  );
}

function LinkedPages({ page }: { page: Page }) {
  const [to, from] = [useLinks(page, false), useLinks(page, true)];
  const failed = to.error ?? from.error;
  return (
    <>
      <Related title="Links to" references={to.data?.references ?? []} />
      <Related title="Linked from" references={from.data?.references ?? []} />
      {failed ? (
        <Problem onRetry={() => void Promise.all([to.refetch(), from.refetch()])}>
          {to.data && from.data
            ? 'These links may be out of date.'
            : 'Some links are missing here.'}{' '}
          {describe(failed)}
        </Problem>
      ) : (
        <Gaps gaps={[to.data?.gap, from.data?.gap]} />
      )}
    </>
  );
}

function Gaps({ gaps }: { gaps: (Links['gap'] | undefined)[] }) {
  const link = useLink();
  if (gaps.includes('changes'))
    return <p className={styles.gap}>Some links may be missing here while Comb keeps changing.</p>;
  return (
    gaps.includes('relations') && (
      <p className={styles.gap}>
        Some links may be missing here, because Comb cannot read every relation.{' '}
        <a {...link({ view: 'problems' })}>See the problems</a>
      </p>
    )
  );
}

/** More than this is a wall of names. */
const AT_ONCE = 20;

function Related({ title, references }: { title: string; references: Reference[] }) {
  const [whole, setWhole] = useState(false);
  if (references.length === 0) return null;
  const shown = whole ? references : references.slice(0, AT_ONCE);
  return (
    <nav className={styles.related} aria-label={title}>
      <h2>{title}</h2>
      <ul>
        {shown.map(({ slug, typed }) => (
          <li key={slug}>
            <PageLink slug={slug} />
            {typed.length > 0 && (
              <small>{listed(typed.map(({ predicate }) => spaced(predicate).toLowerCase()))}</small>
            )}
          </li>
        ))}
      </ul>
      {references.length > shown.length && (
        <Button onClick={() => setWhole(true)}>Show all {references.length}</Button>
      )}
    </nav>
  );
}
