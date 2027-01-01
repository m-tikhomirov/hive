/** Every address of the page. */
export type Route =
  | { view: 'review'; slug: string | null }
  | { view: 'pages'; slug: string | null }
  | { view: 'problems' };

const SLUG = /^[a-z0-9_-]+(?:\/[a-z0-9_-]+)*$/;

export function formatRoute(route: Route): string {
  if (route.view === 'problems') return '/problems';
  if (route.slug !== null) return `/${route.view}/${route.slug}`;
  return route.view === 'review' ? '/' : '/pages';
}

/** Null for an address that this page does not have. */
export function parseRoute(path: string): Route | null {
  if (path === '/') return { view: 'review', slug: null };
  if (path === '/pages' || path === '/pages/') return { view: 'pages', slug: null };
  if (path === '/problems') return { view: 'problems' };
  const [, view, slug = ''] = /^\/(review|pages)\/(.+)$/.exec(path) ?? [];
  return view && SLUG.test(slug) ? { view: view as 'review' | 'pages', slug } : null;
}
