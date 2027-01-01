import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import {
  arrange,
  boundsOf,
  cellAt,
  centerOf,
  fitScale,
  keyOf,
  MACHINE,
  neighbors,
  type Cell,
  type Tenant,
} from './comb';

const MACHINES = ['mac', 'studio', 'lab'];
const cell = fc.record({
  column: fc.integer({ min: -20, max: 20 }),
  row: fc.integer({ min: -20, max: 20 }),
});
const tenant: fc.Arbitrary<Tenant> = fc.record({
  id: fc.nat(40).map(String),
  machine: fc.constantFrom(...MACHINES),
  near: fc.option(fc.nat(40).map(String)),
});
const tenants = fc.uniqueArray(tenant, { selector: ({ id }) => id, maxLength: 40 });
const keys = (cells: Iterable<Cell>) => [...cells].map(keyOf);

describe('cells', () => {
  it('are found from any point near their center', async () => {
    const offset = fc.double({ min: -26, max: 26, noNaN: true });
    await fc.assert(
      fc.property(cell, offset, offset, (one, dx, dy) => {
        const { x, y } = centerOf(one);
        expect(keyOf(cellAt({ x: x + dx, y: y + dy }))).toBe(keyOf(one));
      }),
    );
  });

  it('have six neighbors, all equally close', async () => {
    await fc.assert(
      fc.property(cell, (one) => {
        const from = centerOf(one);
        const around = neighbors(one).map(centerOf);
        const away = around.map(({ x, y }) => Math.round(Math.hypot(x - from.x, y - from.y)));
        expect(new Set(away)).toEqual(new Set([94]));
        expect(new Set(keys(neighbors(one))).size).toBe(6);
      }),
    );
  });
});

describe('the arrangement', () => {
  it('gives everyone a cell of their own', async () => {
    await fc.assert(
      fc.property(tenants, (agents) => {
        const places = arrange(MACHINES, agents);
        expect(places.size).toBe(agents.length + MACHINES.length);
        expect(new Set(keys(places.values())).size).toBe(places.size);
      }),
    );
  });

  it('never moves anyone when others come and go', async () => {
    await fc.assert(
      fc.property(tenants, tenants, (before, after) => {
        const first = arrange(MACHINES, before);
        const second = arrange(MACHINES, after, first);
        for (const { id } of after) {
          if (first.has(id)) expect(second.get(id)).toEqual(first.get(id));
        }
      }),
    );
  });

  it('keeps each machine in one piece, apart from the others while small', async () => {
    const few = fc.array(fc.constantFrom(...MACHINES), { maxLength: 12 });
    await fc.assert(
      fc.property(few, (machines) => {
        const agents = machines.map((machine, id) => ({ id: String(id), machine, near: null }));
        const places = arrange(MACHINES, agents);
        const owner = new Map(agents.map(({ id, machine }) => [keyOf(places.get(id)!), machine]));
        MACHINES.forEach((name) => owner.set(keyOf(places.get(MACHINE + name)!), name));
        for (const { id, machine } of agents) {
          const around = keys(neighbors(places.get(id)!)).flatMap((key) => owner.get(key) ?? []);
          expect(around).toContain(machine);
          expect(new Set(around).size).toBe(1);
        }
      }),
    );
  });

  it('seats a new agent beside the one that started it', () => {
    const before = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'].map((id) => ({
      id,
      machine: 'mac',
      near: null,
    }));
    const places = arrange(['mac'], [...before, { id: 'child', machine: 'mac', near: 'h' }]);
    expect(keys(neighbors(places.get('h')!))).toContain(keyOf(places.get('child')!));
  });

  it('honors a picked cell, even when the agent was seated before it was known', () => {
    const agents = [{ id: 'a', machine: 'mac', near: null }];
    const wish = new Map([['a', { column: 3, row: 3 }]]);
    expect(arrange(['mac'], agents, arrange(['mac'], agents), wish).get('a')).toEqual(
      wish.get('a'),
    );
    const taken = new Map([['a', arrange(['mac'], []).get(`${MACHINE}mac`)!]]);
    const seated = arrange(['mac'], agents);
    expect(arrange(['mac'], agents, seated, taken).get('a')).toEqual(seated.get('a'));
  });
});

it('a picked cell stays with its agent when others arrive', () => {
  const one = { id: 'a', machine: 'mac', near: null };
  const wish = new Map([['a', { column: 1, row: 0 }]]);
  const before = arrange(['mac'], [one], new Map(), wish);
  const crowd = Array.from({ length: 12 }, (_, id) => ({
    id: `new-${id}`,
    machine: 'mac',
    near: 'a',
  }));
  // They come first in the list, as a parent does before its children.
  expect(arrange(['mac'], [...crowd, one], before, wish).get('a')).toEqual(before.get('a'));
  expect(arrange(['mac'], [...crowd, one], new Map(), wish).get('a')).toEqual(wish.get('a'));
});

describe('the picture', () => {
  it('is never too small to read or too large for one agent', () => {
    const room = { width: 900, height: 600 };
    const wide = Array.from({ length: 200 }, (_, column) => ({ column, row: 0 }));
    expect(fitScale(boundsOf(wide), room)).toBe(0.62);
    expect(fitScale(boundsOf([{ column: 0, row: 0 }]), room)).toBe(1.25);
  });
});
