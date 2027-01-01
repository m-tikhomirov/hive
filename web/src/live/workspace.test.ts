import { agentRow, frame, type AgentRow, type Frame } from '@/api/schema';
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import {
  agentOf,
  applyWorkspace,
  depths,
  emptyWorkspace,
  familyOrder,
  labelOf,
  statusOf,
  THIS_COMPUTER,
  type Workspace,
} from './workspace';

const row = (values: Partial<AgentRow>): AgentRow => agentRow.parse({ id: 'a', ...values });
const tree = (agents: Partial<AgentRow>[], extra = {}) =>
  frame.parse({
    type: 'workspace',
    connection: 'live',
    error: null,
    tree: { agents, ...extra },
  }) as Extract<Frame, { type: 'workspace' }>;

describe('status', () => {
  it.each([
    [{ state: 'running' }, 'working'],
    [{ state: 'starting' }, 'working'],
    [{ state: 'idle' }, 'idle'],
    [{ state: 'stopped' }, 'idle'],
    [{ state: 'idle', approval_id: 'q' }, 'needs'],
    [{ state: 'idle', waiting_reason: 'quota' }, 'quota'],
    [{ state: 'running', online: false, approval_id: 'q' }, 'offline'],
    [{ state: 'failed' }, 'failed'],
    [{ state: 'stopped', ended_at: 5 }, 'cancelled'],
    [{ state: 'stopped', ended_at: 5, task_outcome: 'completed' }, 'done'],
    [{ state: 'stopped', ended_at: 5, approval_id: 'q', online: false }, 'cancelled'],
  ])('of %o is %s', (values, expected) => {
    expect(statusOf(row(values))).toBe(expected);
  });
});

describe('labels', () => {
  it('prefer the name, then tell nameless agents apart', () => {
    expect(labelOf({ id: '12345678-9', name: 'Wren', role: 'lead' })).toBe('Wren');
    expect(labelOf({ id: '12345678-9', name: null, role: 'lead' })).toBe('lead 12345678');
    expect(labelOf({ id: 'dh1.samenet.0042', name: null, role: null })).toBe('agent net.0042');
  });
});

describe('the workspace', () => {
  it('puts everything on this computer without a mesh', () => {
    const { machines, agents } = applyWorkspace(emptyWorkspace, tree([{ id: 'a' }]));
    expect(machines).toMatchObject([{ name: THIS_COMPUTER, local: true, online: true }]);
    expect(agents[0]?.machine).toBe(THIS_COMPUTER);
  });

  it('lists this machine first and offline ones last', () => {
    const nodes = [
      { alias: 'zed', online: false, observed_at: 5 },
      { alias: 'bee', online: true, projects: { api: { roles: ['lead'] } } },
      { alias: 'mac', local: true },
    ];
    const { machines, agents } = applyWorkspace(emptyWorkspace, tree([{ id: 'a' }], { nodes }));
    expect(machines.map(({ name }) => name)).toEqual(['mac', 'bee', 'zed']);
    expect(machines[1]?.projects).toEqual([{ name: 'api', roles: ['lead'] }]);
    expect(agents[0]?.machine).toBe('mac');
  });

  it('keeps agents that left the tree as ended, without guessing how', () => {
    const before = applyWorkspace(
      emptyWorkspace,
      tree([{ id: 'a', approval_id: 'q' }, { id: 'b' }]),
    );
    const after = applyWorkspace(before, tree([{ id: 'b' }]));
    expect(after.agents.map(({ id, status }) => [id, status])).toEqual([
      ['b', 'idle'],
      ['a', 'cancelled'],
    ]);
    // A list cut short says nothing about the agents that are missing from it.
    expect(applyWorkspace(before, tree([{ id: 'b' }], { truncated: true })).agents).toHaveLength(1);
  });

  it('does not call agents ended because their machine is away', () => {
    const seen = (studio: object[], agents: Partial<AgentRow>[]) =>
      tree(agents, { nodes: [{ alias: 'mac', local: true }, ...studio] });
    const online = { alias: 'studio', online: true };
    const before = applyWorkspace(emptyWorkspace, seen([online], [{ id: 'a', node: 'studio' }]));
    const statuses = (workspace: Workspace) => workspace.agents.map(({ status }) => status);
    const away = applyWorkspace(before, seen([{ ...online, online: false }], []));
    expect(statuses(away)).toEqual(['offline']);
    expect(statuses(applyWorkspace(away, seen([online], [])))).toEqual(['cancelled']);
    expect(statuses(applyWorkspace(away, seen([], [])))).toEqual([]);
  });

  it('keeps what it knew while the daemon is away', () => {
    const before = applyWorkspace(emptyWorkspace, tree([{ id: 'a' }]));
    const lost = { type: 'workspace', connection: 'lost', tree: null, error: null } as const;
    expect(applyWorkspace(before, lost)).toMatchObject({ connection: 'lost', known: true });
    expect(applyWorkspace(before, lost).agents).toHaveLength(1);
  });
});

describe('family order', () => {
  const parent = fc.option(fc.nat(12));
  const families = fc
    .array(parent, { maxLength: 12 })
    .map((parents) =>
      parents.map((of, index) =>
        agentOf(row({ id: String(index), parent_id: of === null ? null : String(of) }), 'mac'),
      ),
    );

  it('keeps every agent exactly once, whatever the parents say', async () => {
    await fc.assert(
      fc.property(families, (agents) => {
        expect(new Set(familyOrder(agents))).toEqual(new Set(agents));
        expect(familyOrder(agents)).toHaveLength(agents.length);
      }),
    );
  });

  it('puts parents first, one level above their children', async () => {
    const acyclic = families.map((agents) =>
      agents.filter(({ id, parentId }) => parentId === null || Number(parentId) < Number(id)),
    );
    await fc.assert(
      fc.property(acyclic, (agents) => {
        const ordered = familyOrder(agents);
        const depth = depths(ordered);
        ordered.forEach(({ id, parentId }, index) => {
          const above = ordered.findIndex((agent) => agent.id === parentId);
          expect(above).toBeLessThan(index);
          if (above >= 0) expect(depth.get(id)).toBe((depth.get(parentId ?? '') ?? 0) + 1);
          else expect(depth.get(id)).toBe(0);
        });
      }),
    );
  });
});
