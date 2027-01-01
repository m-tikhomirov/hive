import { PagesView } from '@comb/features/pages/PagesView';
import { ProblemsView } from '@comb/features/problems/ProblemsView';
import { ReviewView } from '@comb/features/review/ReviewView';
import { formatRoute, parseRoute, type Route } from '@comb/lib/routes';
import { DirectoryContext, useNewDirectory } from '@comb/live/directory';
import { inOrder, usePages, useQueue } from '@comb/live/knowledge';
import { useServices } from '@comb/live/services';
import { useGo } from '@comb/ui/link';
import { ApiError, unconfirmed } from '@shared/api/errors';
import { ErrorBoundary } from '@shared/page/ErrorBoundary';
import { Frame } from '@shared/page/Frame';
import { usePath } from '@shared/page/link';
import { Button } from '@shared/ui/Button';
import { Empty } from '@shared/ui/Page';
import { useQuery } from '@tanstack/react-query';
import { useEffect, useState } from 'react';
import { Coverage } from './Coverage';
import styles from './Shell.module.css';

const VIEWS = [
  { view: 'review', name: 'To review', icon: 'review' },
  { view: 'pages', name: 'Pages', icon: 'pages' },
  { view: 'problems', name: 'Problems', icon: 'problems' },
] as const;

export function Shell() {
  const { api } = useServices();
  const path = usePath();
  const route = parseRoute(path);
  const session = useQuery({ queryKey: ['session'], queryFn: api.session, staleTime: Infinity });
  const directory = useNewDirectory();
  const queue = useQueue();
  const waiting = queue ? inOrder(queue).length : 0;
  const name = session.data?.name;
  // Kept here, so that reading a result does not lose the others.
  const [query, setQuery] = useState('');
  useEffect(() => {
    const title = name ? `${name} in Comb` : 'Comb';
    document.title = waiting > 0 ? `(${waiting}) ${title}` : title;
  }, [name, waiting]);
  const views = VIEWS.map(({ view, name: label, icon }) => ({
    path: formatRoute(view === 'problems' ? { view } : { view, slug: null }),
    name: label,
    icon,
    current: route?.view === view,
    waiting: view === 'review' ? waiting : 0,
  }));
  return (
    <DirectoryContext value={directory}>
      <Frame views={views} version={session.data?.version} aside={<Coverage />}>
        <ConnectionNotice />
        <div className={styles.view}>
          <ErrorBoundary key={route?.view} part>
            <View route={route} query={query} onQuery={setQuery} />
          </ErrorBoundary>
        </div>
      </Frame>
    </DirectoryContext>
  );
}

interface ViewProps {
  route: Route | null;
  query: string;
  onQuery: (query: string) => void;
}

function View({ route, query, onQuery }: ViewProps) {
  const go = useGo();
  switch (route?.view) {
    case 'review':
      return <ReviewView slug={route.slug} />;
    case 'pages':
      return <PagesView slug={route.slug} query={query} onQuery={onQuery} />;
    case 'problems':
      return <ProblemsView />;
    default:
      return (
        <Empty title="There is nothing at this address">
          <Button onClick={() => go({ view: 'pages', slug: null })}>See all pages</Button>
        </Empty>
      );
  }
}

/** One line while the page can only show what it knew before. */
function ConnectionNotice() {
  const { error } = usePages();
  const busy = error instanceof ApiError && error.code === 'comb_busy';
  const notice = busy
    ? 'Another command is using this Comb. This page goes on once it is done.'
    : 'Comb is not answering. Is comb web still running?';
  return <div role="status">{unconfirmed(error) && <p className={styles.notice}>{notice}</p>}</div>;
}
