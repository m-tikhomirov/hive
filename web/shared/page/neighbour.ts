import { useQuery } from '@tanstack/react-query';
import type { Neighbour } from '@shared/api/transport';
import { usePage } from './services';

/** The other product's page on this computer. It may start or stop at any time. */
export function useNeighbour(): Neighbour | null {
  const { findNeighbour } = usePage();
  const { data } = useQuery({
    queryKey: ['neighbour'],
    queryFn: findNeighbour,
    refetchInterval: 30_000,
  });
  return data ?? null;
}
