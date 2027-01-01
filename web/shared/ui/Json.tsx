import type { Line } from '@shared/lib/json';
import type { CSSProperties } from 'react';
import styles from './Json.module.css';

/** JSON in colour: inside a sentence when it is short, otherwise a line for each part. */
export function Json({ lines }: { lines: Line[] }) {
  const [first, second] = lines;
  if (first && !second) return <code className={styles.json}>{coloured(first)}</code>;
  return (
    <code className={styles.block}>
      {lines.map((line, at) => (
        <span key={at} className={styles.line} style={{ '--depth': line.depth } as CSSProperties}>
          {'  '.repeat(line.depth)}
          {coloured(line)}
        </span>
      ))}
    </code>
  );
}

const coloured = ({ tokens }: Line) =>
  tokens.map(({ kind, text }, at) => (
    <span key={at} className={styles[kind]}>
      {text}
    </span>
  ));
