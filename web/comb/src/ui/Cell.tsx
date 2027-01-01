import { classes } from '@shared/lib/words';
import styles from './Cell.module.css';

const OUTLINE = 'M8 1 14.06 4.5V11.5L8 15 1.94 11.5V4.5Z';

interface Props {
  /** Bees cap a cell once its honey is ready. Here, somebody has reviewed the page. */
  capped: boolean;
  /** A dashed edge while Comb is still reading the page. */
  known?: boolean;
  /** It waits for a decision. */
  asks?: boolean;
  size?: number;
}

export function Cell({ capped, known = true, asks = false, size = 16 }: Props) {
  const look = classes(styles.cell, known && capped && styles.capped, asks && styles.asks);
  return (
    <svg className={look} viewBox="0 0 16 16" width={size} height={size} aria-hidden>
      <path d={OUTLINE} strokeDasharray={known ? undefined : '2 1.5'} />
    </svg>
  );
}
