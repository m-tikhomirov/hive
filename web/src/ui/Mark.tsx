/** An agent's state as a small hexagon, and an agent's face as a larger one. */
import { classes } from '@shared/lib/words';
import type { Agent, Status } from '@/live/workspace';
import styles from './Mark.module.css';

/** Short enough for a cell of the comb. "At limit" is about the agent's login. */
export const STATUS_WORDS: Record<Status, string> = {
  needs: 'needs you',
  working: 'working',
  quota: 'at limit',
  idle: 'idle',
  done: 'finished',
  failed: 'failed',
  cancelled: 'ended',
  offline: 'offline',
};

const HEXAGON = 'M0-9 7.8-4.5V4.5L0 9-7.8 4.5V-4.5Z';
const DETAIL: Partial<Record<Status, string>> = {
  needs: 'M0-4.4V.8M0 3.7v.5',
  done: 'M-3.4.2-.9 2.8 3.6-2.5',
  failed: 'M-3-3 3 3M3-3-3 3',
};

/** Decorative: the words beside it, or its parent's name, say the same. */
export function StatusMark({ status, size = 16 }: { status: Status; size?: number }) {
  return (
    <svg
      className={classes(styles.mark, styles[status])}
      width={size}
      height={size}
      viewBox="-10.2 -10.2 20.4 20.4"
      aria-hidden
    >
      <path className={styles.body} d={HEXAGON} />
      {status === 'quota' && <path className={styles.level} d="M-7.8 1H7.8V4.5L0 9-7.8 4.5Z" />}
      {status === 'working' && <path className={styles.core} d="M0-4 3.5-2V2L0 4-3.5 2V-2Z" />}
      {DETAIL[status] && <path className={styles.detail} d={DETAIL[status]} />}
    </svg>
  );
}

/** Dark enough for white letters, and none of them a status color. */
const FACES = [
  '#5d6a2c',
  '#1f766f',
  '#4f59e0',
  '#2e7a45',
  '#6c6257',
  '#2c5068',
  '#2f5fae',
  '#8a3f5c',
  '#a4552c',
  '#7a7368',
  '#66732a',
  '#4a5459',
  '#96702a',
  '#5f6b70',
  '#7b6f5a',
];

/** The same agent always gets the same color. */
function faceOf(id: string): string | undefined {
  let hash = 0;
  for (const character of id) hash = (hash * 31 + (character.codePointAt(0) ?? 0)) % 9973;
  return FACES[hash % FACES.length];
}

export function Avatar({
  agent,
  size = 26,
}: {
  agent: Pick<Agent, 'id' | 'label'>;
  size?: number;
}) {
  return (
    <svg className={styles.avatar} width={size} height={size} viewBox="0 0 40 40" aria-hidden>
      <path fill={faceOf(agent.id)} d="M20 0 37.3 10V30L20 40 2.7 30V10Z" />
      <text x="20" y="26.5">
        {agent.label.charAt(0).toUpperCase()}
      </text>
    </svg>
  );
}

export function You({ size = 26 }: { size?: number }) {
  return (
    <svg className={styles.avatar} width={size} height={size} viewBox="0 0 40 40" aria-hidden>
      <circle className={styles.you} cx="20" cy="20" r="20" />
      <path
        className={styles.person}
        d="M20 20.5a6 6 0 1 0 0-12 6 6 0 0 0 0 12ZM8.5 32a11.5 9 0 0 1 23 0Z"
      />
    </svg>
  );
}
