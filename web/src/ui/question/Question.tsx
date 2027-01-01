import type { Answer } from '@/api/commands';
import type { Approval } from '@/api/schema';
import { useCommand } from '@/live/use-command';
import { Button } from '@shared/ui/Button';
import { Choices, Field, TextArea, TextField, useErrorFocus } from '@shared/ui/Field';
import { Markdown } from '@shared/ui/Markdown';
import { ErrorLine } from '@shared/ui/Page';
import { useMemo, useState, type ChangeEvent } from 'react';
import {
  answerOf,
  fieldsOf,
  initialValues,
  quickField,
  type FormField,
  type FormValue,
} from './form';
import styles from './Question.module.css';

/** An agent's open question, with everything needed to answer it. */
export function Question({ approval }: { approval: Approval }) {
  const { run, running, error } = useCommand();
  const fields = useMemo(() => (approval.schema ? fieldsOf(approval.schema) : []), [approval]);
  const [values, setValues] = useState(() => initialValues(fields));
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [done, setDone] = useState(false);
  const form = useErrorFocus(errors);

  const respond = (action: Answer, content?: Record<string, unknown>) => {
    const command = { op: 'respond', approval_id: approval.id, action } as const;
    run(content ? { ...command, content } : command, () => setDone(true));
  };
  const accept = () => {
    const answer = answerOf(fields, values);
    setErrors(answer.ok ? {} : answer.errors);
    if (answer.ok) respond('accept', approval.schema ? answer.content : undefined);
  };
  const busy = running || done;
  const quick = quickField(fields);
  return (
    <form
      ref={form}
      className={styles.question}
      aria-label={approval.title ?? 'Question'}
      noValidate
      onSubmit={(event) => {
        event.preventDefault();
        accept();
      }}
    >
      {approval.title && <h3>{approval.title}</h3>}
      {approval.message && <Markdown text={approval.message} />}
      {approval.destructive && <p className={styles.warning}>This can't be undone.</p>}
      {!quick &&
        fields.map((field) => (
          <FieldInput
            key={field.name}
            field={field}
            value={values[field.name] ?? null}
            error={errors[field.name]}
            onChange={(value) => setValues({ ...values, [field.name]: value })}
          />
        ))}
      {quick?.hint && <p>{quick.hint}</p>}
      <div className={styles.actions}>
        {quick ? (
          quick.choices.map(({ value, label }) => (
            <Button
              key={value}
              primary={value === values[quick.name]}
              disabled={busy}
              onClick={() => respond('accept', { [quick.name]: value })}
            >
              {label}
            </Button>
          ))
        ) : (
          <Button primary type="submit" disabled={busy}>
            {approval.schema ? 'Send answer' : 'Accept'}
          </Button>
        )}
        <Button disabled={busy} onClick={() => respond('decline')}>
          Decline
        </Button>
      </div>
      {done && <p role="status">Answer sent.</p>}
      <ErrorLine error={error} />
    </form>
  );
}

interface InputProps {
  field: FormField;
  value: FormValue;
  error: string | undefined;
  onChange: (value: FormValue) => void;
}

function FieldInput({ field, value, error, onChange }: InputProps) {
  const label = field.required ? field.label : `${field.label} (optional)`;
  const text = typeof value === 'string' ? value : '';
  const typed = {
    label,
    hint: field.hint,
    error,
    value: text,
    onChange: (event: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) =>
      onChange(event.target.value),
  };
  switch (field.kind) {
    case 'choice':
      return (
        <Choices
          legend={label}
          choices={field.choices}
          value={typeof value === 'string' ? value : null}
          onChange={onChange}
          hint={field.hint}
          error={error}
        />
      );
    case 'choices':
      return <ManyChoices {...{ field, label, value, error, onChange }} />;
    case 'yes-no':
      return (
        <label className={styles.check}>
          <input
            type="checkbox"
            checked={value === true}
            onChange={(event) => onChange(event.target.checked)}
          />
          <span>
            {field.label}
            {field.hint && <small>{field.hint}</small>}
          </span>
        </label>
      );
    case 'number':
      return (
        <TextField {...typed} inputMode={field.schema.type === 'integer' ? 'numeric' : 'decimal'} />
      );
    case 'text':
      return field.schema.format ? (
        <TextField {...typed} type={INPUT_TYPES[field.schema.format] ?? 'text'} />
      ) : (
        <TextArea {...typed} rows={2} />
      );
  }
}

const INPUT_TYPES: Record<string, string> = { email: 'email', uri: 'url', date: 'date' };

type ManyProps = InputProps & { label: string };

function ManyChoices({ field, label, value, error, onChange }: ManyProps) {
  const picked = Array.isArray(value) ? value : [];
  const toggle = (choice: string, on: boolean) =>
    onChange(on ? [...picked, choice] : picked.filter((other) => other !== choice));
  return (
    <Field label={label} hint={field.hint} error={error}>
      {({ id, 'aria-describedby': about }) => (
        <div id={id} role="group" aria-label={label} aria-describedby={about}>
          {field.choices.map((choice) => (
            <label key={choice.value} className={styles.check}>
              <input
                type="checkbox"
                checked={picked.includes(choice.value)}
                onChange={(event) => toggle(choice.value, event.target.checked)}
              />
              {choice.label}
            </label>
          ))}
        </div>
      )}
    </Field>
  );
}
