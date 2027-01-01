import type { Api } from '@/api/client';
import type { PageServices } from '@shared/page/services';
import { createContext, useContext } from 'react';
import type { Attempts } from './attempts';
import type { Outbox } from './outbox';
import type { LiveStore } from './store';

/** What components need from outside, so tests can supply their own. */
export interface Services extends PageServices {
  api: Api;
  live: LiveStore;
  outbox: Outbox;
  attempts: Attempts;
  /** Seconds since 1970. */
  now: () => number;
}

export const ServicesContext = createContext<Services | null>(null);

export function useServices(): Services {
  const services = useContext(ServicesContext);
  if (!services) throw new Error('Components need a ServicesContext');
  return services;
}
