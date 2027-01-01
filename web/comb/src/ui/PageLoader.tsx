import type { Page } from '@comb/api/schema';
import { useDirectory } from '@comb/live/directory';
import { usePage } from '@comb/live/knowledge';
import { describe, missing } from '@shared/api/errors';
import { Empty, Problem } from '@shared/ui/Page';
import type { ReactNode } from 'react';
import styles from './PageLoader.module.css';

interface Props {
  slug: string;
  children: (page: Page) => ReactNode;
}

/** A page once it is here, or why it is not. */
export function PageLoader({ slug, children }: Props) {
  const { data, error, refetch } = usePage(slug, useDirectory().get(slug)?.hash);
  if (data) return children(data);
  if (missing(error))
    return <Empty title="There is no such page">It may have been removed or renamed.</Empty>;
  if (!error) return null;
  return (
    <div className={styles.problem}>
      <Problem onRetry={() => void refetch()}>{describe(error)}</Problem>
    </div>
  );
}
