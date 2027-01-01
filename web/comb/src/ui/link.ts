import { formatRoute, type Route } from '@comb/lib/routes';
import { usePathLink, type LinkProps } from '@shared/page/link';
import { usePage } from '@shared/page/services';

/** A view of Comb as a real address, followed without loading the page again. */
export function useLink(): (route: Route) => LinkProps {
  const link = usePathLink();
  return (route) => link(formatRoute(route));
}

export function useGo(): (route: Route) => void {
  const { navigation } = usePage();
  return (route) => navigation.go(formatRoute(route));
}
