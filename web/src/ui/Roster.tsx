import { agentIn, type Route } from '@/lib/routes';
import { useRoute, useWorkspace } from '@/live/hooks';
import { agentsOn, depths, type Agent, type Machine, type Status } from '@/live/workspace';
import { useMemo } from 'react';
import { useLink } from './link';
import { STATUS_WORDS, StatusMark } from './Mark';
import styles from './Roster.module.css';

/** States worth a word next to the name; the mark shows the others. */
const NOTABLE: Status[] = ['needs', 'quota', 'failed'];

interface Props {
  /** Where a click leads. */
  view: 'hive' | 'chats';
}

/** Every agent under its machine, and under the agent that started it. */
export function Roster({ view }: Props) {
  const { agents, machines } = useWorkspace();
  const depth = useMemo(() => depths(agents), [agents]);
  return (
    <div className={styles.roster}>
      {machines.map((machine) => (
        <MachineGroup
          key={machine.name}
          machine={machine}
          agents={agentsOn(agents, machine.name)}
          depth={depth}
          view={view}
        />
      ))}
    </div>
  );
}

interface GroupProps extends Props {
  machine: Machine;
  agents: Agent[];
  depth: Map<string, number>;
}

function MachineGroup({ machine, agents, depth, view }: GroupProps) {
  const selected = agentIn(useRoute());
  const link = useLink();
  const to = (agent: string): Route => ({ view, agent });
  return (
    <section aria-label={machine.name}>
      <h2>
        {machine.name}
        {!machine.online && <span>offline</span>}
      </h2>
      {agents.length === 0 && <p>No agents</p>}
      <ul>
        {agents.map((agent) => (
          <li key={agent.id}>
            <a
              {...link(to(agent.id))}
              aria-current={agent.id === selected || undefined}
              style={{ paddingInlineStart: 10 + 18 * Math.min(4, depth.get(agent.id) ?? 0) }}
            >
              <StatusMark status={agent.status} />
              <span className={styles.name}>{agent.label}</span>
              <small className={lookOf(agent.status)}>{STATUS_WORDS[agent.status]}</small>
            </a>
          </li>
        ))}
      </ul>
    </section>
  );
}

function lookOf(status: Status): string | undefined {
  if (status === 'needs') return styles.hot;
  return NOTABLE.includes(status) ? undefined : styles.hidden;
}
