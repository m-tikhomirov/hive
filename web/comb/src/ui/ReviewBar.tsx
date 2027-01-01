import type { Page } from '@comb/api/schema';
import { isProposal } from '@comb/lib/sections';
import { useCommand } from '@comb/live/use-command';
import { outdated } from '@shared/api/errors';
import { Button } from '@shared/ui/Button';
import { ErrorLine } from '@shared/ui/Page';
import { useState } from 'react';
import { sameWords } from './same-words';
import styles from './ReviewBar.module.css';

interface Props {
  page: Page;
  /** With what happened, in the words for a person. */
  onDone?: (outcome: string) => void;
}

type Decision = 'accept' | 'reject';
/** Comb keeps a reason with every decision. */
const SILENT: Record<Decision, string> = {
  accept: 'Accepted without a comment.',
  reject: 'Rejected without a comment.',
};

/** What a page waits for, always in reach below it. */
export function ReviewBar({ page, onDone }: Props) {
  const { run, running, error, reset } = useCommand();
  const [reason, setReason] = useState('');
  /** What the person has had on the screen, which is all that a review can be about. */
  const [read, setRead] = useState(page);
  const { slug, hash, title, reviewed, waits } = page;
  const proposal = isProposal(slug);
  if (proposal ? !waits : reviewed) return null;

  const decide = (choice: Decision) =>
    run(
      { op: 'decide', slug, hash, decision: choice, reason: reason.trim() || SILENT[choice] },
      () => onDone?.(`${choice === 'accept' ? 'Accepted' : 'Rejected'}: ${title}`),
    );
  if (!sameWords(read, page) && !running) {
    const proceed = () => {
      reset();
      setRead(page);
    };
    return (
      <div className={styles.bar} role="group" aria-label="Your review">
        <p role="alert">This changed while you were reading. Now it shows the current text.</p>
        <Button onClick={proceed}>I have read it</Button>
      </div>
    );
  }
  return (
    <div className={styles.bar} role="group" aria-label="Your review">
      {outdated(error) && !running ? (
        <p role="alert">
          This page was saved again meanwhile, but its text is the same. Try again.
        </p>
      ) : (
        <ErrorLine error={error} />
      )}
      {proposal ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            decide('accept');
          }}
        >
          <input
            aria-label="Reason"
            placeholder="Reason, if you like"
            autoComplete="off"
            value={reason}
            onChange={(event) => setReason(event.target.value)}
          />
          <Button disabled={running} onClick={() => decide('reject')}>
            Reject
          </Button>
          <Button primary type="submit" disabled={running}>
            Accept
          </Button>
        </form>
      ) : (
        <Button
          primary
          disabled={running}
          onClick={() => run({ op: 'review', slug, hash }, () => onDone?.(`Reviewed: ${title}`))}
        >
          Mark as reviewed
        </Button>
      )}
    </div>
  );
}
