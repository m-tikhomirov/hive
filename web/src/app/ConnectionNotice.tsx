import { useLive, useWorkspace } from '@/live/hooks';
import type { LiveState } from '@/live/store';
import type { Workspace } from '@/live/workspace';
import styles from './ConnectionNotice.module.css';

/** One line when the page may not show what is going on right now. */
export function ConnectionNotice({ crowded }: { crowded: boolean }) {
  const link = useLive((state) => state.link);
  const workspace = useWorkspace();
  const text = crowded ? CROWDED : notice(link, workspace);
  return <div role="status">{text && <p className={styles.notice}>{text}</p>}</div>;
}

const CROWDED = 'Hive is open in too many windows. This one continues once another is closed.';

function notice(link: LiveState['link'], workspace: Workspace): string | null {
  const { connection, error, truncated } = workspace;
  if (link === 'lost') return 'Connecting again. Is hivectl web still running?';
  if (connection === 'lost') return 'Hive is not answering. Trying again…';
  if (connection === 'waiting') return 'Hive is busy with other viewers. Waiting for a place…';
  if (connection === 'refused') return error?.message ?? 'Hive refused the connection.';
  return truncated ? 'There are more agents than this page can show.' : null;
}
