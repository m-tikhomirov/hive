import { jsonLines } from '@shared/lib/json';
import { classes } from '@shared/lib/words';
import { useAgent } from '@/live/hooks';
import {
  shownText,
  type Entry,
  type MessageEntry,
  type QuestionEntry,
  type ToolEntry,
} from '@/live/entries';
import { at } from '@shared/lib/time';
import { Icon } from '@shared/ui/Icon';
import { Json } from '@shared/ui/Json';
import { useLink } from '@/ui/link';
import { Markdown } from '@shared/ui/Markdown';
import { Avatar, You } from '@/ui/Mark';
import { memo } from 'react';
import styles from './EntryView.module.css';

interface Props {
  entry: Entry;
  now: number;
  /** A message that the agent reads after its current turn. */
  waiting: boolean;
}

export const EntryView = memo(function EntryView({ entry, now, waiting }: Props) {
  switch (entry.kind) {
    case 'message':
      return <Message entry={entry} now={now} waiting={waiting} />;
    case 'text':
      return (
        <div className={classes(styles.said, entry.seq === null && styles.typing)}>
          <Markdown text={shownText(entry)} />
        </div>
      );
    case 'thinking':
      return <p className={styles.thinking}>{entry.text}</p>;
    case 'tool':
      return <ToolLine entry={entry} />;
    case 'question':
      return <Asked entry={entry} />;
    case 'notice':
      return (
        <p className={entry.tone === 'problem' ? styles.problem : styles.notice}>{entry.text}</p>
      );
  }
});

function Message({ entry, now, waiting }: Props & { entry: MessageEntry }) {
  const link = useLink();
  const { from } = entry;
  const human = from === 'human';
  const sender = useAgent(from);
  const label = sender?.label ?? nameOf(from);
  return (
    <article className={classes(styles.message, human && styles.yours)}>
      {human || isElsewhere(from) ? (
        <You size={28} />
      ) : (
        <Avatar agent={{ id: from, label }} size={28} />
      )}
      <p className={styles.from}>
        {sender ? <a {...link({ view: 'chats', agent: from })}>{label}</a> : <b>{label}</b>}{' '}
        <time dateTime={new Date(entry.at * 1000).toISOString()}>{at(entry.at, now)}</time>
        {waiting && ', waits for this turn to end'}
      </p>
      <div className={styles.body}>
        <Markdown text={entry.body} />
      </div>
    </article>
  );
}

/** A person who wrote from another machine. */
const isElsewhere = (from: string) => from.startsWith('external:');

/** A sender that is no agent of this page. */
function nameOf(from: string): string {
  if (from === 'human') return 'You';
  if (from === 'hive' || from === 'system') return 'Hive';
  return isElsewhere(from) ? 'Someone on another machine' : 'Another agent';
}

function ToolLine({ entry }: { entry: ToolEntry }) {
  const { running, failed, doing, subject, exitCode, output } = entry;
  const line = (
    <>
      <span className={failed ? styles.failed : undefined}>
        {running ? (
          <i className={styles.spinner} />
        ) : (
          <Icon name={failed ? 'close' : 'check'} size={17} />
        )}
      </span>
      <span className={styles.what}>
        {running ? doing.running : doing.done}
        {subject && <code>{subject}</code>}
      </span>
      {failed && <em>{exitCode === null ? 'failed' : `exit ${exitCode}`}</em>}
    </>
  );
  if (!output) return <div className={styles.tool}>{line}</div>;
  const json = jsonLines(output, { alone: true });
  return (
    <details className={styles.toolWithOutput}>
      <summary className={styles.tool}>{line}</summary>
      <pre tabIndex={0}>{json ? <Json lines={json} /> : output}</pre>
    </details>
  );
}

const ACTIONS: Record<string, string> = {
  accept: 'You accepted',
  decline: 'You declined',
  cancel: 'You dismissed it',
};

function Asked({ entry }: { entry: QuestionEntry }) {
  const { title, action } = entry;
  // One of them can be a choice without a text.
  const answers = entry.answers.filter(Boolean);
  const question = title ? `Asked: ${title}` : 'Asked a question.';
  if (action === null) return <p className={styles.notice}>{question}</p>;
  const closed = ACTIONS[action] ?? 'The question was closed';
  const answer = answers.length > 0 ? `You answered: ${answers.join(', ')}` : closed;
  return (
    <p className={styles.notice}>
      {question} {answer}
    </p>
  );
}
