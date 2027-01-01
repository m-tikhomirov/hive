import { IconButton } from '@shared/ui/Button';
import { Icon, type IconName } from '@shared/ui/Icon';
import type { ReactNode } from 'react';
import { Brand } from './Brand';
import styles from './Frame.module.css';
import { usePathLink } from './link';
import { useNeighbour } from './neighbour';
import { usePage } from './services';
import { useTheme } from './theme';

export interface View {
  path: string;
  name: string;
  icon: IconName;
  current: boolean;
  /** How many things there wait for a person. */
  waiting?: number;
}

interface Props {
  views: View[];
  version: string | undefined;
  /** Between the navigation and the foot of the sidebar. */
  aside?: ReactNode;
  children: ReactNode;
}

/** The sidebar and the room beside it. */
export function Frame({ aside, children, ...sidebar }: Props) {
  return (
    <div className={styles.shell}>
      <a className={styles.skip} href="#content">
        Skip to content
      </a>
      <div className={styles.sidebar}>
        <header>
          <Brand />
        </header>
        <Navigation {...sidebar} />
        {aside}
        <Foot version={sidebar.version} />
      </div>
      <main id="content" tabIndex={-1}>
        {children}
      </main>
    </div>
  );
}

function Navigation({ views }: Pick<Props, 'views'>) {
  const link = usePathLink();
  const neighbour = useNeighbour();
  return (
    <nav aria-label="Views">
      {views.map(({ path, name, icon, current, waiting = 0 }) => (
        <a key={path} {...link(path)} aria-current={current ? 'page' : undefined}>
          <Icon name={icon} />
          {name} {waiting > 0 && <span>{waiting}</span>}
        </a>
      ))}
      {neighbour && (
        // In a tab of its own, so that nothing written here gets lost.
        <a className={styles.neighbour} href={neighbour.address} target="_blank" rel="noreferrer">
          <Icon name={neighbour.name === 'Hive' ? 'hive' : 'comb'} />
          {neighbour.name}
          <Icon name="outside" size={14} />
        </a>
      )}
    </nav>
  );
}

function Foot({ version }: { version: string | undefined }) {
  const { product } = usePage();
  const [theme, toggleTheme] = useTheme();
  return (
    <footer>
      <span>{version && `${product.name} ${version}`}</span>
      <IconButton
        label={theme === 'light' ? 'Switch to dark colors' : 'Switch to light colors'}
        onClick={toggleTheme}
      >
        <Icon name="theme" />
      </IconButton>
    </footer>
  );
}
