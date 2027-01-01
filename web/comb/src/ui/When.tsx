import { useServices } from '@comb/live/services';
import { inFull, when } from '@comb/lib/time';

/** A moment in a few words, and in full for those who point at it. */
export function When({ at }: { at: number | null }) {
  const { now } = useServices();
  if (at === null) return 'at an unknown time';
  return (
    <time dateTime={new Date(at * 1000).toISOString()} title={inFull(at)}>
      {when(at, now())}
    </time>
  );
}
