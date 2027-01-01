import { agentRow, loginsReply } from '@/api/schema';
import { agentOf } from '@/live/workspace';
import { describe, expect, it } from 'vitest';
import { poolsOf } from './limits';

const agent = (id: string, auth: string) => agentOf(agentRow.parse({ id, auth }), 'mac');

const record = (
  updated: number,
  state: string,
  reason: string | null,
  until: number | null = null,
) => ({
  state,
  reason,
  until,
  updated_at: updated,
});

describe('login pools', () => {
  const reply = loginsReply.parse({
    profiles: [
      { name: 'team', provider: 'codex' },
      {
        name: 'main',
        provider: 'codex',
        availability: [{ state: 'unavailable', reason: 'usage_limit', until: 9, updated_at: 1 }],
      },
      { name: 'solo', provider: 'new_provider' },
    ],
    groups: [
      {
        name: 'pool',
        provider: 'codex',
        mode: 'balanced',
        members: [{ profile: 'team' }, { profile: 'main' }],
      },
    ],
    usage: [
      {
        auth: 'team',
        observed_at: 5,
        windows: [
          { name: 'five_hour', used_percent: 41.6, minutes: 300, resets_at: 7 },
          { name: 'weekly', used_percent: 140, minutes: 10_080 },
          { name: 'extra_usage', used_percent: 0 },
        ],
      },
    ],
  });
  const pools = poolsOf(reply, [agent('a', 'team'), agent('b', 'solo')], 5);

  it('hold their logins; others stand alone', () => {
    expect(pools.map(({ name, logins }) => [name, logins.map((login) => login.name)])).toEqual([
      ['pool', ['team', 'main']],
      ['solo', ['solo']],
    ]);
    expect(pools[0]?.detail).toBe('Codex pool. New agents go to the login with the most room.');
    expect(pools[1]?.detail).toBe('New provider. Used directly.');
    expect(pools[1]?.logins[0]?.agents).toHaveLength(1);
  });

  it('name the logins that are paid by use, last', () => {
    const [pool] = poolsOf(
      loginsReply.parse({
        profiles: [{ name: 'team' }, { name: 'paid' }],
        groups: [
          {
            name: 'pool',
            provider: 'codex',
            mode: 'ordered',
            members: [{ profile: 'team' }],
            paid_tail: [{ profile: 'paid' }],
          },
        ],
        usage: [],
      }),
      [],
      5,
    );
    expect(pool?.logins.map(({ name }) => name)).toEqual(['team', 'paid']);
    expect(pool?.detail).toMatch(/When no other login can be used, paid can take over\.$/);
  });

  it.each([
    ['is fine when nothing is known', [], null],
    [
      'needs a new sign-in',
      [record(1, 'unavailable', 'authentication')],
      { why: 'sign-in', until: null },
    ],
    [
      'was signed in again since',
      [record(2, 'available', null), record(1, 'unavailable', 'authentication')],
      null,
    ],
    ['has a limit', [record(1, 'limited', 'usage_limit', 9)], { why: 'limit', until: 9 }],
    ['has a limit that is over', [record(1, 'limited', 'usage_limit', 5)], null],
    [
      'has a limit without an end',
      [record(1, 'limited', 'usage_limit')],
      { why: 'limit', until: null },
    ],
  ])('say when a login %s', (_, availability, blocked) => {
    const [pool] = poolsOf(
      loginsReply.parse({ profiles: [{ name: 'main', availability }], groups: [], usage: [] }),
      [],
      5,
    );
    expect(pool?.logins[0]?.blocked).toEqual(blocked);
  });

  it('say what is used up and until when', () => {
    const [team, main] = pools[0]?.logins ?? [];
    expect(team).toMatchObject({ blocked: null, observedAt: 5 });
    expect(team?.limits).toEqual([
      { label: 'Per 5 h', percent: 42, resetsAt: 7 },
      { label: 'Per week', percent: 100, resetsAt: null },
      { label: 'Extra usage', percent: 0, resetsAt: null },
    ]);
    expect(main).toMatchObject({ blocked: { until: 9 }, limits: [] });
  });
});
