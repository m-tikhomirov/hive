import type { DeliveryMode } from '@/api/commands';
import { useMessage } from '@/live/use-message';
import type { Agent } from '@/live/workspace';
import { Button } from '@shared/ui/Button';
import { ErrorLine } from '@shared/ui/Page';
import { useState, type KeyboardEvent } from 'react';
import styles from './Composer.module.css';

interface Props {
  agentId: string;
  agent: Agent | null;
  /** Whether a running turn can take in another message. */
  steerable: boolean;
}

export function Composer({ agentId, agent, steerable }: Props) {
  const { text, sending, error, write, send } = useMessage(agentId);
  const working = agent?.status === 'working';
  const { modes, mode, choose } = useMode(working, steerable);

  if (agent?.ended) {
    return <p className={styles.closed}>This agent has ended and takes no more messages.</p>;
  }
  const delay = agent && delayOf(agent);
  const submit = () => send(mode);
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key !== 'Enter' || event.shiftKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    submit();
  };
  const label = `Message ${agent?.label ?? 'this agent'}`;
  return (
    <form
      className={styles.composer}
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <ErrorLine error={error} />
      <div className={styles.box}>
        <textarea
          rows={1}
          aria-label={label}
          placeholder={label}
          value={text}
          onChange={(event) => write(event.target.value)}
          onKeyDown={onKeyDown}
        />
        <div className={styles.row}>
          {working && <When modes={modes} chosen={mode} onChange={choose} />}
          {delay && <span>{delay}</span>}
          <Button primary type="submit" disabled={sending || text.trim() === ''}>
            {sending ? 'Sending…' : 'Send'}
          </Button>
        </div>
      </div>
    </form>
  );
}

/** How to deliver a message to an agent that is working. */
function useMode(working: boolean, steerable: boolean) {
  const [chosen, choose] = useState<DeliveryMode>('next-turn');
  const modes: DeliveryMode[] = ['next-turn', steerable ? 'steer' : 'redirect'];
  // An agent that stops taking messages in between is not interrupted instead.
  const mode: DeliveryMode = working && modes.includes(chosen) ? chosen : 'next-turn';
  return { modes, mode, choose };
}

/** Why an agent reads a message only later. */
function delayOf({ status, machine }: Agent): string | null {
  if (status === 'offline') return `${machine} is offline. It gets your message once it is back.`;
  if (status !== 'failed') return null;
  return 'It stopped because of a problem. It reads messages once you resume it.';
}

const WORDS: Record<DeliveryMode, string> = {
  'next-turn': 'After this turn',
  steer: 'Right away',
  redirect: 'Interrupt now',
};

interface WhenProps {
  modes: DeliveryMode[];
  chosen: DeliveryMode;
  onChange: (mode: DeliveryMode) => void;
}

function When({ modes, chosen, onChange }: WhenProps) {
  return (
    <div className={styles.when} role="group" aria-label="When to deliver">
      {modes.map((mode) => (
        <button
          key={mode}
          type="button"
          aria-pressed={mode === chosen}
          onClick={() => onChange(mode)}
        >
          {WORDS[mode]}
        </button>
      ))}
    </div>
  );
}
