import { describe } from '@shared/api/errors';
import { useNow, useWorkspace } from '@/live/hooks';
import { useServices } from '@/live/services';
import { at } from '@shared/lib/time';
import { classes, listed, plural } from '@shared/lib/words';
import { StatusMark } from '@/ui/Mark';
import { Empty, Page, Problem } from '@shared/ui/Page';
import { useQuery } from '@tanstack/react-query';
import { poolsOf, type Limit, type Login } from './limits';
import styles from './LoginsView.module.css';

/** Hive itself asks the providers about once a minute. */
const REFRESH = 60_000;

export function LoginsView() {
  const { api } = useServices();
  const { agents } = useWorkspace();
  const now = useNow();
  const { data, error, refetch } = useQuery({
    queryKey: ['logins'],
    queryFn: () => api.logins(),
    refetchInterval: REFRESH,
  });
  const pools = data ? poolsOf(data, agents, now) : [];
  return (
    <Page
      title="Logins"
      summary="When one login reaches its limit, waiting agents move to another in the same pool."
    >
      <div className={styles.pools}>
        {error && <Problem onRetry={() => void refetch()}>{describe(error)}</Problem>}
        {!data && !error && <p>Loading logins…</p>}
        {data && pools.length === 0 && (
          <Empty title="No logins yet">
            <span>
              Run <code>hivectl setup</code> in a terminal to add one.
            </span>
          </Empty>
        )}
        {pools.map((pool) => (
          <section key={pool.name} aria-label={pool.name}>
            <h2>{pool.name}</h2>
            <p>{pool.detail}</p>
            <ul>
              {pool.logins.map((login) => (
                <LoginRow key={login.name} login={login} now={now} />
              ))}
            </ul>
          </section>
        ))}
      </div>
    </Page>
  );
}

function LoginRow({ login, now }: { login: Login; now: number }) {
  const { name, agents, limits, blocked, observedAt } = login;
  return (
    <li className={styles.login}>
      <div>
        <h3>{name}</h3>
        <small>{blocked ? <em>{reason(login, now)}</em> : plural(agents.length, 'agent')}</small>
      </div>
      <div
        className={styles.agents}
        role="img"
        aria-label={agents.length > 0 ? `Used by ${listed(agents.map((a) => a.label))}` : 'Unused'}
        title={agents.map(({ label }) => label).join(', ')}
      >
        {agents.map(({ id, status }) => (
          <StatusMark key={id} status={status} size={22} />
        ))}
      </div>
      <div className={styles.limits}>
        {limits.map((limit) => (
          <Meter key={limit.label} limit={limit} now={now} />
        ))}
        {limits.length === 0 && <small>No limits reported</small>}
        {observedAt !== null && limits.length > 0 && <small>As of {at(observedAt, now)}</small>}
      </div>
    </li>
  );
}

function reason({ name, blocked }: Login, now: number): string {
  if (blocked?.why === 'sign-in') return `Sign in again: hivectl auth login ${name}`;
  return blocked?.until ? `Limit reached until ${at(blocked.until, now)}` : 'Limit reached';
}

function Meter({ limit, now }: { limit: Limit; now: number }) {
  const { label, percent, resetsAt } = limit;
  const text = `${percent}% used${resetsAt ? `, resets ${at(resetsAt, now)}` : ''}`;
  return (
    <div className={classes(styles.meter, percent >= 90 && styles.full)}>
      <span>{label}</span>
      <span>{text}</span>
      <div
        role="meter"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
        aria-valuetext={text}
      >
        <i style={{ width: `${percent}%` }} />
      </div>
    </div>
  );
}
