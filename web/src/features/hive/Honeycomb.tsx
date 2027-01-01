import type { Agent, Machine } from '@/live/workspace';
import { useLink } from '@/ui/link';
import { useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from 'react';
import { AgentCell, MachineCell } from './cells';
import {
  boundsOf,
  cellAt,
  centerOf,
  fitScale,
  hexagon,
  keyOf,
  MACHINE,
  RADIUS,
  ROW,
  WIDTH,
  type Cell,
  type Places,
} from './comb';
import styles from './Honeycomb.module.css';

interface Props {
  agents: Agent[];
  machines: Machine[];
  selected: string | null;
  places: Places;
  onPick: (place: { cell: Cell; machine: string }) => void;
}

/** The heading lies over the top of the comb. */
const HEADING = 118;
const BELOW = 24;
const PATTERN = { width: WIDTH, height: 2 * ROW };
const OUTLINE = hexagon(RADIUS);
const HALO = hexagon(RADIUS + 9);

export function Honeycomb({ agents, machines, selected, places, onPick }: Props) {
  const { ref, room } = useRoom();
  const svg = useRef<SVGSVGElement>(null);
  const [hovered, setHovered] = useState<Cell | null>(null);
  const link = useLink();

  const bounds = useMemo(() => boundsOf(places.values()), [places]);
  const taken = useMemo(() => new Set([...places.values()].map(keyOf)), [places]);
  const scale = fitScale(bounds, { ...room, height: room.height - HEADING - BELOW });
  const width = Math.max(room.width, bounds.width * scale);
  const height = Math.max(room.height, bounds.height * scale + HEADING + BELOW);
  const origin = {
    x: (width - bounds.width * scale) / 2 - bounds.left * scale,
    y: HEADING + (height - HEADING - BELOW - bounds.height * scale) / 2 - bounds.top * scale,
  };
  const placed = `translate(${origin.x} ${origin.y}) scale(${scale})`;

  const freeCell = (event: MouseEvent): Cell | null => {
    const box = svg.current?.getBoundingClientRect();
    // Opening an agent from the keyboard is a click without a position.
    if (!box || (event.target as Element).closest('a')) return null;
    const cell = cellAt({
      x: (event.clientX - box.left - origin.x) / scale,
      y: (event.clientY - box.top - origin.y) / scale,
    });
    return taken.has(keyOf(cell)) ? null : cell;
  };

  const hover = (event: MouseEvent) => {
    const cell = freeCell(event);
    // The pointer moves a lot within one cell.
    setHovered((before) => (before && cell && keyOf(before) === keyOf(cell) ? before : cell));
  };

  const shown = agents.filter(({ id }) => places.has(id));
  return (
    <div ref={ref} className={styles.scroll}>
      <svg
        ref={svg}
        width={width}
        height={height}
        role="group"
        aria-label="Honeycomb"
        onPointerMove={hover}
        onPointerLeave={() => setHovered(null)}
        onClick={(event) => {
          const cell = freeCell(event);
          if (cell) onPick({ cell, machine: nearestMachine(cell, places, machines) });
        }}
      >
        <defs>
          <pattern id="comb" {...PATTERN} patternUnits="userSpaceOnUse" patternTransform={placed}>
            <path className={styles.wax} d={WAX} />
          </pattern>
        </defs>
        <rect width={width} height={height} fill="url(#comb)" />
        <g transform={placed}>
          {hovered && <FreeCell cell={hovered} />}
          {[...places].map(([id, cell]) => (
            <path key={id} className={styles.halo} d={HALO} transform={move(cell)} />
          ))}
          {machines.map((machine) => {
            const cell = places.get(MACHINE + machine.name);
            return cell && <MachineCell key={machine.name} machine={machine} at={move(cell)} />;
          })}
          {shown.map((agent) => (
            <AgentCell
              key={agent.id}
              agent={agent}
              at={move(places.get(agent.id) ?? { column: 0, row: 0 })}
              selected={agent.id === selected}
              link={link({ view: 'hive', agent: agent.id })}
            />
          ))}
        </g>
      </svg>
    </div>
  );
}

function useRoom() {
  const ref = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState({ width: 960, height: 640 });
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const measure = () => {
      const { clientWidth: width, clientHeight: height } = element;
      if (width > 0 && height > 0) setRoom({ width, height });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return { ref, room };
}

function FreeCell({ cell }: { cell: Cell }) {
  return (
    <g className={styles.free} transform={move(cell)}>
      <path d={OUTLINE} />
      <text y="10">+</text>
    </g>
  );
}

const move = (cell: Cell): string => {
  const { x, y } = centerOf(cell);
  return `translate(${x} ${y})`;
};

/** One repeat of the empty comb: two rows of cells. */
const WAX = [
  { x: 0, y: 0 },
  { x: PATTERN.width, y: 0 },
  { x: PATTERN.width / 2, y: PATTERN.height / 2 },
  { x: 0, y: PATTERN.height },
  { x: PATTERN.width, y: PATTERN.height },
]
  .map((center) => hexagon(RADIUS, center))
  .join('');

function nearestMachine(cell: Cell, places: Places, machines: Machine[]): string {
  const from = centerOf(cell);
  const online = machines.filter((machine) => machine.online);
  const away = ({ name }: Machine) => {
    const center = centerOf(places.get(MACHINE + name) ?? { column: 0, row: 0 });
    return Math.hypot(center.x - from.x, center.y - from.y);
  };
  return online.toSorted((a, b) => away(a) - away(b))[0]?.name ?? '';
}
