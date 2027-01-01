/**
 * Hive remembers each action by its ID and never does it twice. These are the
 * actions whose answer got lost: trying the same thing again, also after looking
 * elsewhere, repeats the same request.
 */
import type { Command } from '@/api/commands';

export interface Attempt {
  id: string;
  command: Command;
  /** What was sent with this ID before, if that differs in how it is delivered. */
  earlier: Command[];
}

export interface Attempts {
  /** How to send a command: with the same ID again if its answer got lost. */
  start: (command: Command) => Attempt;
  /** It is known what became of it, so the same again is a new action from here on. */
  settle: (id: string) => void;
  /** The person starts over with what to say to this agent. */
  abandon: (agent: string) => void;
}

/**
 * Time changes nothing about an action whose answer got lost: whoever asks for it again,
 * perhaps after signing in the next day, still does not know whether it has happened.
 */
export function createAttempts(newId: () => string): Attempts {
  const open = new Map<string, Attempt>();
  const abandon = (agent: string) => {
    for (const { id, command } of [...open.values()])
      if (command.op === 'send' && command.target === agent) open.delete(id);
  };
  return {
    start(command) {
      const fresh = { id: newId(), command, earlier: [] };
      // Anything else can be repeated on purpose, or cannot do harm twice.
      if (command.op !== 'send' && command.op !== 'spawn') return fresh;
      const known = [...open.values()].find((one) => same(one.command, command));
      // Other words to the same agent take the place of what was not delivered.
      if (!known && command.op === 'send') abandon(command.target);
      const attempt = known
        ? { ...known, command, earlier: others(command, [known.command, ...known.earlier]) }
        : fresh;
      open.set(attempt.id, attempt);
      return attempt;
    },
    settle: (id) => void open.delete(id),
    abandon,
  };
}

/** How a message is delivered is not part of what it says. */
const same = (a: Command, b: Command): boolean => content(a) === content(b);
const content = (command: Command): string => JSON.stringify({ ...command, mode: null });

const others = (command: Command, sent: Command[]): Command[] =>
  sent.filter((one) => modeOf(one) !== modeOf(command));
const modeOf = (command: Command) => ('mode' in command ? command.mode : null);
