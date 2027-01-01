import { useNow, useWorkspace } from '@/live/hooks';
import {
  agentsOn,
  THIS_COMPUTER,
  type Agent,
  type Machine,
  type Workspace,
} from '@/live/workspace';
import { at } from '@shared/lib/time';
import { classes, listed, spaced } from '@shared/lib/words';
import { useLink } from '@/ui/link';
import { StatusMark } from '@/ui/Mark';
import { Page } from '@shared/ui/Page';
import styles from './MachinesView.module.css';

export function MachinesView() {
  const workspace = useWorkspace();
  const now = useNow();
  return (
    <Page title="Machines" summary={summary(workspace)}>
      <div className={styles.list}>
        {workspace.machines.map((machine) => (
          <MachineCard
            key={machine.name}
            machine={machine}
            agents={agentsOn(workspace.agents, machine.name)}
            now={now}
          />
        ))}
      </div>
    </Page>
  );
}

function summary({ machines, known }: Workspace): string {
  if (!known) return 'Looking for machines.';
  if (machines.length === 1) return 'Hive runs on this computer. Others can join it.';
  const online = machines.filter((machine) => machine.online).length;
  const offline = machines.length - online;
  const counts =
    offline === 0 ? `All ${online} connected.` : `${online} connected, ${offline} offline.`;
  return `${counts} Each agent stays on its own machine.`;
}

interface CardProps {
  machine: Machine;
  agents: Agent[];
  now: number;
}

function MachineCard({ machine, agents, now }: CardProps) {
  const link = useLink();
  const { name, online, local, observedAt, projects, combs } = machine;
  const seen = observedAt === null ? 'Offline' : `Offline, last seen ${at(observedAt, now)}`;
  const here = name === THIS_COMPUTER ? 'Connected' : 'This computer';
  return (
    <article className={classes(styles.machine, !online && styles.offline)}>
      <h2>
        {name}
        <small>{local ? here : online ? 'Connected' : seen}</small>
      </h2>
      {agents.length === 0 ? (
        <p>No agents right now.</p>
      ) : (
        <ul aria-label={`Agents on ${name}`}>
          {agents.map((agent) => (
            <li key={agent.id}>
              <a {...link({ view: 'hive', agent: agent.id })}>
                <StatusMark status={agent.status} size={18} />
                {agent.label}
              </a>
            </li>
          ))}
        </ul>
      )}
      <dl>
        {projects?.map((project) => (
          <Fact key={project.name} term={project.name}>
            {project.roles.length > 0 ? listed(project.roles.map(spaced)) : 'Any role'}
          </Fact>
        ))}
        {combs.length > 0 && <Fact term="Comb">{listed(combs)}</Fact>}
      </dl>
    </article>
  );
}

function Fact({ term, children }: { term: string; children: string }) {
  return (
    <div>
      <dt>{term}</dt>
      <dd>{children}</dd>
    </div>
  );
}
