/** The form an agent attached to its question, and the answer built from it. */
import type { FormFieldSchema, FormSchema } from '@/api/schema';
import { spaced } from '@shared/lib/words';
import type { Choice } from '@shared/ui/Field';

/** Null is a choice that nobody has made, because the empty text can be one of the choices. */
export type FormValue = string | boolean | string[] | null;
export type FormValues = Record<string, FormValue>;
export type Kind = 'choice' | 'choices' | 'yes-no' | 'number' | 'text';

export interface FormField {
  name: string;
  label: string;
  hint: string | undefined;
  required: boolean;
  kind: Kind;
  choices: Choice<string>[];
  schema: FormFieldSchema;
}

export function fieldsOf(schema: FormSchema): FormField[] {
  const required = new Set(schema.required);
  return Object.entries(schema.properties)
    .map(([name, field]) => ({
      name,
      label: worded(field.title, spaced(name)),
      hint: field.description ?? undefined,
      required: required.has(name),
      kind: kindOf(field),
      choices: choicesOf(field),
      schema: field,
    }))
    .toSorted((a, b) => Number(b.required) - Number(a.required));
}

function kindOf(field: FormFieldSchema): Kind {
  if (field.type === 'array') return 'choices';
  if (field.type === 'boolean') return 'yes-no';
  if (field.type === 'number' || field.type === 'integer') return 'number';
  return field.oneOf?.length || field.enum?.length ? 'choice' : 'text';
}

const EMPTY_CHOICE = 'Leave empty';

function choicesOf({ items, ...field }: FormFieldSchema): Choice<string>[] {
  const labeled = field.oneOf ?? items?.anyOf;
  const choices =
    labeled?.map(({ const: value, title }) => ({ value, title })) ??
    (field.enum ?? items?.enum ?? []).map((value) => ({ value, title: null }));
  return distinct(
    choices.map(({ value, title }) => ({ value, label: worded(title, value, EMPTY_CHOICE) })),
  );
}

/** What a label looks like after the browser hides characters and collapses spaces. */
const displayed = (label: string): string =>
  label.normalize().replace(/\s/g, ' ').replace(/\p{C}/gu, '').replace(/ +/g, ' ').trim();

/** Choices that look the same also show their values, which always differ. */
function distinct(choices: Choice<string>[]): Choice<string>[] {
  const looks = choices.map(({ label }) => displayed(label));
  const named = choices.map((choice) => {
    const label = displayed(choice.label);
    const alike = looks.indexOf(label) !== looks.lastIndexOf(label);
    const hidden = label === EMPTY_CHOICE && choice.value !== '' && !displayed(choice.value);
    return alike || hidden ? { ...choice, label: `${label}: “${visible(choice.value)}”` } : choice;
  });
  // A literal label may match a generated one, even the marks for hidden characters.
  if (new Set(named.map(({ label }) => displayed(label))).size === named.length) return named;
  return named.map((choice, index) => ({ ...choice, label: `${index + 1}. ${choice.label}` }));
}

/** A text with marks for the spaces and characters that nobody sees on a page. */
const visible = (text: string): string =>
  text
    .replace(/^ +| +$| {2,}/g, (spaces) => '␣'.repeat(spaces.length))
    .replace(/[^\S ]|\p{C}/gu, (hidden) => `\\u{${(hidden.codePointAt(0) ?? 0).toString(16)}}`);

/** The first of these that a person can read. */
const worded = (...labels: (string | null | undefined)[]): string =>
  labels.find((label) => label && displayed(label)) ?? '';

/** What the form shows at first: the agent's suggestions. */
export function initialValues(fields: FormField[]): FormValues {
  const entries = fields.map(({ name, kind, schema }): [string, FormValue] => {
    const suggested = schema.default;
    if (kind === 'choices') return [name, Array.isArray(suggested) ? suggested.map(String) : []];
    if (kind === 'yes-no') return [name, suggested === true];
    if (kind === 'choice') return [name, typeof suggested === 'string' ? suggested : null];
    // A larger number has lost digits on its way here, so it is not what was suggested.
    const exact = typeof suggested === 'number' && Math.abs(suggested) <= Number.MAX_SAFE_INTEGER;
    return [name, typeof suggested === 'string' || exact ? String(suggested) : ''];
  });
  return Object.fromEntries(entries);
}

export type Answered =
  { ok: true; content: Record<string, unknown> } | { ok: false; errors: Record<string, string> };

/** The values as Hive expects them. Optional fields left empty are not sent. */
export function answerOf(fields: FormField[], values: FormValues): Answered {
  const content: Record<string, unknown> = {};
  const errors: Record<string, string> = {};
  for (const field of fields) {
    const entered = values[field.name] ?? null;
    const value = field.kind === 'number' && typeof entered === 'string' ? entered.trim() : entered;
    const error = problemWith(field, value);
    if (error) errors[field.name] = error;
    else if (!isEmpty(field, value))
      content[field.name] = field.kind === 'number' ? Number(value) : value;
    else if (field.required) content[field.name] = value;
  }
  return Object.keys(errors).length > 0 ? { ok: false, errors } : { ok: true, content };
}

const isEmpty = ({ kind }: FormField, value: FormValue) =>
  value === null ||
  (value === '' && kind !== 'choice') ||
  (Array.isArray(value) && value.length === 0);

function problemWith(field: FormField, value: FormValue): string | null {
  const { kind, required, schema } = field;
  if (Array.isArray(value))
    return value.length > 0 || required ? countProblem(schema, value) : null;
  if (isEmpty(field, value)) return required ? 'Needs an answer.' : null;
  if (typeof value !== 'string') return null;
  return kind === 'number' ? numberProblem(schema, value) : textProblem(schema, value);
}

function numberProblem(schema: FormFieldSchema, entered: string): string | null {
  const value = Number(entered);
  if (!NUMBER.test(entered) || !Number.isFinite(value)) return 'Enter a number.';
  if (schema.type === 'integer' && !Number.isInteger(value)) return 'Enter a whole number.';
  if (digitsOf(entered) !== digitsOf(String(value)))
    return 'This number has too many digits to be sent exactly.';
  if (schema.minimum !== undefined && value < schema.minimum) return `At least ${schema.minimum}.`;
  if (schema.maximum !== undefined && value > schema.maximum) return `At most ${schema.maximum}.`;
  return null;
}

const NUMBER = /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i;

/** A number in one spelling, to tell whether two spellings mean the same. */
function digitsOf(number: string): string {
  const [, sign, whole = '', part = '', exponent = '0'] =
    /^([+-]?)(\d*)\.?(\d*)(?:e([+-]?\d+))?$/i.exec(number) ?? [];
  const digits = (whole + part).replace(/^0+/, '');
  const significant = digits.replace(/0+$/, '');
  const place = Number(exponent) - part.length + digits.length - significant.length;
  return significant === '' ? '0' : `${sign === '-' ? '-' : ''}${significant}e${place}`;
}

function countProblem(schema: FormFieldSchema, { length }: string[]): string | null {
  if (length < (schema.minItems ?? 0)) return `Pick at least ${schema.minItems}.`;
  if (length > (schema.maxItems ?? Infinity)) return `Pick at most ${schema.maxItems}.`;
  return null;
}

function textProblem(schema: FormFieldSchema, value: string): string | null {
  // Hive counts code points.
  const { length } = Array.from(value);
  if (length < (schema.minLength ?? 0)) return `At least ${schema.minLength} characters.`;
  if (length > (schema.maxLength ?? Infinity)) return `At most ${schema.maxLength} characters.`;
  const format = FORMATS[schema.format ?? ''];
  return format && !format.shape.test(value) ? format.problem : null;
}

/** Hive refuses a whole answer for one of these, without saying which field it was. */
const FORMATS: Record<string, { shape: RegExp; problem: string }> = {
  email: { shape: /@/, problem: 'Enter an email address.' },
  uri: {
    shape: /^[a-z][a-z\d+.-]*:([^\s<>"{}|^`\\%]|%[\da-f]{2})*$/i,
    problem: 'Enter a full address that starts with https:// or similar.',
  },
  date: { shape: /^\d{4}-\d\d-\d\d$/, problem: 'Enter a date as YYYY-MM-DD.' },
  'date-time': {
    shape: /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)$/i,
    problem: 'Enter a time as YYYY-MM-DDThh:mm:ssZ.',
  },
};

/** The only field of a question that one click can answer. */
export function quickField(fields: FormField[]): FormField | null {
  const [only, ...others] = fields;
  const quick = only?.kind === 'choice' && others.length === 0 && only.choices.length <= 4;
  // A choice to send must never look like the button that declines the question.
  return quick && !only.choices.some(({ label }) => /^decline$/i.test(displayed(label)))
    ? only
    : null;
}
