import { jsonLines, markJson } from '@shared/lib/json';
import { memo, type AnchorHTMLAttributes } from 'react';
import ReactMarkdown, { type Components, type Options } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { Json } from './Json';
import styles from './Markdown.module.css';

const components: Components = {
  a: ({ href, children }: AnchorHTMLAttributes<HTMLAnchorElement>) => (
    <a href={href} target="_blank" rel="noopener noreferrer">
      {children}
    </a>
  ),
  // Loading a picture would tell another server that this was read.
  img: ({ src, alt }) => (
    <a href={src} target="_blank" rel="noopener noreferrer">
      {alt ?? 'Picture'}
    </a>
  ),
  code: ({ className, children }) => {
    // Only a block ends with a line break.
    const lines =
      typeof children === 'string' ? jsonLines(children, { alone: children.endsWith('\n') }) : null;
    return lines ? <Json lines={lines} /> : <code className={className}>{children}</code>;
  },
};

/** What a page adds to Markdown. Keep it in a constant, so that text is not read again. */
export interface Dialect {
  plugins: NonNullable<Options['remarkPlugins']>;
  components: Components;
}

const PLAIN: Dialect = { plugins: [], components: {} };

interface Props {
  text: string;
  dialect?: Dialect;
}

/** What an agent wrote. HTML in it stays text. */
export const Markdown = memo(function Markdown({ text, dialect = PLAIN }: Props) {
  return (
    <div className={styles.text}>
      <ReactMarkdown
        components={{ ...components, ...dialect.components }}
        remarkPlugins={[remarkGfm, ...dialect.plugins]}
      >
        {markJson(text)}
      </ReactMarkdown>
    </div>
  );
});
