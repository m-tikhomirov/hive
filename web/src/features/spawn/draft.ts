/** What the new-agent form holds, and the command it turns into. */
import type { Sandbox, SpawnCommand } from '@/api/commands';
import type { SpawnChoices } from '@/api/schema';
import type { Machine, Project } from '@/live/workspace';
import { spaced } from '@shared/lib/words';
import type { Choice } from '@shared/ui/Field';

export interface Draft {
  task: string;
  name: string;
  /** Empty for none. */
  role: string;
  machine: string;
  directory: string;
  project: string;
  /** Empty to let the role decide; the same for the two below. */
  login: string;
  model: string;
  sandbox: Sandbox | '';
}
export type DraftErrors = Partial<Record<keyof Draft, string>>;

export const SANDBOXES: Choice<Draft['sandbox']>[] = [
  { value: '', label: 'Standard', detail: 'As the role or project says' },
  { value: 'read-only', label: 'Read only', detail: 'Looks, changes nothing' },
  { value: 'workspace-write', label: 'Can edit', detail: 'Changes files in its directory' },
  { value: 'full-access', label: 'Full access', detail: 'No limits on this account' },
];

/** What the person chose so far. Without a machine, it is this computer. */
export type Edits = Partial<Draft>;

/** What Hive has to offer right now, which can change while the form is open. */
export interface Supply {
  machines: Machine[];
  choices?: SpawnChoices | undefined;
  directory?: string | undefined;
}

/** What can be chosen, and what is chosen with everything filled in. */
export interface Options {
  draft: Draft;
  /** Whether the agent starts on this computer. */
  here: boolean;
  machines: Machine[];
  projects: string[];
  roles: Choice<string>[];
  logins: string[];
  /** What was chosen, but cannot be had any more. */
  gone: DraftErrors;
}

const EMPTY: Draft = {
  task: '',
  name: '',
  role: '',
  machine: '',
  directory: '',
  project: '',
  login: '',
  model: '',
  sandbox: '',
};
const NO_CHOICES: SpawnChoices = { roles: [], profiles: [], groups: [] };

/** Complete what was chosen. Nothing ever takes the place of a choice, also when it is gone. */
export function optionsFor(edits: Edits, supply: Supply): Options {
  const { machines, choices = NO_CHOICES, directory = '' } = supply;
  const { here, machine, online, projects } = placeOf(edits.machine, machines);
  const [first = EMPTY.project] = namesOf(projects);
  const { project = first } = edits;
  const roles = here ? [...rolesOf(choices.roles), NO_ROLE] : rolesOf(rolesIn(projects, project));
  const [{ value: role } = NO_ROLE] = roles;
  const draft: Draft = { ...EMPTY, directory, role, ...edits, machine, project };
  const options = {
    draft,
    here,
    machines: machines.filter((other) => other.online),
    projects: namesOf(projects),
    roles,
    logins: namesOf([...choices.groups, ...choices.profiles]),
  };
  return { ...options, gone: online ? goneFrom(options) : { machine: offline(machine) } };
}

/** The chosen machine, or this computer. One that left the mesh is offline too. */
function placeOf(chosen: string | undefined, machines: Machine[]) {
  const machine = machines.find(({ name, local }) =>
    chosen === undefined ? local : name === chosen,
  );
  const here = machine?.local ?? chosen === undefined;
  return {
    here,
    machine: machine?.name ?? chosen ?? '',
    online: machine?.online ?? here,
    projects: machine?.projects ?? [],
  };
}

const offline = (machine: string) =>
  `${machine} is offline. Choose another machine, or wait for it.`;

function goneFrom({ draft, here, projects, roles }: Omit<Options, 'gone'>): DraftErrors {
  const { project, role } = draft;
  if (!here && project !== '' && !projects.includes(project))
    return { project: `There is no project ${project} any more. Choose another one.` };
  if (role !== '' && roles.every(({ value }) => value !== role))
    return { role: `There is no role ${spaced(role)} any more. Choose another one.` };
  return {};
}

/** Choose something. What depends on it starts over, unless it can stay as it is. */
export function edit(edits: Edits, change: Edits, supply: Supply): Edits {
  const next = { ...edits, ...change };
  if (supply.machines.some(({ name, local }) => local && name === next.machine))
    delete next.machine;
  if (change.machine === undefined && change.project === undefined) return next;
  if (optionsFor(next, supply).gone.project) delete next.project;
  const { here, gone } = optionsFor(next, supply);
  if (gone.role || (!here && next.role === '')) delete next.role;
  return next;
}

/**
 * Turn what the form filled in by itself into choices, so that they stay what the person
 * has seen. Returns the same edits when there is nothing to add.
 */
export function settle(edits: Edits, { draft }: Options): Edits {
  const project = edits.project ?? draft.project;
  const role = edits.role ?? draft.role;
  const next = { ...edits, ...(project && { project }), ...(role && { role }) };
  return next.project === edits.project && next.role === edits.role ? edits : next;
}

const namesOf = (items: { name: string }[]): string[] => items.map(({ name }) => name);

const NO_ROLE: Choice<string> = { value: '', label: 'No role' };
const rolesOf = (roles: { name: string }[]): Choice<string>[] =>
  roles.map(({ name }) => ({ value: name, label: spaced(name) }));

const rolesIn = (projects: Project[], name: string): { name: string }[] =>
  (projects.find((project) => project.name === name)?.roles ?? []).map((role) => ({ name: role }));

/** What keeps this from being sent. Hive itself checks the values. */
export function missingFrom({ draft, here, gone, roles }: Options): DraftErrors {
  const errors: DraftErrors = { ...gone };
  const need = (input: keyof Draft, error: string) => {
    if (draft[input].trim() === '') errors[input] ??= error;
  };
  need('task', 'Say what it should do.');
  if (here) {
    need('directory', 'Choose where it works.');
    if (draft.role === '') need('login', 'Needed without a role.');
    return errors;
  }
  need('project', 'Choose a project.');
  // Another machine only starts agents in the roles that it lists for a project.
  if (roles.length > 0) need('role', 'Choose a role.');
  else errors.project ??= `No role may work on ${draft.project}. Choose another project.`;
  return errors;
}

export function commandOf(draft: Draft, here: boolean): SpawnCommand {
  const place = here
    ? { cwd: draft.directory.trim(), auth: draft.login, model: draft.model.trim() }
    : { node: draft.machine, project: draft.project };
  const optional = { name: draft.name.trim(), role: draft.role, sandbox: draft.sandbox, ...place };
  const given = Object.entries(optional).filter(([, value]) => value !== '');
  return { op: 'spawn', body: draft.task.trim(), ...Object.fromEntries(given) };
}

const INPUTS: Record<string, keyof Draft> = {
  '/body': 'task',
  '/name': 'name',
  '/role': 'role',
  '/node': 'machine',
  '/cwd': 'directory',
  '/project': 'project',
  '/auth': 'login',
  '/model': 'model',
  '/sandbox': 'sandbox',
};

/** The input that Hive rejected, if it is on the form. */
export const inputOf = (field: string | null): keyof Draft | null => INPUTS[field ?? ''] ?? null;
