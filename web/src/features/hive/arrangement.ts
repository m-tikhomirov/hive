import { useWorkspace } from '@/live/hooks';
import type { Agent, Machine } from '@/live/workspace';
import { useCallback, useState } from 'react';
import { arrange, type Cell, type Places } from './comb';

export interface Arrangement {
  places: Places;
  /** Put an agent into the cell that a person picked for it. */
  place: (agent: string, cell: Cell) => void;
}

interface Kept {
  agents: Agent[];
  machines: Machine[];
  wishes: Places;
  places: Places;
}
const NOTHING: Kept = { agents: [], machines: [], wishes: new Map(), places: new Map() };

/**
 * Remembers every cell for as long as its component is mounted, so agents stay
 * put while others come and go and while the person looks at other views.
 */
export function useArrangement(): Arrangement {
  const { agents, machines } = useWorkspace();
  const [wishes, setWishes] = useState<Places>(NOTHING.wishes);
  const [kept, setKept] = useState(NOTHING);

  let { places } = kept;
  if (kept.agents !== agents || kept.machines !== machines || kept.wishes !== wishes) {
    const tenants = agents.map(({ id, machine, parentId }) => ({ id, machine, near: parentId }));
    places = arrange(
      machines.map(({ name }) => name),
      tenants,
      kept.places,
      wishes,
    );
    setKept({ agents, machines, wishes, places });
  }
  const place = useCallback((agent: string, cell: Cell) => {
    setWishes((before) => new Map(before).set(agent, cell));
  }, []);
  return { places, place };
}
