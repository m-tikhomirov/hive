import { useWorkspace } from '@/live/hooks';
import { needingYou, type Agent } from '@/live/workspace';
import { plural } from '@shared/lib/words';
import { Button } from '@shared/ui/Button';
import type { ReactNode } from 'react';
import type { Cell, Places } from './comb';
import { Honeycomb } from './Honeycomb';
import styles from './HiveView.module.css';

/** An empty cell, and the machine whose agents are closest to it. */
export interface Spot {
  cell: Cell;
  machine: string;
}

interface Props {
  selected: string | null;
  places: Places;
  onFind: () => void;
  onNew: (spot?: Spot) => void;
  children?: ReactNode;
}

export function HiveView({ selected, places, onFind, onNew, children }: Props) {
  const { agents, machines, known } = useWorkspace();
  return (
    <>
      <section className={styles.field} aria-label="Agents by machine">
        <header className={styles.top}>
          <div>
            <h1>{known ? headline(agents) : 'Looking for agents'}</h1>
            <p>{known && summary(agents)}</p>
          </div>
          <Button className={styles.find} onClick={onFind} aria-keyshortcuts="Meta+K Control+K">
            Find an agent <kbd>{shortcut()}</kbd>
          </Button>
          <Button primary className={styles.new} onClick={() => onNew()}>
            New agent
          </Button>
        </header>
        {known && (
          <Honeycomb
            agents={agents}
            machines={machines}
            selected={selected}
            places={places}
            onPick={onNew}
          />
        )}
      </section>
      {children}
    </>
  );
}

function headline(agents: Agent[]): string {
  if (agents.length === 0) return 'No agents yet';
  const working = agents.filter(({ status }) => status === 'working').length;
  return working === 0 ? 'Nobody is working' : `${plural(working, 'agent')} working`;
}

function summary(agents: Agent[]): string {
  if (agents.length === 0) return 'Pick an empty cell to start the first one.';
  const waiting = needingYou(agents).length;
  const need = waiting === 1 ? '1 needs you.' : `${waiting} need you.`;
  return `${waiting === 0 ? 'Nobody needs you.' : need} Pick an empty cell to add one.`;
}

const shortcut = () => (navigator.userAgent.includes('Mac') ? '⌘K' : 'Ctrl K');
