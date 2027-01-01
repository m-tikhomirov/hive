/**
 * Where everything sits in the honeycomb. Each machine is one patch: its name
 * in the middle, agents around it, and an empty ring that keeps patches apart.
 * Cells never move while they are in use, so people can learn the picture.
 */

/** A cell as column and row; odd rows are shifted half a cell to the right. */
export interface Cell {
  column: number;
  row: number;
}
export interface Point {
  x: number;
  y: number;
}
export interface Bounds {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** From a cell's center to its corners. */
export const RADIUS = 54;
/** From one cell to the next, across and down. */
export const WIDTH = RADIUS * Math.sqrt(3);
export const ROW = RADIUS * 1.5;
/** Screens are wider than high, so patches grow sideways first. */
const FLATTEN = 1.35;
/** Cells left between new patches, so that each has room to grow. */
const PATCH_GAP = 3;

export const keyOf = ({ column, row }: Cell): string => `${column},${row}`;

export const centerOf = ({ column, row }: Cell): Point => ({
  x: column * WIDTH + (isOdd(row) ? WIDTH / 2 : 0),
  y: row * ROW,
});

const isOdd = (row: number) => Math.abs(row % 2) === 1;

/** The cell that contains a point. */
export function cellAt({ x, y }: Point): Cell {
  const nearRow = Math.round(y / ROW);
  const candidates = [nearRow - 1, nearRow, nearRow + 1].map((row) => ({
    row,
    column: Math.round((x - (isOdd(row) ? WIDTH / 2 : 0)) / WIDTH),
  }));
  return nearest(candidates, { x, y }, 1);
}

/** A hexagon around a point, as an SVG path. */
export function hexagon(radius: number, { x, y }: Point = { x: 0, y: 0 }): string {
  const corners = Array.from({ length: 6 }, (_, index) => {
    const angle = (Math.PI / 3) * index - Math.PI / 2;
    return `${round(x + radius * Math.cos(angle))} ${round(y + radius * Math.sin(angle))}`;
  });
  return `M${corners.join('L')}Z`;
}
const round = (value: number) => Math.round(value * 100) / 100;

export function neighbors({ column, row }: Cell): Cell[] {
  const shift = isOdd(row) ? 1 : 0;
  return [
    { column: column - 1, row },
    { column: column + 1, row },
    { column: column - 1 + shift, row: row - 1 },
    { column: column + shift, row: row - 1 },
    { column: column - 1 + shift, row: row + 1 },
    { column: column + shift, row: row + 1 },
  ];
}

/** An agent or machine that needs a place. */
export interface Tenant {
  id: string;
  machine: string;
  /** Sit next to this one when possible. */
  near: string | null;
}
/** A machine's own cell is stored under its name with this prefix. */
export const MACHINE = 'machine:';
export type Places = ReadonlyMap<string, Cell>;

/**
 * Give every machine and agent a cell. Those in `previous` stay where they
 * are, except that `wishes`, the cells people picked, win while they are free.
 */
export function arrange(
  machines: string[],
  agents: Tenant[],
  previous: Places = new Map(),
  wishes: Places = new Map(),
): Places {
  const wanted: Tenant[] = [
    ...machines.map((name) => ({ id: MACHINE + name, machine: name, near: null })),
    ...agents.filter(({ machine }) => machines.includes(machine)),
  ];
  const places = new Map<string, Cell>();
  const owners = new Map<string, string>();
  /** Whether the tenant now has that cell. */
  const settle = ({ id, machine }: Tenant, cell: Cell | undefined): boolean => {
    if (!cell || owners.has(keyOf(cell))) return false;
    places.set(id, cell);
    owners.set(keyOf(cell), machine);
    return true;
  };
  const moving = wanted.filter(
    (tenant) => wishes.has(tenant.id) || !settle(tenant, previous.get(tenant.id)),
  );
  const homeless = moving.filter(
    (tenant) => !settle(tenant, wishes.get(tenant.id)) && !settle(tenant, previous.get(tenant.id)),
  );
  // Only now, so that nobody is given a cell that belongs to somebody else.
  for (const tenant of homeless) settle(tenant, findCell(tenant, places, owners));
  return places;
}

function findCell(tenant: Tenant, places: Places, owners: Map<string, string>): Cell {
  const home = places.get(MACHINE + tenant.machine);
  if (!home) return openGround(owners);
  const target = (tenant.near === null ? null : places.get(tenant.near)) ?? home;
  const mine = [...owners].filter(([, machine]) => machine === tenant.machine);
  const edge = mine
    .flatMap(([key]) => neighbors(parse(key)))
    .filter((cell) => !owners.has(keyOf(cell)));
  // Touching another machine's patch would make them look like one.
  const apart = edge.filter((cell) =>
    neighbors(cell).every((next) => (owners.get(keyOf(next)) ?? tenant.machine) === tenant.machine),
  );
  const from = centerOf(target);
  const center = centerOf(home);
  return nearest(
    apart.length > 0 ? apart : edge,
    from,
    FLATTEN,
    (point) => 0.3 * distance(point, center, FLATTEN),
  );
}

/** The free place closest to the middle with room around it. */
function openGround(owners: Map<string, string>): Cell {
  const taken = [...owners.keys()].map((key) => centerOf(parse(key)));
  const room = (PATCH_GAP + 1) * WIDTH;
  for (let reach = 0; ; reach += 1) {
    const ring = square(reach).filter((cell) => {
      const center = centerOf(cell);
      return taken.every((other) => distance(center, other, 1) >= room - 1);
    });
    if (ring.length > 0) return nearest(ring, { x: 0, y: 0 }, FLATTEN);
  }
}

function square(reach: number): Cell[] {
  const span = Array.from({ length: 2 * reach + 1 }, (_, index) => index - reach);
  return span.flatMap((row) => span.map((column) => ({ column, row })));
}

function nearest(
  cells: Cell[],
  target: Point,
  flatten: number,
  penalty: (point: Point) => number = () => 0,
): Cell {
  const cost = (cell: Cell) => {
    const center = centerOf(cell);
    return distance(center, target, flatten) + penalty(center);
  };
  const [first = { column: 0, row: 0 }, ...others] = cells;
  return others.reduce((best, cell) => (cost(cell) < cost(best) - 1e-6 ? cell : best), first);
}

const distance = (a: Point, b: Point, flatten: number) =>
  Math.hypot(a.x - b.x, (a.y - b.y) * flatten);

function parse(key: string): Cell {
  const [column = 0, row = 0] = key.split(',').map(Number);
  return { column, row };
}

/** The area the cells cover, with one free ring around it. */
export function boundsOf(cells: Iterable<Cell>): Bounds {
  const centers = [...cells].map(centerOf);
  const xs = centers.map(({ x }) => x);
  const ys = centers.map(({ y }) => y);
  const left = Math.min(0, ...xs) - WIDTH;
  const top = Math.min(0, ...ys) - ROW;
  return {
    left,
    top,
    width: Math.max(0, ...xs) + WIDTH - left,
    height: Math.max(0, ...ys) + ROW - top,
  };
}

/** Between these, a label is readable and a lone agent does not look lost. */
const SCALE = { least: 0.62, most: 1.25 };

export function fitScale(bounds: Bounds, room: { width: number; height: number }): number {
  const scale = Math.min(room.width / bounds.width, room.height / bounds.height);
  return Math.min(SCALE.most, Math.max(SCALE.least, scale));
}
