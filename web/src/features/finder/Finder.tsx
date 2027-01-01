import { useGo, useWorkspace } from '@/live/hooks';
import { routeTo, VIEWS } from '@/lib/routes';
import { onMachine } from '@/lib/machines';
import { Dialog } from '@shared/ui/Dialog';
import { Icon } from '@shared/ui/Icon';
import { STATUS_WORDS, StatusMark } from '@/ui/Mark';
import { useId, useState, type KeyboardEvent, type ReactNode } from 'react';
import styles from './Finder.module.css';
import { search } from './search';

interface Option {
  key: string;
  icon: ReactNode;
  label: string;
  note: string;
  pick: () => void;
}

interface Props {
  onClose: () => void;
  onNew: () => void;
}

export function Finder({ onClose, onNew }: Props) {
  const id = useId();
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const options = useOptions(query, onNew);

  const pick = (option: Option | undefined) => {
    if (!option) return;
    onClose();
    option.pick();
  };
  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Enter') pick(options[active]);
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step === undefined || options.length === 0) return;
    event.preventDefault();
    const next = (active + step + options.length) % options.length;
    setActive(next);
    document.getElementById(`${id}-${next}`)?.scrollIntoView({ block: 'nearest' });
  };
  return (
    <Dialog label="Find an agent" onClose={onClose} high>
      <input
        className={styles.input}
        role="combobox"
        aria-label="Find an agent or a page"
        aria-expanded
        aria-autocomplete="list"
        aria-controls={id}
        aria-activedescendant={options[active] && `${id}-${active}`}
        placeholder="Find an agent or a page"
        autoComplete="off"
        spellCheck={false}
        autoFocus
        value={query}
        onChange={(event) => {
          setQuery(event.target.value);
          setActive(0);
        }}
        onKeyDown={onKeyDown}
      />
      <div id={id} role="listbox" aria-label="Results" className={styles.list}>
        {options.map((option, index) => (
          <div
            key={option.key}
            id={`${id}-${index}`}
            role="option"
            aria-selected={index === active}
            onPointerMove={() => setActive(index)}
            onClick={() => pick(option)}
          >
            {option.icon}
            {option.label}
            <small>{option.note}</small>
          </div>
        ))}
      </div>
      {options.length === 0 && <p className={styles.nothing}>Nothing found.</p>}
    </Dialog>
  );
}

function useOptions(query: string, onNew: () => void): Option[] {
  const { agents } = useWorkspace();
  const go = useGo();
  const found = search(agents, query).map((agent) => ({
    key: agent.id,
    icon: <StatusMark status={agent.status} />,
    label: agent.label,
    note: `${STATUS_WORDS[agent.status]} ${onMachine(agent.machine)}`,
    pick: () => go({ view: 'hive', agent: agent.id }),
  }));
  const commands = [
    { label: 'New agent', icon: 'add' as const, note: 'start', pick: onNew },
    ...VIEWS.map(({ view, name }) => ({
      label: name,
      icon: view,
      note: 'page',
      pick: () => go(routeTo(view)),
    })),
  ];
  const wanted = query.trim().toLowerCase();
  const matching = commands
    .filter(({ label }) => label.toLowerCase().includes(wanted))
    .map(({ icon, ...command }) => ({
      ...command,
      key: `page:${command.label}`,
      icon: <Icon name={icon} size={16} />,
    }));
  return [...found, ...matching];
}
