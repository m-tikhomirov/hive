import {
  useEffect,
  useId,
  useRef,
  type InputHTMLAttributes,
  type ReactNode,
  type RefObject,
  type TextareaHTMLAttributes,
} from 'react';
import styles from './Field.module.css';

/** What a labeled control needs so its hint and error are read out with it. */
export interface Labeling {
  id: string;
  className: string | undefined;
  'aria-invalid': boolean;
  'aria-describedby': string | undefined;
}

interface Props {
  label: string;
  hint?: string | undefined;
  error?: string | undefined;
  children: (control: Labeling) => ReactNode;
}

export function Field({ label, hint, error, children }: Props) {
  const id = useId();
  const about = `${id}-about`;
  const note = error ?? hint;
  const control: Labeling = {
    id,
    className: styles.control,
    'aria-invalid': Boolean(error),
    'aria-describedby': note ? about : undefined,
  };
  return (
    <div className={styles.field} data-invalid={error ? true : undefined}>
      <label htmlFor={id}>{label}</label>
      {children(control)}
      {note && (
        <p id={about} className={error ? styles.error : styles.hint}>
          {note}
        </p>
      )}
    </div>
  );
}

type Shared = Pick<Props, 'label' | 'hint' | 'error'>;

export function TextField({
  label,
  hint,
  error,
  ...input
}: Shared & InputHTMLAttributes<HTMLInputElement>) {
  return (
    <Field label={label} hint={hint} error={error}>
      {(control) => <input {...control} {...input} />}
    </Field>
  );
}

export function TextArea({
  label,
  hint,
  error,
  ...input
}: Shared & TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return (
    <Field label={label} hint={hint} error={error}>
      {(control) => <textarea {...control} {...input} />}
    </Field>
  );
}

export interface Choice<Value extends string> {
  value: Value;
  label: string;
  detail?: string | undefined;
}

interface ChoiceProps<Value extends string> {
  legend: string;
  choices: Choice<Value>[];
  value: Value | null;
  onChange: (value: Value) => void;
  hint?: string | undefined;
  error?: string | undefined;
}

/** One of a few options, each with room to explain itself. */
export function Choices<Value extends string>(props: ChoiceProps<Value>) {
  const { legend, choices, value, onChange, hint, error } = props;
  const name = useId();
  const about = `${name}-about`;
  const note = error ?? hint;
  return (
    <fieldset
      className={styles.field}
      data-invalid={error ? true : undefined}
      aria-describedby={note ? about : undefined}
    >
      <legend>{legend}</legend>
      <div className={styles.choices}>
        {choices.map((choice) => (
          <label key={choice.value} className={styles.choice}>
            <input
              type="radio"
              name={name}
              checked={value === choice.value}
              onChange={() => onChange(choice.value)}
            />
            <b>{choice.label}</b>
            {choice.detail}
          </label>
        ))}
      </div>
      {note && (
        <p id={about} className={error ? styles.error : styles.hint}>
          {note}
        </p>
      )}
    </fieldset>
  );
}

/** For a form: each new set of errors moves the focus to the first wrong field. */
export function useErrorFocus(errors: object): RefObject<HTMLFormElement | null> {
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    form.current
      ?.querySelector<HTMLElement>('[data-invalid] :is(input, select, textarea)')
      ?.focus();
  }, [errors]);
  return form;
}
