import { useWatch } from '@comb/live/knowledge';
import { ServicesContext, useServices, type Services } from '@comb/live/services';
import { ContractError, signedOut } from '@shared/api/errors';
import { ErrorBoundary } from '@shared/page/ErrorBoundary';
import { PageContext } from '@shared/page/services';
import { reasonFor, useAccess, useNewLink, type Access } from '@shared/page/access';
import type { Entry, Keyring } from '@shared/page/session';
import { SignIn } from '@shared/page/SignIn';
import { Stop } from '@shared/page/Stop';
import { QueryClientProvider, type QueryClient } from '@tanstack/react-query';
import { Shell } from './Shell';

/** What one key opens: requests with it, and everything they brought. */
export interface Connection {
  services: Services;
  queries: QueryClient;
}

interface Props {
  connect: (key: string | null) => Connection;
  keyring: Keyring;
  entry: Entry;
}

export function App({ connect, keyring, entry }: Props) {
  const access = useAccess(connect, keyring);
  const { services, queries } = access.connection;
  useNewLink(services.api.signIn, keyring, access.renew);
  return (
    <PageContext key={access.id} value={services}>
      <ServicesContext value={services}>
        <QueryClientProvider client={queries}>
          <ErrorBoundary>
            <Gate access={access} entry={entry} />
          </ErrorBoundary>
        </QueryClientProvider>
      </ServicesContext>
    </PageContext>
  );
}

/** Shows the comb to people who are signed in, and the way in to others. */
function Gate({ access, entry }: { access: Access<Connection>; entry: Entry }) {
  const { api } = useServices();
  const { key, start, renew } = access;
  const { error } = useWatch(key !== null);
  if (error instanceof ContractError)
    return <Stop title="This page is out of date">{error.message}</Stop>;
  if (key !== null && !signedOut(error)) return <Shell />;
  return <SignIn reason={reasonFor(key, entry)} {...{ start, renew }} signIn={api.signIn} />;
}
