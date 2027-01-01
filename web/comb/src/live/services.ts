import type { Api } from '@comb/api/client';
import type { PageServices } from '@shared/page/services';
import { createContext, useContext } from 'react';

/** What components need from outside, so tests can supply their own. */
export interface Services extends PageServices {
  api: Api;
  /** A new ID for each action. */
  newId: () => string;
  /** Seconds since 1970. */
  now: () => number;
}

export const ServicesContext = createContext<Services | null>(null);

export function useServices(): Services {
  const services = useContext(ServicesContext);
  if (!services) throw new Error('Components need a ServicesContext');
  return services;
}
