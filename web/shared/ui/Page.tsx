import { describe } from '@shared/api/errors';
import type { ReactNode } from 'react';
import { Button } from './Button';
import styles from './Page.module.css';

interface Props {
  title: string;
  summary: string;
  children: ReactNode;
}

/** A full-height panel with one heading. */
export function Page({ title, summary, children }: Props) {
  return (
    <section className={styles.page} aria-labelledby="page-title">
      <header>
        <h1 id="page-title">{title}</h1>
        <p>{summary}</p>
      </header>
      {children}
    </section>
  );
}

interface EmptyProps {
  title: string;
  children?: ReactNode;
}

export function Empty({ title, children }: EmptyProps) {
  return (
    <div className={styles.empty}>
      <b>{title}</b>
      {children}
    </div>
  );
}

interface ProblemProps {
  children: ReactNode;
  /** Offers to try again, when that can help. */
  onRetry?: (() => void) | undefined;
}

/** Something went wrong, in a box of its own. */
export function Problem({ children, onRetry }: ProblemProps) {
  return (
    <div className={styles.problem} role="alert">
      <span>{children}</span>
      {onRetry && <Button onClick={onRetry}>Try again</Button>}
    </div>
  );
}

/** Why an action failed, next to where it was taken. */
export function ErrorLine({ error }: { error: Error | null }) {
  return (
    error && (
      <p className={styles.errorLine} role="alert">
        {describe(error)}
      </p>
    )
  );
}
