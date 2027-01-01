/** Every address in the app, as data. */
export type Route =
  | { view: 'hive'; agent: string | null }
  | { view: 'chats'; agent: string | null }
  | { view: 'needs-you' }
  | { view: 'machines' }
  | { view: 'logins' };
export type View = Route['view'];

/** Every view, in the order of the navigation. */
export const VIEWS: { view: View; name: string }[] = [
  { view: 'hive', name: 'Hive' },
  { view: 'chats', name: 'Chats' },
  { view: 'needs-you', name: 'Needs you' },
  { view: 'machines', name: 'Machines' },
  { view: 'logins', name: 'Logins' },
];

/** A view without any agent selected. */
export const routeTo = (view: View): Route =>
  view === 'hive' || view === 'chats' ? { view, agent: null } : { view };

export const HOME: Route = { view: 'hive', agent: null };

export function parseRoute(path: string): Route | null {
  const [view = '', agent, ...rest] = path.split('/').slice(1).map(decode);
  if (rest.length > 0) return null;
  switch (view) {
    case '':
      return agent === undefined ? HOME : null;
    case 'hive':
    case 'chats':
      return { view, agent: agent === '' ? null : (agent ?? null) };
    case 'needs-you':
    case 'machines':
    case 'logins':
      return agent === undefined ? { view } : null;
    default:
      return null;
  }
}

export function formatRoute(route: Route): string {
  const agent = agentIn(route);
  if (agent !== null) return `/${route.view}/${encodeURIComponent(agent)}`;
  return route.view === 'hive' ? '/' : `/${route.view}`;
}

export const agentIn = (route: Route): string | null => ('agent' in route ? route.agent : null);

function decode(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}
