import { references, relative } from '@comb/lib/references';
import { useDirectory } from '@comb/live/directory';
import { spaced } from '@shared/lib/words';
import { Markdown, type Dialect } from '@shared/ui/Markdown';
import type { ComponentProps, ReactNode } from 'react';
import { anchor, useCitations } from './citations';
import { useLink } from './link';
import styles from './Prose.module.css';

const DIALECT: Dialect = { plugins: [references], components: { a: Anchor } };

/** What a page says, with its references as links. */
export function Prose({ text }: { text: string }) {
  return <Markdown text={text} dialect={DIALECT} />;
}

type AnchorProps = ComponentProps<'a'> & {
  'data-evidence'?: string;
  'data-page'?: string;
  'data-relation'?: string;
};

function Anchor(props: AnchorProps) {
  const { href = '', children } = props;
  const { page } = useCitations();
  const evidence = props['data-evidence'];
  const slug = props['data-page'] ?? relative(href, page.slug);
  if (evidence) return <Citation entry={evidence} />;
  if (slug)
    return (
      <PageLink slug={slug} relation={props['data-relation']}>
        {children}
      </PageLink>
    );
  return (
    <a href={href} target="_blank" rel="noopener noreferrer">
      {children}
    </a>
  );
}

interface PageLinkProps {
  slug: string;
  relation?: string | undefined;
  /** The words of the link, when the page's own title would not fit there. */
  children?: ReactNode;
}

export function PageLink({ slug, relation, children }: PageLinkProps) {
  const directory = useDirectory();
  const link = useLink();
  const target = directory.get(slug);
  const words = typeof children === 'string' && children !== '' ? children : target?.title;
  return (
    <>
      {relation && <span className={styles.relation}>{spaced(relation)} </span>}
      {target ? (
        <a className={styles.page} {...link({ view: 'pages', slug })}>
          {words}
        </a>
      ) : (
        <span className={styles.broken} title={`There is no page ${slug}`}>
          {words ?? slug}
          <span className={styles.hidden}> (this page does not exist)</span>
        </span>
      )}
    </>
  );
}

function Citation({ entry }: { entry: string }) {
  const { numbers, show } = useCitations();
  const number = numbers.get(entry);
  if (number === undefined)
    return (
      <span
        className={styles.missing}
        role="img"
        aria-label="Evidence is missing"
        title="This evidence is missing"
      >
        ?
      </span>
    );
  return (
    <a
      className={styles.citation}
      href={`#${anchor(entry)}`}
      aria-label={`Evidence ${number}`}
      onPointerEnter={() => show(entry)}
      onPointerLeave={() => show(null)}
      onClick={(event) => {
        event.preventDefault();
        show(entry);
        const card = document.getElementById(anchor(entry));
        card?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
        card?.focus({ preventScroll: true });
      }}
    >
      {number}
    </a>
  );
}
