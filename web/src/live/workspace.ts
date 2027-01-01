/** Every agent and machine, as the newest agent tree describes them. */
import type { AgentRow, DaemonConnection, Failure, Frame, NodeRow, TreeReply } from '@/api/schema';

export type Status =
  'needs' | 'working' | 'quota' | 'idle' | 'done' | 'failed' | 'cancelled' | 'offline';

export interface Agent {
  id: string;
  name: string | null;
  /** Its name, or its role and part of its ID. */
  label: string;
  role: string | null;
  parentId: string | null;
  machine: string;
  status: Status;
  /** For good: it takes no more messages. */
  ended: boolean;
  /** Not running at all. Hive does that too, for example when it starts. */
  resting: boolean;
  /** On another machine, whose Hive decides what can be done from here. */
  remote: boolean;
  model: string | null;
  sandbox: string | null;
  login: string | null;
  approvalId: string | null;
  /** Messages accepted for later turns. */
  queued: number;
  oneShot: boolean;
}

export interface Project {
  name: string;
  roles: string[];
}

export interface Machine {
  name: string;
  local: boolean;
  online: boolean;
  /** When an offline machine was last seen. */
  observedAt: number | null;
  /** Null until the machine has described itself. */
  projects: Project[] | null;
  combs: string[];
}

export interface Workspace {
  connection: DaemonConnection;
  error: Failure | null;
  /** False until the first tree arrives. */
  known: boolean;
  /** The daemon listed only some agents. */
  truncated: boolean;
  /** Parents come before their children. */
  agents: Agent[];
  machines: Machine[];
}

/** The only machine's name when Hive runs on a single computer. */
export const THIS_COMPUTER = 'This computer';
/** Agents that ended while the page was open, kept so their result can be read. */
const ENDED_KEPT = 50;

export const emptyWorkspace: Workspace = {
  connection: 'connecting',
  error: null,
  known: false,
  truncated: false,
  agents: [],
  machines: [],
};

export function statusOf(row: AgentRow): Status {
  const ended = row.ended_at !== null;
  if (!ended && row.online === false) return 'offline';
  if (!ended && row.approval_id) return 'needs';
  if (ended || row.state === 'failed') return outcome(row);
  if (row.waiting_reason === 'quota') return 'quota';
  return ['running', 'starting', 'stopping'].includes(row.state ?? '') ? 'working' : 'idle';
}

function outcome(row: AgentRow): Status {
  if (row.task_outcome === 'completed') return 'done';
  return row.state === 'failed' ? 'failed' : 'cancelled';
}

export function labelOf(row: Pick<AgentRow, 'id' | 'name' | 'role'>): string {
  // A remote ID starts with its network, so its end is what tells agents apart.
  const short = row.id.startsWith('dh1.') ? row.id.slice(-8) : row.id.slice(0, 8);
  return row.name ?? `${row.role ?? 'agent'} ${short}`;
}

export function agentOf(row: AgentRow, localMachine: string): Agent {
  return {
    id: row.id,
    name: row.name,
    label: labelOf(row),
    role: row.role,
    parentId: row.parent_id,
    machine: row.node ?? localMachine,
    status: statusOf(row),
    ended: row.ended_at !== null,
    resting: row.state === 'stopped',
    remote: row.remote,
    model: row.model,
    sandbox: row.sandbox,
    login: row.auth,
    approvalId: row.approval_id,
    queued: row.queued,
    oneShot: row.one_shot,
  };
}

function machineOf(node: NodeRow): Machine {
  const projects = Object.entries(node.projects ?? {}).map(([name, { roles }]) => ({
    name,
    roles: roles ?? [],
  }));
  const online = node.local || node.online;
  return {
    name: node.alias,
    local: node.local,
    online,
    observedAt: online ? null : node.observed_at,
    projects: node.projects ? projects : null,
    combs: (node.combs ?? []).flatMap(({ name }) => name ?? []),
  };
}

function machinesOf(tree: TreeReply): Machine[] {
  const machines = (tree.nodes ?? []).map(machineOf);
  const order = (machine: Machine) => (machine.local ? 0 : machine.online ? 1 : 2);
  if (machines.length > 0) {
    return machines.toSorted((a, b) => order(a) - order(b) || a.name.localeCompare(b.name));
  }
  const alone = { observedAt: null, projects: null, combs: [] };
  return [{ name: THIS_COMPUTER, local: true, online: true, ...alone }];
}

export function applyWorkspace(
  previous: Workspace,
  frame: Extract<Frame, { type: 'workspace' }>,
): Workspace {
  const { connection, error, tree } = frame;
  if (!tree) return { ...previous, connection, error };
  const machines = machinesOf(tree);
  const local = machines.find((machine) => machine.local)?.name ?? THIS_COMPUTER;
  const listed = tree.agents.map((row) => agentOf(row, local));
  const { truncated } = tree;
  const left = truncated ? [] : leftSince(previous.agents, listed, machines);
  const agents = familyOrder([...listed, ...left]);
  return { connection, error, known: true, truncated, agents, machines };
}

/**
 * Agents leave the tree once they have ended, and the tree does not say how.
 * Those of a machine that is away may still be working there.
 */
function leftSince(before: Agent[], listed: Agent[], machines: Machine[]): Agent[] {
  const ids = new Set(listed.map(({ id }) => id));
  const online = new Map(machines.map((machine) => [machine.name, machine.online]));
  return before
    .filter(({ id, machine }) => !ids.has(id) && online.has(machine))
    .map((agent): Agent => {
      if (agent.ended) return agent;
      const ended = online.get(agent.machine) ?? false;
      return { ...agent, ended, status: ended ? 'cancelled' : 'offline', approvalId: null };
    })
    .slice(-ENDED_KEPT);
}

/** An agent's own conversation is the only place that says how it ended. */
export function withOutcome(workspace: Workspace, agent: Agent | null): Workspace {
  if (!agent?.ended) return workspace;
  const { id, status, ended } = agent;
  const agents = workspace.agents.map((other) =>
    other.id === id ? { ...other, status, ended, approvalId: null } : other,
  );
  return { ...workspace, agents };
}

/** Each agent directly after its parent, in the order the daemon lists them. */
export function familyOrder(agents: Agent[]): Agent[] {
  const ids = new Set(agents.map(({ id }) => id));
  const children = Map.groupBy(agents, ({ parentId }) =>
    parentId !== null && ids.has(parentId) ? parentId : null,
  );
  const ordered = new Set<Agent>();
  const visit = (agent: Agent) => {
    if (ordered.has(agent)) return;
    ordered.add(agent);
    children.get(agent.id)?.forEach(visit);
  };
  children.get(null)?.forEach(visit);
  // A damaged parent loop has no first member; its agents still show.
  agents.forEach(visit);
  return [...ordered];
}

const indexes = new WeakMap<Agent[], Map<string, Agent>>();

/** The agents by ID. Lists never change, so each is indexed once. */
export function byId(agents: Agent[]): Map<string, Agent> {
  const index = indexes.get(agents) ?? new Map(agents.map((agent) => [agent.id, agent]));
  indexes.set(agents, index);
  return index;
}

/** The agents that have stopped for a person. */
export const needingYou = (agents: Agent[]): Agent[] =>
  agents.filter(({ status }) => status === 'needs');

export const agentsOn = (agents: Agent[], machineName: string): Agent[] =>
  agents.filter(({ machine }) => machine === machineName);

/** How many of its ancestors are shown above an agent. */
export function depths(agents: Agent[]): Map<string, number> {
  const depth = new Map<string, number>();
  for (const { id, parentId } of agents) {
    depth.set(id, parentId === null ? 0 : (depth.get(parentId) ?? -1) + 1);
  }
  return depth;
}
