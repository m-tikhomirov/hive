import type { Agent, Machine } from '@/live/workspace';
import { classes, spaced } from '@shared/lib/words';
import type { LinkProps } from '@shared/page/link';
import { STATUS_WORDS } from '@/ui/Mark';
import { hexagon, RADIUS } from './comb';
import styles from './cells.module.css';

/** What fits across a cell, in smaller type when it is longer than 8 letters. */
const LETTERS = 11;
const sizeOf = (name: string) => Math.min(16, 132 / Math.min(name.length, LETTERS));

const OUTLINE = hexagon(RADIUS);
const BODY = hexagon(RADIUS - 8);
const RUN = hexagon(RADIUS - 13);
const LEVEL = 'M-39.84 8H39.84V23L0 46-39.84 23Z';

interface AgentProps {
  agent: Agent;
  at: string;
  selected: boolean;
  link: LinkProps;
}

export function AgentCell({ agent, at, selected, link }: AgentProps) {
  const name = agent.name ?? spaced(agent.role ?? 'agent');
  return (
    <g transform={at}>
      <a
        {...link}
        className={classes(styles.agent, styles[agent.status])}
        aria-label={`${agent.label}, ${STATUS_WORDS[agent.status]}`}
        aria-current={selected || undefined}
      >
        <path className={styles.outline} d={OUTLINE} />
        <path className={styles.body} d={BODY} />
        {agent.status === 'quota' && <path className={styles.level} d={LEVEL} />}
        {agent.status === 'working' && <path className={styles.run} d={RUN} />}
        <text className={styles.name} y="-1" fontSize={sizeOf(name)}>
          {short(name)}
        </text>{' '}
        <text className={styles.detail} y="18">
          {STATUS_WORDS[agent.status]}
        </text>
      </a>
    </g>
  );
}

export function MachineCell({ machine, at }: { machine: Machine; at: string }) {
  const words = machine.name.split(' ');
  // "This computer" is too long for one line.
  const [name = '', second] = machine.name.length > LETTERS ? words : [machine.name];
  return (
    <g className={styles.machine} transform={at}>
      <title>{machine.name}</title>
      <text className={styles.name} y="-3" fontSize={sizeOf(name)}>
        {short(name)}
      </text>
      <text
        className={second ? styles.name : styles.detail}
        y="16"
        fontSize={second && sizeOf(second)}
      >
        {second ? short(second) : machine.online ? machine.local && 'this computer' : 'offline'}
      </text>
    </g>
  );
}

const short = (name: string) =>
  name.length > LETTERS ? `${name.slice(0, LETTERS - 1).trimEnd()}…` : name;
