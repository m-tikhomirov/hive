import type { Actor } from '@comb/api/schema';
import { spaced } from '@shared/lib/words';
import { useNeighbour } from '@shared/page/neighbour';
import styles from './Who.module.css';

/** Who did something, as a part of a sentence. */
export function who({ kind, name, role }: Actor): string {
  switch (kind) {
    case 'human':
      return 'you';
    case 'agent':
      return role ? `${spaced(role)} agent` : 'an agent';
    case 'client':
      return name ?? 'a program';
    case 'collector':
      return 'Hive';
    default:
      return 'an edit outside Comb';
  }
}

/** Who did something. While Hive's page runs, an agent's name leads to its chat there. */
export function Who({ actor }: { actor: Actor }) {
  const hive = useNeighbour();
  const words = who(actor);
  if (actor.kind !== 'agent' || actor.id === null || !hive) return words;
  return (
    <a
      className={styles.agent}
      href={`${hive.address}/chats/${encodeURIComponent(actor.id)}`}
      target="_blank"
      rel="noreferrer"
      title="Open the chat in Hive"
    >
      {words}
    </a>
  );
}
