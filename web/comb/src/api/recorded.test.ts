import { MockComb } from '@comb/testing/mock-comb';
import { MockServer } from '@comb/testing/mock-server';
import replies from '@comb/testing/recorded/replies.json';
import { KEPT_KEY } from '@shared/testing/page-server';
import { describe, expect, it } from 'vitest';
import { createClient } from './client';
import { readable } from './records';

/** What a real `comb web` answered. */
const recorded = (name: keyof typeof replies) =>
  createClient({ key: null, fetch: () => Promise.resolve(Response.json(replies[name])) });

describe('a recorded reply', () => {
  it('lists pages', async () => {
    const pages = await recorded('pages').pages();
    expect(pages.map(({ title, kind, known }) => [title, kind, known])).toContainEqual([
      'Orders',
      'component',
      true,
    ]);
    // Of the others, one is a decided proposal and one a note that another page has taken up.
    const open = pages.filter(({ waits }) => waits);
    expect(open.map(({ title, reviewed }) => [title, reviewed])).toEqual([['Retries', false]]);
  });

  it('holds a page with its review and its evidence', async () => {
    const page = await recorded('page').page('');
    expect(page).toMatchObject({
      title: 'Payments',
      reviewed: true,
      waits: false,
      unreviewed: new Set(),
      review: { by: { kind: 'human' } },
      timeline: [{ source: 'retry.rs', text: 'The window is 12 hours.', note: null }],
    });
  });

  it('holds evidence that came after the review of its page', async () => {
    const { reviewed, waits, review, timeline, unreviewed } = await recorded('added').page('');
    expect([reviewed, waits]).toEqual([false, true]);
    expect(review).toMatchObject({ by: { kind: 'human' } });
    expect(timeline.map(({ id, source }) => [source, unreviewed.has(id)])).toEqual([
      ['pay.rs', true],
    ]);
  });

  it('holds a decision, in words', async () => {
    const { decision, waits, timeline } = await recorded('decided').page('');
    expect(waits).toBe(false);
    expect(decision).toMatchObject({ decision: 'accept', reason: 'One is enough.' });
    expect(timeline.map(({ text }) => text)).toEqual(['Accepted: One is enough.']);
  });

  it('holds a note, and later what was added to it', async () => {
    const { slug, reviewed, waits } = await recorded('note').page('');
    expect([reviewed, waits]).toEqual([false, false]);
    const { timeline } = await recorded('folded').page('');
    expect(timeline.map(({ note, text }) => [note, text])).toEqual([
      [slug, 'It is older than we thought.'],
      [slug, 'The staging index is old.'],
    ]);
  });

  it('holds links, results and problems', async () => {
    const { references, gap } = await recorded('links').links('', true);
    expect(gap).toBeNull();
    expect(references[0]).toMatchObject({
      slug: 'components/orders',
      typed: [{ predicate: 'depends_on' }],
    });
    const { results, fallback } = await recorded('search').search('');
    expect(results).toMatchObject([{ slug: 'components/payments', highlights: [[12, 20]] }]);
    expect(fallback).toBe('embeddings_unavailable');
    const { findings } = await recorded('problems').problems();
    expect(findings.map(({ kind }) => kind)).toContain('broken_link');
    expect(await recorded('session').session()).toMatchObject({ name: 'orchard' });
  });

  it('holds a page that somebody wrote by hand', async () => {
    const page = await recorded('manual').page('');
    expect(page).toMatchObject({ created: null, updated: null, author: { kind: 'external' } });
  });

  it('holds what is wrong with relations', async () => {
    const { graph } = await recorded('relations').problems();
    expect(graph.problems.map((one) => [one.kind, one.extraction_issue, one.reference])).toEqual([
      ['extraction', 'unknown_predicate', null],
      ['extraction', 'invalid_target', null],
      ['missing_target', null, 'components/gone'],
      ['unresolved_evidence', null, '5f0c6f2e-6a52-4c7e-9a53-0d6f3c5f9f10'],
    ]);
  });

  it('never shows an excerpt from a record', async () => {
    const { results } = await recorded('copies').search('');
    expect(results.map(({ snippet }) => snippet)).toEqual([
      'These words are in its evidence.',
      'The staging index is old.',
    ]);
  });
});

describe('links', () => {
  const count = 2_500;
  const slugs = Array.from({ length: count }, (_, at) => `components/p${10_000 + at}`);
  const busy = () => {
    const comb = new MockComb();
    for (const slug of slugs) comb.add(slug, { text: '[[concepts/outbox]]' });
    comb.add('concepts/outbox', { text: slugs.map((slug) => `[[${slug}]]`).join(' ') });
    return comb;
  };
  /** A client whose answers are each followed by something else that happens. */
  const clientOf = (comb: MockComb, meanwhile?: () => void) => {
    const { fetch } = new MockServer(comb);
    return createClient({
      key: KEPT_KEY,
      fetch: (...request) => fetch(...request).finally(meanwhile),
    });
  };
  const names = (links: { references: { slug: string }[] }) =>
    links.references.map(({ slug }) => slug);

  it('are all there, however many', async () => {
    const api = clientOf(busy());
    expect(names(await api.links('concepts/outbox', true))).toEqual(slugs);
    expect(names(await api.links('concepts/outbox', false))).toEqual(slugs);
  });

  it('start over when Comb changes in the middle', async () => {
    const comb = busy();
    const first = 'components/a';
    const text = '[[concepts/outbox]]';
    let changed = false;
    const api = clientOf(comb, () => {
      if (!changed) comb.add(first, { text });
      changed = true;
    });
    const links = await api.links('concepts/outbox', true);
    expect(names(links)).toEqual([first, ...slugs]);
    expect(links.gap).toBeNull();
  });

  it('say that they may not be all while Comb never stands still', async () => {
    const comb = busy();
    const api = clientOf(comb, () => comb.add('components/other'));
    const links = await api.links('concepts/outbox', true);
    expect(links.gap).toBe('changes');
    // Only those that were there at the same moment.
    expect(names(links)).toEqual(slugs.slice(0, 1_000));
  });
});

describe('a record', () => {
  const MARK = 'Source payload (JSON):\n\n    ';
  const copied = (note: object) =>
    readable(
      MARK + JSON.stringify({ original_markdown: null, compiled: null, entries: [], ...note }),
    );

  it('can be a changed note', () => {
    expect(copied({ compiled: { summary: 'New.' }, entries: [{ text: 'Why.' }] })).toBe(
      'New.\n\nWhy.',
    );
  });

  it('can be a note with evidence of its own', () => {
    const original =
      '---\ntitle: A\n---\nOld.\n\n---\n## Timeline\n\n<!-- comb-entry {"id":"1"} -->\nBecause.\n';
    expect(copied({ original_markdown: original })).toBe('Old.\n\nBecause.');
  });

  it.each(['Just words.', `${MARK}{"other":1}`, `${MARK}{"cut`])('may be unknown: %s', (text) => {
    expect(readable(text)).toBe(text);
  });
});

it('the mock answers as the real one does', async () => {
  const comb = new MockComb();
  comb.add('review/merge', { title: 'Merge', kind: 'proposal' });
  const { fetch } = new MockServer(comb);
  const api = createClient({ key: KEPT_KEY, fetch });
  const { hash } = await api.page('review/merge');
  await api.command('1', {
    op: 'decide',
    slug: 'review/merge',
    hash,
    decision: 'reject',
    reason: 'No.',
  });
  const keys = (value: unknown): unknown =>
    Array.isArray(value)
      ? value.slice(0, 1).map(keys)
      : value !== null && typeof value === 'object'
        ? Object.fromEntries(Object.entries(value).map(([key, inner]) => [key, keys(inner)]))
        : typeof value;
  expect(keys(replies.pages)).toEqual(keys(comb.ask({ op: 'pages' })));
  const mocked = comb.ask({ op: 'page', slug: 'review/merge' });
  expect(keys(replies.decided)).toMatchObject(
    keys({ ...(mocked as object), markdown: '' }) as object,
  );
});
