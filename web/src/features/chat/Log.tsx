import type { Conversation } from '@/live/conversation';
import type { Entry, Transcript } from '@/live/entries';
import { useNow } from '@/live/hooks';
import { useServices } from '@/live/services';
import { duration } from '@shared/lib/time';
import { Button } from '@shared/ui/Button';
import { ErrorLine } from '@shared/ui/Page';
import { Question } from '@/ui/question/Question';
import { useMutation } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import { EntryView } from './EntryView';
import styles from './Log.module.css';
import { useStickToEnd } from './stick-to-end';

interface Props {
  conversation: Conversation;
  /** What to call the agent. */
  label: string;
  working: boolean;
}

export function Log({ conversation, label, working }: Props) {
  const { transcript, approval, details } = conversation;
  const { finished, live } = transcript;
  const now = useNow();
  const log = useStickToEnd((finished[0] ?? live[0])?.key);
  const open = approval?.id;
  const queued = working ? (details?.queued ?? 0) : 0;
  // While words stream in, only what follows is rendered again.
  const settled = useMemo(() => {
    const waiting = waitingIn(finished, queued);
    return finished.map((entry) => row(entry, { now, open, waiting: waiting.has(entry) }));
  }, [finished, now, queued, open]);
  return (
    <div
      ref={log}
      className={styles.log}
      role="log"
      aria-label="Messages"
      aria-live="off"
      tabIndex={0}
    >
      <Earlier conversation={conversation} />
      {[...settled, ...live.map((entry) => row(entry, { now, open, waiting: false }))]}
      {working && <Working since={transcript.turnStartedAt} now={now} />}
      {approval && (
        <div className={styles.question}>
          <Question key={approval.id} approval={approval} />
        </div>
      )}
      <News transcript={transcript} label={label} />
    </div>
  );
}

/** The messages that the agent reads after its current turn. It takes the oldest first. */
function waitingIn(finished: Entry[], queued: number): Set<Entry> {
  const unseen = finished.filter((entry) => entry.kind === 'message' && !entry.seen);
  return new Set(unseen.slice(Math.max(0, unseen.length - queued)));
}

interface Moment {
  now: number;
  /** The question that the form at the end is about. */
  open: string | undefined;
  waiting: boolean;
}

function row(entry: Entry, { now, open, waiting }: Moment) {
  if (entry.kind === 'question' && entry.approvalId === open) return null;
  return <EntryView key={entry.key} entry={entry} now={now} waiting={waiting} />;
}

function Earlier({ conversation }: { conversation: Conversation }) {
  const { api, live } = useServices();
  const { agent, transcript } = conversation;
  const { older, expired } = transcript;
  const { mutate, isPending, error } = useMutation({
    mutationFn: (before: number) => api.history(agent, before),
    onSuccess: (page, before) => live.addHistory(agent, page, before),
  });
  if (older === null) {
    return expired && <p className={styles.edge}>Earlier messages were removed from storage.</p>;
  }
  return (
    <div className={styles.edge}>
      <Button disabled={isPending} onClick={() => mutate(older)}>
        {isPending ? 'Loading…' : 'Show earlier messages'}
      </Button>
      <ErrorLine error={error} />
    </div>
  );
}

function Working({ since, now }: { since: number | null; now: number }) {
  return (
    <p className={styles.working}>
      <i aria-hidden />
      {since === null ? 'Working' : `Working for ${duration(Math.max(0, now - since))}`}
    </p>
  );
}

/**
 * Tells people who listen to the page what has just finished. Reading out the
 * log itself would repeat every word while it streams.
 */
function News({ transcript, label }: { transcript: Transcript; label: string }) {
  const [start] = useState(transcript.seq);
  const newest = transcript.finished.findLast(
    (entry) => (entry.seq ?? 0) > start && announcement(entry, label) !== null,
  );
  return (
    <p role="status" className={styles.news}>
      {newest && <span key={newest.key}>{announcement(newest, label)}</span>}
    </p>
  );
}

function announcement(entry: Entry, label: string): string | null {
  switch (entry.kind) {
    case 'text':
      return `New message from ${label}`;
    case 'question':
      return entry.action === null ? `${label} is asking: ${entry.title ?? 'a question'}` : null;
    case 'notice':
      return entry.tone === 'problem' ? entry.text : null;
    default:
      return null;
  }
}
