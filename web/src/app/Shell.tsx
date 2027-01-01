import { AttentionView } from '@/features/attention/AttentionView';
import { ChatPane } from '@/features/chat/ChatPane';
import { ChatsView } from '@/features/chat/ChatsView';
import { Finder } from '@/features/finder/Finder';
import { useArrangement } from '@/features/hive/arrangement';
import { HiveView, type Spot } from '@/features/hive/HiveView';
import { LoginsView } from '@/features/logins/LoginsView';
import { MachinesView } from '@/features/machines/MachinesView';
import { SpawnDialog } from '@/features/spawn/SpawnDialog';
import { agentIn, formatRoute, routeTo, VIEWS, type Route } from '@/lib/routes';
import { useGo, useLive, useRoute, useSession, useWorkspace } from '@/live/hooks';
import { needingYou } from '@/live/workspace';
import { Roster } from '@/ui/Roster';
import { ErrorBoundary } from '@shared/page/ErrorBoundary';
import { Frame } from '@shared/page/Frame';
import { useCallback, useEffect, useState } from 'react';
import { ConnectionNotice } from './ConnectionNotice';
import { useFollow } from './follow';
import styles from './Shell.module.css';

type Open = { dialog: 'finder' } | { dialog: 'spawn'; spot?: Spot | undefined };

export function Shell() {
  const route = useRoute();
  const go = useGo();
  const arrangement = useArrangement();
  const [open, setOpen] = useState<Open | null>(null);
  const session = useSession();
  const { following, crowded } = useFollow(agentIn(route));
  const openFinder = useCallback(() => setOpen({ dialog: 'finder' }), []);
  useTitle(following);
  useFinderKey(openFinder);

  const waiting = needingYou(useWorkspace().agents).length;
  const views = VIEWS.map(({ view, name }) => ({
    path: formatRoute(routeTo(view)),
    name,
    icon: view,
    current: view === route.view,
    waiting: view === 'needs-you' ? waiting : 0,
  }));
  const close = () => setOpen(null);
  const startAgent = (spot?: Spot) => setOpen({ dialog: 'spawn', spot });
  return (
    <>
      <Frame
        views={views}
        version={session.data?.version}
        aside={
          <aside className={styles.agents} aria-label="Agents">
            <Roster view={route.view === 'chats' ? 'chats' : 'hive'} />
          </aside>
        }
      >
        <ConnectionNotice crowded={crowded} />
        <div className={styles.view}>
          <ErrorBoundary key={route.view} part>
            {view(route, {
              places: arrangement.places,
              onFind: openFinder,
              onNew: startAgent,
            })}
          </ErrorBoundary>
        </div>
      </Frame>
      {open?.dialog === 'finder' && <Finder onClose={close} onNew={() => startAgent()} />}
      {open?.dialog === 'spawn' && (
        <SpawnDialog
          machine={open.spot?.machine}
          onClose={close}
          onStarted={(agent, machine) => {
            // The cell lies among the agents of the machine it was picked on.
            if (open.spot?.machine === machine) arrangement.place(agent, open.spot.cell);
            close();
            go({ view: 'hive', agent });
          }}
        />
      )}
    </>
  );
}

interface HiveProps {
  places: ReturnType<typeof useArrangement>['places'];
  onFind: () => void;
  onNew: (spot?: Spot) => void;
}

function view(route: Route, hive: HiveProps) {
  switch (route.view) {
    case 'hive':
      return (
        <HiveView {...hive} selected={route.agent}>
          {route.agent !== null && (
            <ErrorBoundary key={route.agent} part>
              <ChatPane agentId={route.agent} wide={false} />
            </ErrorBoundary>
          )}
        </HiveView>
      );
    case 'chats':
      return (
        <ErrorBoundary key={route.agent} part>
          <ChatsView agent={route.agent} />
        </ErrorBoundary>
      );
    case 'needs-you':
      return <AttentionView />;
    case 'machines':
      return <MachinesView />;
    case 'logins':
      return <LoginsView />;
  }
}

/** A count that is no longer kept up to date would call people for nothing. */
function useTitle(following: boolean) {
  const waiting = useLive((state) => needingYou(state.workspace.agents).length);
  const count = following ? waiting : 0;
  useEffect(() => {
    document.title = count > 0 ? `(${count}) Hive` : 'Hive';
  }, [count]);
}

/** ⌘K or Ctrl-K, also while the keyboard types letters that are not Latin. */
function isFinderKey({ key, code, metaKey, ctrlKey, altKey, shiftKey }: KeyboardEvent): boolean {
  const isK = /^[a-z]$/i.test(key) ? key.toLowerCase() === 'k' : code === 'KeyK';
  return isK && (metaKey || ctrlKey) && !altKey && !shiftKey;
}

function useFinderKey(onFind: () => void) {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isFinderKey(event)) return;
      event.preventDefault();
      // A dialog that is already open may hold unsaved text.
      if (!document.querySelector('dialog[open]')) onFind();
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [onFind]);
}
