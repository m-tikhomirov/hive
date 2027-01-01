import type { Agent } from '@/live/workspace';

const LIMIT = 50;

/** Agents whose name, role or machine contains every typed word. */
export function search(agents: Agent[], query: string): Agent[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const rank = ({ label }: Agent) => (label.toLowerCase().startsWith(words[0] ?? '') ? 0 : 1);
  return agents
    .filter(({ label, role, machine }) => {
      const text = `${label} ${role ?? ''} ${machine}`.toLowerCase();
      return words.every((word) => text.includes(word));
    })
    .toSorted((a, b) => rank(a) - rank(b))
    .slice(0, LIMIT);
}
