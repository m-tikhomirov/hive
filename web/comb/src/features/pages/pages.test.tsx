import { MockComb } from '@comb/testing/mock-comb';
import { openApp } from '@comb/testing/render';
import { act, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, onTestFinished, vi } from 'vitest';

function orchard() {
  const comb = new MockComb();
  comb.add('components/orders', {
    title: 'Orders',
    reviewed: true,
    text: 'It asks [[depends_on::components/payments]] and [[gone]]. [2] [evidence:lost]',
    evidence: [
      ['a.rs', 'First.'],
      ['b.rs', 'Second.'],
    ],
    metadata: { tags: ['shop', 'core'], aliases: ['basket'] },
  });
  comb.add('components/payments', { title: 'Payments', text: 'See [the orders](orders.md).' });
  comb.add('concepts/outbox', { title: 'Outbox', kind: 'concept', text: 'Events wait here.' });
  return comb;
}

describe('the list of pages', () => {
  it('has a section for each kind, and tells reviewed pages apart', async () => {
    openApp({ path: '/pages', comb: orchard() });
    const components = await screen.findByRole('region', { name: 'Components' });
    const links = within(components).getAllByRole('link');
    expect(links.map((link) => [link.textContent, link.title])).toEqual([
      ['Orders', 'Reviewed'],
      ['Payments', 'Not reviewed'],
    ]);
    expect(screen.getByText('1 of 3 pages reviewed')).toBeVisible();
  });

  it('calls no page reviewed before Comb has read it', async () => {
    const comb = orchard();
    // Its summary is reviewed, which says nothing about this.
    comb.append('components/orders', 'new.rs', 'It sells.');
    comb.pace = 0;
    openApp({ path: '/pages', comb });
    const link = await screen.findByRole('link', { name: 'Orders' });
    expect(link).toHaveAttribute('title', 'Comb is still reading this page');
    expect(link.querySelector('path')).toHaveAttribute('stroke-dasharray');
    expect(screen.getByText('At least 0 of 3 pages reviewed')).toBeVisible();
    comb.pace = Infinity;
    await waitFor(() => expect(link).toHaveAttribute('title', 'Not reviewed'));
    expect(link.querySelector('path')).not.toHaveAttribute('stroke-dasharray');
    expect(screen.getByText('0 of 3 pages reviewed')).toBeVisible();
  });

  it('is short at first when a section is long', async () => {
    const comb = new MockComb();
    for (let at = 10; at < 40; at += 1) comb.add(`components/p${at}`);
    const { user } = openApp({ path: '/pages', comb });
    const components = await screen.findByRole('region', { name: 'Components' });
    expect(within(components).getAllByRole('link')).toHaveLength(12);
    await user.click(within(components).getByRole('button', { name: 'Show all 30' }));
    expect(within(components).getAllByRole('link')).toHaveLength(30);
  });

  it('helps with an empty comb', async () => {
    openApp({ path: '/pages' });
    expect(await screen.findByText('This comb is empty')).toBeVisible();
  });
});

describe('a search', () => {
  it('leaves a reviewed match pending until Comb has also read its evidence', async () => {
    const comb = orchard();
    comb.pace = 0;
    const { user } = openApp({ path: '/pages', comb });
    await user.type(await screen.findByRole('searchbox', { name: 'Search' }), 'asks');
    const hit = await screen.findByRole('link', { name: /^Orders Component/ });
    expect(hit).toHaveAttribute('title', 'Comb is still reading this page');
    expect(hit.querySelector('path')).toHaveAttribute('stroke-dasharray');
    comb.pace = Infinity;
    await waitFor(() => expect(hit).toHaveAttribute('title', 'Reviewed'));
    expect(hit.querySelector('path')).not.toHaveAttribute('stroke-dasharray');
  });

  it('shows where the words are, and what it could not do', async () => {
    const { user } = openApp({ path: '/pages', comb: orchard() });
    await user.type(await screen.findByRole('searchbox', { name: 'Search' }), 'wait');
    const results = await screen.findByRole('region', { name: 'Results' });
    const hit = await within(results).findByRole('link', { name: /^Outbox/ });
    expect(await within(hit).findByText('wait', { selector: 'mark' })).toBeVisible();
    expect(within(results).getByRole('status')).toHaveTextContent(/found by their words/);
  });

  it('never calls a page reviewed that has words which nobody reviewed', async () => {
    const comb = orchard();
    const { queries, user } = openApp({ path: '/pages', comb });
    const box = await screen.findByRole('searchbox', { name: 'Search' });
    await user.type(box, 'asks');
    expect(
      await screen.findByRole('link', { name: /^Orders/, description: 'Reviewed' }),
    ).toBeVisible();
    // The list of pages does not know about this one yet.
    comb.append('components/orders', 'c.rs', 'It never waits.');
    await user.clear(box);
    await user.type(box, 'never');
    const hit = await screen.findByRole('link', { name: /^Orders Component It never/ });
    expect(hit).toHaveAttribute('title', 'Not reviewed');
    expect(queries.getQueryData(['knowledge', 'pages'])).toContainEqual(
      expect.objectContaining({ slug: 'components/orders', reviewed: true }),
    );
  });

  it.each([
    ['embeddings_unavailable', /run Comb as a service with an embedding model/],
    ['embeddings_busy', /takes too long right now/],
    ['embedding_transport', /does not work right now/],
  ])('says why it only looked for words: %s', async (code, words) => {
    const comb = orchard();
    comb.fallback = code;
    const { user } = openApp({ path: '/pages', comb });
    await user.type(await screen.findByRole('searchbox', { name: 'Search' }), 'wait');
    expect(await screen.findByText(words)).toBeVisible();
  });

  it('finds by meaning with an embedding model', async () => {
    const comb = orchard();
    comb.embeddings = true;
    const { user } = openApp({ path: '/pages', comb });
    await user.type(await screen.findByRole('searchbox', { name: 'Search' }), 'queue');
    expect(
      await screen.findByRole('link', { name: /^Outbox Concept with a similar/ }),
    ).toBeVisible();
    expect(screen.queryByText(/embedding model/)).toBeNull();
  });

  it('is still there after reading a result', async () => {
    const { user } = openApp({ path: '/pages', comb: orchard() });
    await user.type(await screen.findByRole('searchbox', { name: 'Search' }), 'events');
    await user.click(await screen.findByRole('link', { name: /^Outbox/ }));
    await user.click(screen.getByRole('link', { name: 'Search results' }));
    expect(screen.getByRole('searchbox', { name: 'Search' })).toHaveValue('events');
    expect(await screen.findByRole('link', { name: /^Outbox/ })).toBeVisible();
  });

  it('can find nothing', async () => {
    const { user } = openApp({ path: '/pages', comb: orchard() });
    await user.type(await screen.findByRole('searchbox', { name: 'Search' }), 'zebra');
    expect(await screen.findByText('Nothing found')).toBeVisible();
  });
});

describe('a page', () => {
  const path = '/pages/components/orders';

  it('numbers its evidence as the text cites it', async () => {
    const { user } = openApp({ path, comb: orchard() });
    await user.click(await screen.findByRole('link', { name: 'Evidence 1' }));
    const first = screen.getByRole('article', { name: 'Evidence 1' });
    expect(first).toHaveTextContent('b.rs');
    expect(first).toHaveFocus();
    expect(screen.getByRole('article', { name: 'Evidence 2' })).toHaveTextContent('a.rs');
    expect(screen.getByRole('img', { name: 'Evidence is missing' })).toBeVisible();
  });

  it('names the pages it refers to, and those that do not exist', async () => {
    const { navigation, user } = openApp({ path, comb: orchard() });
    const article = await screen.findByRole('article', { name: 'Orders' });
    expect(within(article).getByText(/^Depends on/)).toBeVisible();
    // In the text, and among the pages it links to.
    expect(await within(article).findAllByTitle('There is no page gone')).toHaveLength(2);
    await user.click(within(article).getAllByRole('link', { name: 'Payments' })[0] ?? article);
    expect(navigation.path()).toBe('/pages/components/payments');
    await user.click(await screen.findByRole('link', { name: 'the orders' }));
    expect(navigation.path()).toBe(path);
  });

  it('shows what is around it', async () => {
    openApp({ path: '/pages/components/payments', comb: orchard() });
    const from = await screen.findByRole('navigation', { name: 'Linked from' });
    expect(within(from).getByRole('link', { name: 'Orders' })).toBeVisible();
    expect(from).toHaveTextContent('depends on');
  });

  it('shows every link when asked, however many there are', async () => {
    const comb = orchard();
    for (let at = 1_000; at < 2_100; at += 1)
      comb.add(`components/p${at}`, { text: 'See [[components/payments]].' });
    const { user } = openApp({ path: '/pages/components/payments', comb });
    const from = await screen.findByRole('navigation', { name: 'Linked from' });
    expect(within(from).getAllByRole('link')).toHaveLength(20);
    await user.click(within(from).getByRole('button', { name: 'Show all 1101' }));
    expect(from.querySelectorAll('a')).toHaveLength(1_101);
  });

  it('notices by itself when others link to it', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    onTestFinished(() => void vi.useRealTimers());
    const comb = orchard();
    openApp({ path: '/pages/components/payments', comb });
    const from = await screen.findByRole('navigation', { name: 'Linked from' });
    comb.add('concepts/retries', { title: 'Retries', text: '[[components/payments]]' });
    await act(() => vi.advanceTimersByTimeAsync(10_000));
    expect(await within(from).findByRole('link', { name: 'Retries' })).toBeVisible();
  });

  it('says when Comb may not know all of its links', async () => {
    const comb = orchard();
    comb.relations = [{ kind: 'extraction', location: { source: 'concepts/outbox' } }];
    openApp({ path: '/pages/components/payments', comb });
    expect(await screen.findByText(/Some links may be missing here/)).toBeVisible();
    expect(screen.getByRole('link', { name: 'See the problems' })).toBeVisible();
  });

  it('says when its links are not here or may be old', async () => {
    const comb = orchard();
    const ask = comb.ask.bind(comb);
    const withoutLinks = (question: Record<string, unknown>) =>
      question.op === 'links' ? null : ask(question);
    const broken = vi.spyOn(comb, 'ask').mockImplementation(withoutLinks);
    const { user, queries } = openApp({ path: '/pages/components/payments', comb });
    expect(await screen.findByText(/Some links are missing here/)).toBeVisible();
    broken.mockRestore();
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    const from = await screen.findByRole('navigation', { name: 'Linked from' });
    expect(screen.queryByText(/Some links are missing here/)).toBeNull();
    vi.spyOn(comb, 'ask').mockImplementation(withoutLinks);
    await queries.invalidateQueries({ queryKey: ['knowledge', 'links'] });
    expect(await screen.findByText(/These links may be out of date/)).toBeVisible();
    expect(from).toBeVisible();
  });

  it('looks for the pages once, however many it links to', async () => {
    const comb = new MockComb();
    const slugs = Array.from({ length: 300 }, (_, at) => `components/p${at}`);
    for (const slug of slugs) comb.add(slug, { title: slug });
    comb.add('concepts/all', { title: 'All', text: slugs.map((slug) => `[[${slug}]]`).join(' ') });
    const { queries } = openApp({ path: '/pages/concepts/all', comb });
    const article = await screen.findByRole('article', { name: 'All' });
    expect(article.querySelectorAll('p a')).toHaveLength(300);
    const list = queries.getQueryCache().find({ queryKey: ['knowledge', 'pages'] });
    expect(list?.getObserversCount()).toBeLessThan(10);
  });

  it('can be reviewed in place', async () => {
    const { comb, user } = openApp({ path: '/pages/concepts/outbox', comb: orchard() });
    await user.click(await screen.findByRole('button', { name: 'Mark as reviewed' }));
    expect(await screen.findByText(/Reviewed by you/)).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Mark as reviewed' })).toBeNull();
    expect(comb.commands).toHaveLength(1);
  });

  it('can be a file that somebody wrote by hand', async () => {
    const comb = orchard();
    const metadata = { author: null, created_at: '', updated_at: '2026-06-15 09:00:00z' };
    comb.add('concepts/manual', { title: 'Manual', metadata: { ...metadata, external: true } });
    openApp({ path: '/pages/concepts/manual', comb });
    const article = await screen.findByRole('article', { name: 'Manual' });
    expect(article).toHaveTextContent(/Changed by an edit outside Comb, \d/);
    expect(within(article).getByText('at an unknown time')).toBeVisible();
  });

  it('may not exist', async () => {
    openApp({ path: '/pages/nowhere', comb: orchard() });
    expect(await screen.findByText('There is no such page')).toBeVisible();
  });

  it('shows its next version when an agent changes it', async () => {
    const { comb, queries } = openApp({ path, comb: orchard() });
    await screen.findByText('Second.');
    comb.append('components/orders', 'c.rs', 'Third.');
    await queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
    expect(await screen.findByText('Third.')).toBeVisible();
    // It was reviewed, and what came after that has not been read yet.
    expect(await screen.findByRole('button', { name: 'I have read it' })).toBeVisible();
  });
});
