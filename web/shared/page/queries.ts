import { NetworkError } from '@shared/api/errors';
import { QueryClient } from '@tanstack/react-query';

const pause = (attempt: number): number => 400 * 2 ** attempt;

/** Everything comes from this computer, so being offline does not matter. */
export function createQueries(retryDelay: number | typeof pause = pause): QueryClient {
  const queries = new QueryClient({
    defaultOptions: {
      queries: {
        networkMode: 'always',
        retry: (count, error) => error instanceof NetworkError && count < 2,
        retryDelay,
        staleTime: 5000,
      },
      mutations: { networkMode: 'always', retryDelay },
    },
  });
  // A hidden page pauses its repeats. This continues them, also once another key has taken
  // over, so that what was on its way comes to an end.
  queries.mount();
  return queries;
}
