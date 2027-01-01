import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import { jsonLines, markJson } from './json';

const shown = (text: string, alone = false) =>
  jsonLines(text, { alone })
    ?.map(({ depth, tokens }) => '  '.repeat(depth) + tokens.map((token) => token.text).join(''))
    .join('\n');

describe('JSON in lines', () => {
  it('keeps short parts on one line', () => {
    const schema = { when: { type: 'string', enum: ['Run it now', 'Tonight'] } };
    const text = JSON.stringify({ request_id: 'migrate', schema, required: ['when'] });
    expect(shown(text)).toBe(
      [
        '{',
        '  "request_id": "migrate",',
        '  "schema":',
        '  {',
        '    "when":',
        '    {',
        '      "type": "string",',
        '      "enum": ["Run it now", "Tonight"]',
        '    }',
        '  },',
        '  "required": ["when"]',
        '}',
      ].join('\n'),
    );
  });

  it('means the same as before', async () => {
    await fc.assert(
      fc.property(
        fc.oneof(fc.object(), fc.array(fc.jsonValue())),
        fc.nat(4),
        fc.boolean(),
        (value, indent, alone) => {
          const text = JSON.stringify(value, null, indent);
          expect(JSON.parse(shown(text, alone)!)).toEqual(JSON.parse(text));
        },
      ),
    );
  });

  it('is never squeezed into one line outside a sentence', () => {
    expect(shown('{"when":"Tonight"}', true)).toBe('{\n  "when": "Tonight"\n}');
    expect(shown('{}', true)).toBe('{}');
  });

  it('keeps long numbers as they were written', () => {
    expect(shown('{"id":12345678901234567890,"rate":1.10}')).toBe(
      '{"id": 12345678901234567890, "rate": 1.10}',
    );
  });

  it.each(['', 'plain', '12', '"text"', '{"a":', '{a: 1}', `["${'x'.repeat(20_000)}"]`])(
    'leaves other text alone: %.12s',
    (text) => {
      expect(shown(text)).toBeUndefined();
    },
  );
});

describe('JSON in Markdown', () => {
  it.each([
    ['ask:{"a": "Run `it`"}', 'ask:`` {"a":"Run `it`"} ``'],
    ['accept {"when":"Tonight"}, then {"b":1}', 'accept ` {"when":"Tonight"} `, then ` {"b":1} `'],
    ['Both: [{"a":1},\n\n{"a":2}]', 'Both: ` [{"a":1},{"a":2}] `'],
    ['```\n{"a":1}\n```\nand {"b":1}', '```\n{"a":1}\n```\nand ` {"b":1} `'],
    ['{"a":1} {"b":1}', '` {"a":1} ` ` {"b":1} `'],
    ['accept\n{"a":1}\nDone', 'accept\n```\n{"a":1}\n```\nDone'],
    ['- One:\n  {\n    "a": "```"\n  }', '- One:\n  ````\n  {"a":"```"}\n  ````'],
    ['`{"a":1}` and {"b":1}', '`{"a":1}` and ` {"b":1} `'],
  ])('becomes code: %j', (text, marked) => {
    expect(markJson(text)).toBe(marked);
  });

  it.each([
    'Use [this](https://a.test) and { "quoted" } or [1]',
    '```json\n{"a":1}',
    '    {"a":1}',
    'Half of it: {"a": {"b": 1}, "c":',
    '{"a": {"b": 1}, c: 2}',
  ])('is otherwise left alone: %j', (text) => {
    expect(markJson(text)).toBe(text);
  });

  it('is found quickly, also while a long string is still being written', () => {
    const text = `{"content": "${'\\"x'.repeat(200_000)}`;
    const begun = performance.now();
    expect(markJson(text)).toBe(text);
    expect(performance.now() - begun).toBeLessThan(1000);
  });
});
