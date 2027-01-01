/** Logins grouped into pools, with what each reported about its limits. */
import type { LoginsReply } from '@/api/schema';
import type { Agent } from '@/live/workspace';
import { duration } from '@shared/lib/time';
import { listed, spaced } from '@shared/lib/words';

export interface Limit {
  label: string;
  percent: number;
  resetsAt: number | null;
}
export interface Login {
  name: string;
  agents: Agent[];
  limits: Limit[];
  /** When this was reported, in seconds. */
  observedAt: number | null;
  /** Why the login can't be used now; the time may be unknown. */
  blocked: { why: 'limit' | 'sign-in'; until: number | null } | null;
}
export interface Pool {
  name: string;
  detail: string;
  logins: Login[];
}

const PROVIDERS: Record<string, string> = {
  codex: 'Codex',
  claude: 'Claude',
  antigravity: 'Google Antigravity',
};
export const providerName = (provider: string | null): string =>
  provider === null ? 'Unknown provider' : (PROVIDERS[provider] ?? spaced(provider));

const MODES: Record<string, string> = {
  ordered: 'New agents go to the first login that has room.',
  balanced: 'New agents go to the login with the most room.',
};

/** Logins paid by use come last, whatever the pool's mode. */
function takeover(paid: { profile: string }[]): string | null {
  if (paid.length === 0) return null;
  return `When no other login can be used, ${listed(paid.map((m) => m.profile))} can take over.`;
}

/** The provider has rejected the login; waiting does not help. */
const SIGN_IN = ['authentication', 'usage_and_authentication'];

type Profile = LoginsReply['profiles'][number];

function blockOf(profile: Profile | undefined, now: number): Login['blocked'] {
  const newest = (profile?.availability ?? [])
    .toSorted((a, b) => a.updated_at - b.updated_at)
    .at(-1);
  if (!newest || newest.state === 'available') return null;
  // Hive tries a login again after its limit, and only then records the result.
  const over = newest.state === 'limited' && newest.until !== null && newest.until <= now;
  if (over) return null;
  const why = SIGN_IN.includes(newest.reason ?? '') ? 'sign-in' : 'limit';
  return { why, until: newest.until };
}

export function poolsOf(reply: LoginsReply, agents: Agent[], now: number): Pool[] {
  const login = (name: string): Login => {
    const usage = reply.usage.find(({ auth }) => auth === name);
    return {
      name,
      blocked: blockOf(
        reply.profiles.find((profile) => profile.name === name),
        now,
      ),
      agents: agents.filter((agent) => agent.login === name),
      observedAt: usage?.observed_at ?? null,
      limits: (usage?.windows ?? []).map((window) => ({
        label: windowName(window),
        percent: Math.min(100, Math.max(0, Math.round(window.used_percent))),
        resetsAt: window.resets_at,
      })),
    };
  };
  const pools = reply.groups.map(({ name, provider, mode, members, paid_tail: paid }) => ({
    name,
    detail: [`${providerName(provider)} pool.`, MODES[mode ?? ''], takeover(paid)]
      .filter(Boolean)
      .join(' '),
    logins: [...members, ...paid].map(({ profile }) => login(profile)),
  }));
  const pooled = new Set(pools.flatMap(({ logins }) => logins.map(({ name }) => name)));
  const single = reply.profiles
    .filter(({ name }) => !pooled.has(name))
    .map(({ name, provider }) => ({
      name,
      detail: `${providerName(provider)}. Used directly.`,
      logins: [login(name)],
    }));
  return [...pools, ...single];
}

/** "Per 5 h", "Per week". */
function windowName({ name, minutes }: { name: string | null; minutes: number | null }): string {
  if (minutes === null) return spaced(name ?? 'Limit');
  return `Per ${PERIODS[minutes] ?? duration(minutes * 60)}`;
}
const PERIODS: Record<number, string> = { 60: 'hour', 1440: 'day', 10080: 'week' };
