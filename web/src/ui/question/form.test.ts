import { formSchema } from '@/api/schema';
import { describe, expect, it } from 'vitest';
import { answerOf, fieldsOf, initialValues, quickField } from './form';

const fields = (properties: object, required: string[] = []) =>
  fieldsOf(formSchema.parse({ properties, required }));
const errorOf = (property: object, value: string | string[], required = true) => {
  const answer = answerOf(fields({ x: property }, required ? ['x'] : []), { x: value });
  return answer.ok ? null : answer.errors.x;
};

const TOO_LONG = 'This number has too many digits to be sent exactly.';

describe('the form of a question', () => {
  it('starts with what the agent suggests, required fields first', () => {
    const form = fields(
      {
        note: { type: 'string', default: 'Fine' },
        count: { type: 'integer', default: 3 },
        sure: { type: 'boolean', default: true },
        where: { type: 'array', items: { enum: ['a', 'b'] }, default: ['b'] },
        when: { type: 'string', oneOf: [{ const: 'now', title: 'Right now' }] },
      },
      ['when'],
    );
    expect(form.map(({ name, kind }) => [name, kind])).toEqual([
      ['when', 'choice'],
      ['note', 'text'],
      ['count', 'number'],
      ['sure', 'yes-no'],
      ['where', 'choices'],
    ]);
    expect(form[0]?.choices).toEqual([{ value: 'now', label: 'Right now' }]);
    const values = initialValues(form);
    expect(values).toEqual({ when: null, note: 'Fine', count: '3', sure: true, where: ['b'] });
    expect(answerOf(form, { ...values, when: 'now', note: '' })).toEqual({
      ok: true,
      content: { when: 'now', count: 3, sure: true, where: ['b'] },
    });
  });

  it.each([
    [{ type: 'string' }, '', 'Needs an answer.'],
    [{ type: 'string', minLength: 3 }, 'ab', 'At least 3 characters.'],
    [{ type: 'string', maxLength: 1 }, '🐝', null],
    [{ type: 'string', maxLength: 1 }, 'ab', 'At most 1 characters.'],
    [{ type: 'number' }, 'many', 'Enter a number.'],
    [{ type: 'number' }, ' ', 'Needs an answer.'],
    [{ type: 'integer' }, ' 3 ', null],
    [{ type: 'integer' }, '1.5', 'Enter a whole number.'],
    [{ type: 'integer' }, '1e3', null],
    [{ type: 'integer' }, '0x10', 'Enter a number.'],
    [{ type: 'number' }, 'Infinity', 'Enter a number.'],
    [{ type: 'number' }, '1e999', 'Enter a number.'],
    [{ type: 'integer' }, '9007199254740991', null],
    [{ type: 'integer' }, '9007199254740993', TOO_LONG],
    [{ type: 'number' }, '0.12345678901234567890', TOO_LONG],
    [{ type: 'number' }, '1e-400', TOO_LONG],
    [{ type: 'number' }, '-0.10', null],
    [{ type: 'number' }, '+007.', null],
    [{ type: 'number' }, '.5', null],
    [{ type: 'number' }, '0', null],
    [{ type: 'number' }, '0.00', null],
    [{ type: 'integer' }, '1000000000000000000000', null],
    [{ type: 'number', minimum: 2 }, '1', 'At least 2.'],
    [{ type: 'number', maximum: 2 }, '3', 'At most 2.'],
    [{ type: 'string', format: 'email' }, 'me', 'Enter an email address.'],
    [{ type: 'string', format: 'email' }, 'me@example.com', null],
    [{ type: 'string', format: 'date' }, '15 June', 'Enter a date as YYYY-MM-DD.'],
    [
      { type: 'string', format: 'date-time' },
      '2026-06-15',
      'Enter a time as YYYY-MM-DDThh:mm:ssZ.',
    ],
    [{ type: 'string', format: 'date-time' }, '2026-06-15T12:00:00+02:00', null],
    [{ type: 'string', format: 'unknown' }, 'anything', null],
    [{ type: 'array', items: { enum: ['a'] }, minItems: 1 }, [], 'Pick at least 1.'],
    [{ type: 'array', items: { enum: ['a', 'b'] }, maxItems: 1 }, ['a', 'b'], 'Pick at most 1.'],
    [{ type: 'array', items: { enum: ['a'] } }, [], null],
  ])('checks %o with %o', (property, value, error) => {
    expect(errorOf(property, value)).toBe(error);
  });

  it('has a name for everything a person can pick', () => {
    const labels = (field: object) =>
      fields({ x: field }).map(({ label, choices }) => [label, ...choices.map((one) => one.label)]);
    expect(labels({ type: 'string', enum: ['', 'fast'] })).toEqual([['X', 'Leave empty', 'fast']]);
    const oneOf = [
      { const: '', title: ' ' },
      { const: 'slow', title: '' },
    ];
    expect(labels({ type: 'string', title: '', oneOf })).toEqual([['X', 'Leave empty', 'slow']]);
    expect(labels({ type: 'array', items: { enum: [''] } })).toEqual([['X', 'Leave empty']]);
  });

  it('tells choices apart that would look the same', () => {
    const labels = (field: object) => fields({ x: field })[0]?.choices.map(({ label }) => label);
    expect(labels({ type: 'string', enum: ['', 'Leave empty', 'fast'] })).toEqual([
      'Leave empty: “”',
      'Leave empty: “Leave empty”',
      'fast',
    ]);
    const oneOf = ['a', 'b', 'c'].map((value) => ({
      const: value,
      title: value === 'c' ? 'Slow' : 'Fast',
    }));
    expect(labels({ type: 'string', oneOf })).toEqual(['Fast: “a”', 'Fast: “b”', 'Slow']);
    // A page shows one space for many, and nothing for some characters.
    const spaces = labels({ type: 'string', enum: [' ', '  ', '\t'] });
    expect(spaces).toEqual(['Leave empty: “␣”', 'Leave empty: “␣␣”', 'Leave empty: “\\u{9}”']);
    const hidden = labels({
      type: 'string',
      enum: ['a b', 'a  b', 'a b ', 'a\u00a0b', 'a b\u200b'],
    });
    expect(hidden).toEqual([
      'a b: “a b”',
      'a b: “a␣␣b”',
      'a b: “a b␣”',
      'a b: “a\\u{a0}b”',
      'a b: “a b\\u{200b}”',
    ]);
  });

  it('can have the empty text as one of its choices', () => {
    const choice = { type: 'string', oneOf: [{ const: '', title: 'Use default' }] };
    const answer = (value: string | null, required: string[]) =>
      answerOf(fields({ x: choice }, required), { x: value });
    expect(answer('', ['x'])).toEqual({ ok: true, content: { x: '' } });
    expect(answer('', [])).toEqual({ ok: true, content: { x: '' } });
    expect(answer(null, ['x'])).toEqual({ ok: false, errors: { x: 'Needs an answer.' } });
    expect(answer(null, [])).toEqual({ ok: true, content: {} });
    expect(initialValues(fields({ x: { ...choice, default: '' } }))).toEqual({ x: '' });
  });

  it('still distinguishes literal labels that match the displayed values', () => {
    const choices = [' ', '  ', 'Leave empty: “␣”'];
    const form = fields({ x: { type: 'string', enum: choices } });
    expect(form[0]?.choices.map(({ label }) => label)).toEqual([
      '1. Leave empty: “␣”',
      '2. Leave empty: “␣␣”',
      '3. Leave empty: “␣”',
    ]);
    expect(form[0]?.choices.map(({ value }) => value)).toEqual(choices);
    const anyOf = [' ', '␣'].map((value) => ({ const: value, title: 'Gap' }));
    const many = fields({ x: { type: 'array', items: { anyOf } } });
    expect(many[0]?.choices.map(({ label }) => label)).toEqual(['1. Gap: “␣”', '2. Gap: “␣”']);
  });

  it('suggests no number that lost digits on its way', () => {
    const form = fields({
      near: { type: 'integer', default: 9007199254740992 },
      fine: { type: 'number', default: -0.5 },
    });
    expect(initialValues(form)).toEqual({ near: '', fine: '-0.5' });
  });

  it('leaves optional fields alone while they are empty', () => {
    expect(errorOf({ type: 'string', minLength: 3 }, '', false)).toBeNull();
    expect(errorOf({ type: 'array', items: { enum: ['a'] }, minItems: 1 }, [], false)).toBeNull();
  });

  it('is a row of buttons when there is one short choice to make', () => {
    const choice = { type: 'string', enum: ['now', 'later'] };
    expect(quickField(fields({ when: choice }))).toMatchObject({ name: 'when' });
    expect(quickField(fields({ when: choice, note: { type: 'string' } }))).toBeNull();
    expect(quickField(fields({ note: { type: 'string' } }))).toBeNull();
    expect(quickField([])).toBeNull();
  });
});
