import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import { cited, references, relative } from './references';
import { formatRoute, parseRoute, type Route } from './routes';
import { sections } from './sections';
import { excerpt } from './snippet';
import { when } from './time';

describe('routes', () => {
  const part = fc.stringMatching(/^[a-z0-9_-]+$/);
  const slug = fc.option(
    fc.array(part, { minLength: 1, maxLength: 4 }).map((list) => list.join('/')),
  );
  const route: fc.Arbitrary<Route> = fc.oneof(
    fc.record({ view: fc.constantFrom('review' as const, 'pages' as const), slug }),
    fc.constant({ view: 'problems' as const }),
  );

  it('read back as they were written', async () => {
    await fc.assert(
      fc.property(route, (value) => {
        expect(parseRoute(formatRoute(value))).toEqual(value);
      }),
    );
  });

  it.each(['/nowhere', '/pages/A', '/pages//a', '/pages/a/', '/problems/a', '/review', '//'])(
    'do not include %s',
    (path) => expect(parseRoute(path)).toBeNull(),
  );
});

describe('references', () => {
  const nodes = (value: string) => {
    const paragraph = { type: 'paragraph', children: [{ type: 'text', value }] };
    references()(paragraph);
    return paragraph.children.map((node) => {
      const { data } = node as { data?: { hProperties: object } };
      return data ? { ...data.hProperties } : node.value;
    });
  };

  it('become links, and everything around them stays', () => {
    expect(nodes('See [[a/b|the b]] and [[depends_on::c]]. [evidence:1-2] End')).toEqual([
      'See ',
      { 'data-page': 'a/b' },
      ' and ',
      { 'data-page': 'c', 'data-relation': 'depends_on' },
      '. ',
      { 'data-evidence': '1-2' },
      ' End',
    ]);
  });

  it.each(['[[A page]]', '[evidence:]', '[[a', 'a [b] c'])('do not include %s', (text) => {
    expect(nodes(text)).toEqual([text]);
  });

  it('leave links and code alone', () => {
    const link = { type: 'link', children: [{ type: 'text', value: '[[a]]' }] };
    const code = { type: 'inlineCode', value: '[[a]]' };
    const before = structuredClone([link, code]);
    references()({ type: 'paragraph', children: [link, code] });
    expect([link, code]).toEqual(before);
  });

  it('count each cited entry once, in the order of the text', () => {
    expect(cited('b [evidence:2] a [evidence:1] b [evidence:2] [[3]]')).toEqual(['2', '1']);
  });

  it.each([
    ['../concepts/wal.md', 'concepts/wal'],
    ['writer', 'components/writer'],
    ['https://example.com/a', null],
    ['mailto:a@example.com', null],
    ['#part', null],
    ['/etc/hosts', null],
  ])('of plain Markdown are relative to the page: %s', (href, slug) => {
    expect(relative(href, 'components/orders')).toBe(slug);
  });
});

describe('an excerpt', () => {
  const read = (raw: string, ranges: [number, number][] = []) =>
    excerpt(raw, ranges, (slug) => `<${slug}>`);
  const words = (raw: string) =>
    read(raw)
      .map(({ text }) => text)
      .join('');

  it('marks what was asked for, counted in bytes', () => {
    expect(read('Größe zählt', [[8, 14]])).toEqual([
      { text: 'Größe ', found: false },
      { text: 'zählt', found: true },
    ]);
  });

  it.each([
    ['ence:5f42-9d4e827] Consumers wait. [evidence:5f4', ' Consumers wait. '],
    ['See [[a/b]] or [[a/c|the c]].', 'See <a/b> or the c.'],
    ['[[depends_on::a/b]] for `cards`', '<a/b> for cards'],
    ['**Bold** [link] here', 'Bold [link] here'],
  ])('has no notation in it: %s', (raw, clean) => {
    expect(words(raw)).toBe(clean);
  });

  it('marks a reference that holds the word', () => {
    expect(read('See [[a/b]]', [[6, 7]])).toContainEqual({ text: '<a/b>', found: true });
  });

  it('never fails or repeats itself', async () => {
    await fc.assert(
      fc.property(fc.string({ unit: 'grapheme' }), (raw) => {
        expect(words(raw).length).toBeLessThanOrEqual(
          raw.length + 2 * (raw.split('[[').length - 1),
        );
      }),
    );
  });
});

describe('sections', () => {
  it('keep their order, with unknown ones between', () => {
    const slugs = [
      'inbox/a',
      'zoo/a',
      'review/a',
      'loose',
      'decisions/a',
      'components/a',
      'reports/a',
    ];
    const names = sections(slugs.map((slug) => ({ slug, title: slug }))).map(({ name }) => name);
    expect(names).toEqual([
      'Components',
      'Decisions',
      'Zoo',
      'Other',
      'Reports',
      'Proposals',
      'Notes',
    ]);
  });
});

describe('a moment', () => {
  const noon = Date.UTC(2026, 5, 15, 12) / 1000;
  it('is as short as it can be', () => {
    expect(when(noon - 3600, noon)).toMatch(/\d:\d\d/);
    expect(when(noon - 30 * 86_400, noon)).not.toMatch(/:|2026/);
    expect(when(noon - 400 * 86_400, noon)).toMatch(/2025/);
  });
});
