import { describe } from '@shared/api/errors';
import { useCommand } from '@/live/use-command';
import type { Agent } from '@/live/workspace';
import { ActionDialog } from '@shared/ui/Dialog';
import { TextField } from '@shared/ui/Field';
import { Menu } from '@shared/ui/Menu';
import { useState } from 'react';

type Change = 'stop' | 'resume' | 'terminate';
type Item = 'rename' | Change;
const ITEMS: Item[] = ['rename', 'stop', 'resume', 'terminate'];

interface MenuProps {
  agent: Agent;
  /** Whether somebody stopped it, or null when that is not known. */
  paused: boolean | null;
}

/** What can be done to an agent besides talking to it. */
export function AgentMenu({ agent, paused }: MenuProps) {
  const [picked, setPicked] = useState<Item | null>(null);
  const away = agent.ended || agent.status === 'offline';
  const items = itemsFor(agent, paused);
  // It may also happen from elsewhere while the dialog is open.
  if (picked && (away || !items.includes(picked))) setPicked(null);
  if (away) return null;

  const close = () => setPicked(null);
  return (
    <>
      <Menu
        label={`More for ${agent.label}`}
        items={items.map((item) => ({
          label: item === 'rename' ? 'Rename' : WORDS[item].action,
          onPick: () => setPicked(item),
        }))}
      />
      {picked === 'rename' && <Rename agent={agent} onClose={close} />}
      {picked && picked !== 'rename' && <Confirm agent={agent} change={picked} onClose={close} />}
    </>
  );
}

function itemsFor({ status, resting, remote }: Agent, paused: boolean | null): Item[] {
  const failed = status === 'failed';
  const offered: Record<Item, boolean> = {
    // Only its own machine can rename an agent.
    rename: !remote,
    stop: !failed && !paused,
    resume: failed || (paused ?? resting),
    terminate: true,
  };
  return ITEMS.filter((item) => offered[item]);
}

interface PartProps {
  agent: Agent;
  onClose: () => void;
}

function Rename({ agent, onClose }: PartProps) {
  const { run, running, error } = useCommand();
  const [name, setName] = useState(agent.name ?? '');
  const save = () => run({ op: 'set_name', target: agent.id, name: name.trim() }, onClose);
  return (
    <ActionDialog
      title={`Rename ${agent.label}`}
      action="Rename"
      disabled={running || name.trim() === ''}
      onAction={save}
      onClose={onClose}
    >
      <TextField
        label="Name"
        value={name}
        autoComplete="off"
        error={error ? describe(error) : undefined}
        onChange={(event) => setName(event.target.value)}
      />
    </ActionDialog>
  );
}

const WORDS: Record<Change, { action: string; verb: string; text: string }> = {
  stop: {
    action: 'Stop',
    verb: 'Stop',
    text: 'Its current turn ends. It keeps its conversation until you resume it.',
  },
  resume: {
    action: 'Resume',
    verb: 'Resume',
    text: 'It continues its conversation where it stopped.',
  },
  terminate: {
    action: 'End agent',
    verb: 'End',
    text: "It stops for good and can't be started again. You can still read the conversation.",
  },
};

function Confirm({ agent, change, onClose }: PartProps & { change: Change }) {
  const { run, running, error } = useCommand();
  const { action, verb, text } = WORDS[change];
  return (
    <ActionDialog
      title={`${verb} ${agent.label}?`}
      action={action}
      dangerous={change === 'terminate'}
      disabled={running}
      problem={error && describe(error)}
      onAction={() => run({ op: change, target: agent.id }, onClose)}
      onClose={onClose}
    >
      <p>{text}</p>
    </ActionDialog>
  );
}
