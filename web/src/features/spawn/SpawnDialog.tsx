import { ApiError, describe } from '@shared/api/errors';
import { useSession, useWorkspace } from '@/live/hooks';
import { useServices } from '@/live/services';
import { useCommand } from '@/live/use-command';
import { onMachine } from '@/lib/machines';
import { ActionDialog } from '@shared/ui/Dialog';
import { Choices, Field, TextArea, TextField, useErrorFocus, type Choice } from '@shared/ui/Field';
import { useQuery } from '@tanstack/react-query';
import { useMemo, useState } from 'react';
import {
  commandOf,
  edit,
  inputOf,
  missingFrom,
  optionsFor,
  SANDBOXES,
  settle,
  type DraftErrors,
  type Edits,
} from './draft';
import styles from './SpawnDialog.module.css';

interface Props {
  /** Preselected, when a cell next to it was picked. */
  machine?: string | undefined;
  onClose: () => void;
  onStarted: (agent: string, machine: string) => void;
}

export function SpawnDialog({ machine, onClose, onStarted }: Props) {
  const form = useSpawnForm(machine, onStarted);
  const { draft, change, shown: errors, running, problem } = form;
  const element = useErrorFocus(form.errors);
  return (
    <ActionDialog
      ref={element}
      title="New agent"
      action={running ? 'Starting…' : 'Start agent'}
      disabled={running}
      problem={problem}
      onAction={form.submit}
      onClose={onClose}
    >
      <TextArea
        label="What should it do?"
        rows={3}
        autoFocus
        value={draft.task}
        error={errors.task}
        onChange={(event) => change({ task: event.target.value })}
      />
      <Where form={form} />
      <Role form={form} />
      <div className={styles.pair}>
        <TextField
          label="Name (optional)"
          autoComplete="off"
          value={draft.name}
          error={errors.name}
          onChange={(event) => change({ name: event.target.value })}
        />
        {form.here && <Login form={form} />}
      </div>
      <Choices
        legend="What may it change?"
        choices={SANDBOXES}
        value={draft.sandbox}
        error={errors.sandbox}
        onChange={(sandbox) => change({ sandbox })}
      />
    </ActionDialog>
  );
}

function useSpawnForm(preselected: string | undefined, onStarted: Props['onStarted']) {
  const { api } = useServices();
  const { machines } = useWorkspace();
  const session = useSession();
  const choices = useQuery({ queryKey: ['choices'], queryFn: () => api.choices() });
  const { run, running, error, reset } = useCommand();
  const supply = { machines, choices: choices.data, directory: session.data?.directory };
  const [edits, setEdits] = useState(() =>
    edit({}, preselected === undefined ? {} : { machine: preselected }, supply),
  );
  const [missing, setMissing] = useState<DraftErrors>({});

  const options = optionsFor(edits, supply);
  const { draft, here, gone } = options;
  const settled = settle(edits, options);
  if (settled !== edits) setEdits(settled);

  const rejected = error instanceof ApiError ? inputOf(error.field) : null;
  const failed = (rejected ? null : error) ?? choices.error;
  const errors = useMemo(
    () => (rejected ? { ...missing, [rejected]: describe(error) } : missing),
    [error, missing, rejected],
  );
  return {
    ...options,
    running,
    /** What to correct; each new set of these moves the focus. */
    errors,
    shown: { ...errors, ...gone },
    problem: failed && describe(failed),
    change: (next: Edits) => {
      setEdits(edit(edits, next, supply));
      setMissing({});
      // What was sent is still on its way, whatever the form says by now.
      if (!running) reset();
    },
    submit: () => {
      const gaps = missingFrom(options);
      setMissing(gaps);
      if (Object.keys(gaps).length > 0) return;
      run(commandOf(draft, here), ({ agent_id: agent }) => {
        if (agent) onStarted(agent, draft.machine);
      });
    },
  };
}
type Form = ReturnType<typeof useSpawnForm>;

function Where({ form }: { form: Form }) {
  const { draft, change, shown: errors, machines, here, projects } = form;
  const choice = machines.length > 1 || errors.machine !== undefined;
  return (
    <div className={choice ? styles.pair : undefined}>
      {choice && (
        <Select
          label="Machine"
          value={draft.machine}
          error={errors.machine}
          options={machines.map(({ name }) => ({ value: name, label: name }))}
          onChange={(machine) => change({ machine })}
        />
      )}
      {here ? (
        <TextField
          label="Directory"
          autoComplete="off"
          spellCheck={false}
          value={draft.directory}
          error={errors.directory}
          onChange={(event) => change({ directory: event.target.value })}
        />
      ) : (
        <Select
          label="Project"
          value={draft.project}
          error={errors.project}
          hint={projects.length === 0 ? `No projects ${onMachine(draft.machine)}.` : undefined}
          options={projects.map((name) => ({ value: name, label: name }))}
          onChange={(project) => change({ project })}
        />
      )}
    </div>
  );
}

/** More roles than this are easier to find in a list. */
const CARDS = 6;

function Role({ form }: { form: Form }) {
  const { draft, change, shown: errors, roles } = form;
  if (roles.length === 0 && draft.role === '') return null;
  const shared = { value: draft.role, error: errors.role };
  const onChange = (role: string) => change({ role });
  if (roles.length <= CARDS) {
    return <Choices legend="Role" choices={roles} {...shared} onChange={onChange} />;
  }
  return <Select label="Role" options={roles} {...shared} onChange={onChange} />;
}

function Login({ form }: { form: Form }) {
  const { draft, change, shown: errors, logins } = form;
  const none = { value: '', label: draft.role ? 'As the role says' : 'Choose a login' };
  return (
    <>
      <Select
        label="Login"
        value={draft.login}
        error={errors.login}
        options={[none, ...logins.map((name) => ({ value: name, label: name }))]}
        onChange={(login) => change({ login })}
      />
      <TextField
        label="Model (optional)"
        autoComplete="off"
        spellCheck={false}
        value={draft.model}
        error={errors.model}
        onChange={(event) => change({ model: event.target.value })}
      />
    </>
  );
}

interface SelectProps {
  label: string;
  value: string;
  options: Choice<string>[];
  error?: string | undefined;
  hint?: string | undefined;
  onChange: (value: string) => void;
}

function Select({ label, value, options, error, hint, onChange }: SelectProps) {
  // A choice that is not offered any more still shows as what it is.
  const known = value === '' || options.some((option) => option.value === value);
  const all = known ? options : [{ value, label: value }, ...options];
  return (
    <Field label={label} error={error} hint={hint}>
      {(control) => (
        <select {...control} value={value} onChange={(event) => onChange(event.target.value)}>
          {all.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
      )}
    </Field>
  );
}
