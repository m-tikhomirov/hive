import { Article } from '@comb/ui/Article';
import { useGo, useLink } from '@comb/ui/link';
import { PageLoader } from '@comb/ui/PageLoader';
import { PageMenu } from '@comb/ui/PageMenu';
import { ReviewBar } from '@comb/ui/ReviewBar';
import { Icon } from '@shared/ui/Icon';
import { Catalog } from './Catalog';
import styles from './PagesView.module.css';
import { Surroundings } from './Surroundings';

interface Props {
  slug: string | null;
  /** What was searched for last, kept while somebody reads. */
  query: string;
  onQuery: (query: string) => void;
}

export function PagesView({ slug, query, onQuery }: Props) {
  if (slug === null) return <Catalog query={query} onQuery={onQuery} />;
  return <Reading key={slug} slug={slug} searched={query.trim() !== ''} />;
}

function Reading({ slug, searched }: { slug: string; searched: boolean }) {
  const link = useLink();
  const go = useGo();
  return (
    <section className={styles.reading} aria-label="Page">
      <a className={styles.back} {...link({ view: 'pages', slug: null })}>
        <Icon name="back" /> {searched ? 'Search results' : 'All pages'}
      </a>
      <PageLoader slug={slug}>
        {(page) => (
          <>
            <div className={styles.scroll}>
              <Article
                page={page}
                actions={
                  <PageMenu page={page} onRemoved={() => go({ view: 'pages', slug: null })} />
                }
                aside={<Surroundings page={page} />}
              />
            </div>
            <ReviewBar page={page} />
          </>
        )}
      </PageLoader>
    </section>
  );
}
