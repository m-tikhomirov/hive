import { spawnChoices } from '@/api/schema';
import type { Machine } from '@/live/workspace';
import { describe, expect, it } from 'vitest';
import {
  commandOf,
  edit,
  inputOf,
  missingFrom,
  optionsFor,
  settle,
  type Edits,
  type Supply,
} from './draft';

const machine = (name: string, values: Partial<Machine> = {}): Machine => ({
  name,
  local: false,
  online: true,
  observedAt: null,
  projects: null,
  combs: [],
  ...values,
});
const machines = [
  machine('mac', { local: true }),
  machine('studio', {
    projects: [
      { name: 'api', roles: ['reviewer'] },
      { name: 'web', roles: [] },
    ],
  }),
  machine('lab', { online: false }),
];
const supply: Supply = {
  machines,
  choices: spawnChoices.parse({
    roles: [{ name: 'lead' }],
    profiles: [{ name: 'main' }],
    groups: [{ name: 'pool' }],
  }),
  directory: '/work',
};
const change = (name: string, values: Partial<Machine>): Supply => ({
  ...supply,
  machines: machines.map((one) => (one.name === name ? { ...one, ...values } : one)),
});

describe('a new agent', () => {
  it('starts here, in the directory Hive was opened in', () => {
    const { draft, here, roles, logins, machines: offered } = optionsFor({}, supply);
    expect(here).toBe(true);
    expect(draft).toMatchObject({ machine: 'mac', directory: '/work', role: 'lead' });
    expect(roles.map(({ value }) => value)).toEqual(['lead', '']);
    expect(logins).toEqual(['pool', 'main']);
    expect(offered.map(({ name }) => name)).toEqual(['mac', 'studio']);
  });

  it('never goes to another machine than the one that was chosen', () => {
    const edits = settle(
      { machine: 'studio', task: 'Go' },
      optionsFor({ machine: 'studio' }, supply),
    );
    for (const gone of [
      change('studio', { online: false }),
      { ...supply, machines: [machines[0]!] },
    ]) {
      const options = optionsFor(edits, gone);
      expect(options).toMatchObject({ here: false, draft: { machine: 'studio', project: 'api' } });
      expect(missingFrom(options).machine).toMatch(/^studio is offline/);
    }
    expect(missingFrom(optionsFor(edits, supply))).toEqual({});
  });

  it('never gets another project or role than the ones that were shown', () => {
    const edits = settle({ machine: 'studio' }, optionsFor({ machine: 'studio' }, supply));
    expect(edits).toEqual({ machine: 'studio', project: 'api', role: 'reviewer' });
    const without = change('studio', { projects: [{ name: 'web', roles: [] }] });
    expect(missingFrom(optionsFor(edits, without)).project).toMatch(/no project api any more/);
    const roleless = change('studio', { projects: [{ name: 'api', roles: ['lead'] }] });
    expect(missingFrom(optionsFor(edits, roleless)).role).toMatch(/no role Reviewer any more/);
  });

  it('starts over with what depends on a new choice, where it has to', () => {
    const here = settle({ task: 'Go' }, optionsFor({}, supply));
    expect(here).toEqual({ task: 'Go', role: 'lead' });
    const there = edit(here, { machine: 'studio' }, supply);
    expect(there).toEqual({ task: 'Go', machine: 'studio' });
    expect(optionsFor(there, supply).draft).toMatchObject({ project: 'api', role: 'reviewer' });
    const back = edit({ ...there, project: 'api', role: 'reviewer' }, { machine: 'mac' }, supply);
    expect(optionsFor(back, supply)).toMatchObject({ here: true, draft: { role: 'lead' } });
    const web = edit({ machine: 'studio', role: 'reviewer' }, { project: 'web' }, supply);
    expect(web).toEqual({ machine: 'studio', project: 'web' });
  });

  it('always has a role on another machine, where nothing starts without one', () => {
    const there = edit({ task: 'Go', role: '', login: 'main' }, { machine: 'studio' }, supply);
    const options = optionsFor(there, supply);
    expect(missingFrom(options)).toEqual({});
    expect(commandOf(options.draft, false)).toMatchObject({ node: 'studio', role: 'reviewer' });
    const none = optionsFor({ ...there, role: '' }, supply);
    expect(missingFrom(none)).toEqual({ role: 'Choose a role.' });
    const web = optionsFor(edit(there, { project: 'web' }, supply), supply);
    expect(missingFrom(web).project).toMatch(/^No role may work on web/);
  });

  it('needs a task, a place, and a login when no role brings one', () => {
    const missing = (edits: Edits, from: Supply) =>
      Object.keys(missingFrom(optionsFor(edits, from)));
    const nowhere = { ...supply, directory: '' };
    expect(missing({ role: '' }, nowhere)).toEqual(['task', 'directory', 'login']);
    expect(missing({ task: 'Go' }, nowhere)).toEqual(['directory']);
    const empty = change('studio', { projects: [] });
    expect(missing({ machine: 'studio' }, empty)).toEqual(['task', 'project']);
  });

  it('becomes a command with only what was filled in', () => {
    const local = optionsFor({ task: ' Go ', login: 'pool' }, supply).draft;
    expect(commandOf(local, true)).toEqual({
      op: 'spawn',
      body: 'Go',
      role: 'lead',
      cwd: '/work',
      auth: 'pool',
    });
    const edits = { task: 'Go', machine: 'studio', name: 'Wren', login: 'pool', model: 'm' };
    const remote = optionsFor(edits, supply).draft;
    expect(commandOf(remote, false)).toEqual({
      op: 'spawn',
      body: 'Go',
      name: 'Wren',
      role: 'reviewer',
      node: 'studio',
      project: 'api',
    });
  });

  it('shows a refusal at the input it is about', () => {
    expect(inputOf('/cwd')).toBe('directory');
    expect([inputOf('/elsewhere'), inputOf(null)]).toEqual([null, null]);
  });
});
