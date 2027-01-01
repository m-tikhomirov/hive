import { Button } from '@shared/ui/Button';
import type { ReactNode } from 'react';
import styles from './SignIn.module.css';

/** Nothing on this page works any more; loading it again is the way out. */
export function Stop({ title, children }: { title: string; children: ReactNode }) {
  return (
    <main className={styles.page}>
      <div className={styles.card} role="alert">
        <h1>{title}</h1>
        <p>{children}</p>
        <Button primary onClick={() => window.location.reload()}>
          Reload
        </Button>
      </div>
    </main>
  );
}
