import { formatRoute, type Route } from '@/lib/routes';
import { usePathLink, type LinkProps } from '@shared/page/link';

/** A view of Hive as a real address, followed without loading the page again. */
export function useLink(): (route: Route) => LinkProps {
  const link = usePathLink();
  return (route) => link(formatRoute(route));
}
