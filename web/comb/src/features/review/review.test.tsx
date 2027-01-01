import { CURATOR, MockComb, PERSON } from '@comb/testing/mock-comb';
import { openApp } from '@comb/testing/render';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

function orchard() {
  const comb = new MockComb();
  comb.add('components/orders', { title: 'Orders', reviewed: true, text: 'Known.' });
  comb.add('components/payments', {
    title: 'Payments',
    text: 'It charges [[components/orders]]. [1] Twice at most. [2]',
    evidence: [
      ['pay.rs', 'It charges.'],
      ['retry.rs', 'It repeats once.'],
    ],
  });
  comb.add('review/merge', { title: 'Merge two pages', kind: 'proposal', text: 'They disagree.' });
  comb.add('inbox/1', { title: 'The index is old', kind: 'note', text: 'The index is old.' });
  return comb;
}
const queue = () => screen.getByRole('region', { name: 'To review' });
const button = (name: string) => screen.getByRole('button', { name });

describe('the queue', () => {
  it('starts with proposals, opens the first and counts all', async () => {
    openApp({ comb: orchard() });
    expect(await screen.findByRole('heading', { name: 'Merge two pages' })).toBeVisible();
    const names = within(queue()).getAllByRole('heading', { level: 2 });
    expect(names.map(({ textContent }) => textContent)).toEqual([
      'Proposals 1',
      'Pages 1',
      'Notes 1',
    ]);
    expect(screen.getByRole('link', { name: 'To review 3' })).toHaveAttribute(
      'aria-current',
      'page',
    );
    await waitFor(() => expect(document.title).toBe('(3) orchard in Comb'));
  });

  const names = () =>
    within(queue())
      .getAllByRole('link')
      .map(({ textContent }) => textContent);
  const refresh = (queries: ReturnType<typeof openApp>['queries']) =>
    queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });

  it('leaves out decided proposals and filed notes, until they say more', async () => {
    const comb = orchard();
    comb.decide('review/merge');
    comb.consolidate('inbox/1');
    const { queries } = openApp({ comb });
    expect(await screen.findByRole('heading', { name: 'Payments' })).toBeVisible();
    expect(names()).toEqual(['Payments Component']);
    comb.append('inbox/1', 'new.rs', 'It is older than that.');
    comb.append('review/merge', 'new.rs', 'They still disagree.');
    await refresh(queries);
    await waitFor(() => expect(names()).toHaveLength(3));
  });

  it('holds a reviewed page that has new evidence', async () => {
    const comb = orchard();
    comb.append('components/orders', 'new.rs', 'It sells.');
    openApp({ path: '/review/components/orders', comb });
    const article = await screen.findByRole('article', { name: 'Orders' });
    expect(article).toHaveTextContent(/Last reviewed/);
    expect(within(article).getByText('New')).toBeVisible();
    expect(names()).toContain('Orders Component');
    expect(button('Mark as reviewed')).toBeEnabled();
  });

  it('is only shown once it is known what waits, of any number of pages', async () => {
    const comb = orchard();
    for (let number = 1_000; number < 1_600; number += 1)
      comb.decide(`review/p${number}`, { title: 'Done', kind: 'proposal' });
    comb.pace = 250;
    openApp({ comb });
    expect(await screen.findByRole('heading', { name: 'Merge two pages' })).toBeVisible();
    expect(names()).toHaveLength(3);
  });

  it('says when there is nothing to do', async () => {
    const comb = new MockComb();
    comb.add('components/orders', { title: 'Orders', reviewed: true });
    openApp({ comb });
    expect(await screen.findByText('Everything is reviewed')).toBeVisible();
    await waitFor(() => expect(document.title).toBe('orchard in Comb'));
  });

  it('never looks finished while Comb still reads some pages', async () => {
    const comb = new MockComb();
    comb.add('components/orders', { title: 'Orders', reviewed: true });
    const { queries } = openApp({ comb });
    expect(await screen.findByText('Everything is reviewed')).toBeVisible();
    comb.pace = 0;
    comb.add('components/payments', { title: 'Payments' });
    await refresh(queries);
    expect(await screen.findByText('Reading the pages…')).toBeVisible();
    expect(screen.queryByText('Everything is reviewed')).toBeNull();
    comb.pace = Infinity;
    expect(await screen.findByRole('heading', { name: 'Payments' })).toBeVisible();
  });

  it('keeps the open page and its reason while Comb reads others', async () => {
    const comb = orchard();
    const { queries, user } = openApp({ comb });
    await user.type(await screen.findByRole('textbox', { name: 'Reason' }), 'One is enough.');
    comb.pace = 0;
    for (const slug of ['components/a', 'components/b']) comb.add(slug);
    await refresh(queries);
    expect(screen.getByRole('textbox', { name: 'Reason' })).toHaveValue('One is enough.');
    expect(names()).toHaveLength(3);
  });

  it('leads from one decision to the next, and says what happened', async () => {
    const { comb, user } = openApp({ comb: orchard() });
    await screen.findByRole('heading', { name: 'Merge two pages' });
    await user.type(screen.getByRole('textbox', { name: 'Reason' }), 'One is enough.');
    await user.click(button('Accept'));
    const next = await screen.findByRole('heading', { name: 'Payments' });
    await waitFor(() => expect(next).toHaveFocus());
    expect(within(queue()).getByRole('status')).toHaveTextContent('Accepted: Merge two pages');

    await user.click(button('Mark as reviewed'));
    await user.click(await screen.findByRole('button', { name: 'Mark as reviewed' }));
    expect(await screen.findByText('Everything is reviewed')).toBeVisible();
    expect(comb.commands).toEqual([
      {
        op: 'decide',
        slug: 'review/merge',
        hash: 'review/merge@1',
        decision: 'accept',
        reason: 'One is enough.',
      },
      { op: 'review', slug: 'components/payments', hash: 'components/payments@1' },
      { op: 'review', slug: 'inbox/1', hash: 'inbox/1@1' },
    ]);
  });

  it('keeps the page that is open when another one gets ahead of it', async () => {
    const { comb, queries, user } = openApp({ comb: orchard() });
    await user.type(await screen.findByRole('textbox', { name: 'Reason' }), 'One is enough.');
    const refresh = () => queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
    comb.add('review/also', { title: 'A new proposal', kind: 'proposal' });
    await refresh();
    expect(await screen.findByRole('link', { name: 'A new proposal' })).toBeVisible();
    expect(screen.getByRole('article', { name: 'Merge two pages' })).toBeVisible();
    expect(screen.getByRole('textbox', { name: 'Reason' })).toHaveValue('One is enough.');
    await user.click(button('Accept'));
    await waitFor(() => expect(comb.commands).toMatchObject([{ slug: 'review/merge' }]));
  });

  it('stays at a page that is done elsewhere, and goes on when asked', async () => {
    const { comb, queries, user } = openApp({ comb: orchard() });
    await screen.findByRole('article', { name: 'Merge two pages' });
    comb.run('elsewhere', {
      op: 'decide',
      slug: 'review/merge',
      hash: 'review/merge@1',
      decision: 'reject',
      reason: 'No.',
    });
    await queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
    await waitFor(() => expect(within(queue()).getAllByRole('link')).toHaveLength(2));
    expect(screen.getByRole('article', { name: 'Merge two pages' })).toBeVisible();
    await user.click(within(queue()).getByRole('link', { name: /^Payments/ }));
    expect(await screen.findByRole('article', { name: 'Payments' })).toBeVisible();
  });

  it('gives a reason of its own, because Comb wants one', async () => {
    const { comb, user } = openApp({ comb: orchard() });
    await user.click(await screen.findByRole('button', { name: 'Reject' }));
    await screen.findByRole('heading', { name: 'Payments' });
    expect(comb.commands[0]).toMatchObject({
      decision: 'reject',
      reason: 'Rejected without a comment.',
    });
  });

  it('can be taken in any order', async () => {
    const { user } = openApp({ comb: orchard() });
    await user.click(await screen.findByRole('link', { name: 'The index is old' }));
    expect(screen.getByRole('heading', { name: 'A note from Curator agent' })).toBeVisible();
    await user.click(button('Mark as reviewed'));
    // It was the last one, so the one before it is next.
    expect(await screen.findByRole('heading', { name: 'Payments' })).toBeVisible();
  });
});

describe('a review', () => {
  const path = '/review/components/payments';

  it('never applies to a text that nobody has read', async () => {
    const { comb, user } = openApp({ path, comb: orchard() });
    await screen.findByRole('heading', { name: 'Payments' });
    comb.append('components/payments', 'new.rs', 'It never repeats.');
    await user.click(button('Mark as reviewed'));
    expect(await screen.findByText(/changed while you were reading/)).toBeVisible();
    expect(await screen.findByText('It never repeats.')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Mark as reviewed' })).toBeNull();
    await user.click(button('I have read it'));
    expect(comb.commands).toEqual([]);
    await user.click(button('Mark as reviewed'));
    await screen.findByRole('heading', { name: 'A note from Curator agent' });
    expect(comb.commands).toMatchObject([{ hash: 'components/payments@2' }]);
  });

  it('fetches the page again when what it shows is not what Comb lists', async () => {
    const comb = orchard();
    const { user } = openApp({ path: '/review/review/merge', comb });
    await screen.findByRole('heading', { name: 'Merge two pages' });
    // It changes before the page asks for it, and is as it was by the time of the review.
    comb.append('components/payments', 'new.rs', 'It never repeats.');
    await user.click(screen.getByRole('link', { name: 'Payments Component' }));
    expect(await screen.findByText('It never repeats.')).toBeVisible();
    comb.add('components/payments', { title: 'Payments', text: 'It charges.' });
    await user.click(button('Mark as reviewed'));
    expect(await screen.findByText(/changed while you were reading/)).toBeVisible();
    expect(screen.queryByText('It never repeats.')).toBeNull();
    await user.click(button('I have read it'));
    await user.click(button('Mark as reviewed'));
    await waitFor(() => expect(comb.commands).toHaveLength(1));
    expect(comb.commands).toMatchObject([{ hash: 'components/payments@1' }]);
  });

  it('only asks to try again when the page says the same as before', async () => {
    const { comb, user } = openApp({ path, comb: orchard() });
    await screen.findByRole('heading', { name: 'Payments' });
    comb.save('components/payments');
    await user.click(button('Mark as reviewed'));
    expect(await screen.findByText(/saved again meanwhile/)).toBeVisible();
    expect(screen.queryByText(/changed while you were reading/)).toBeNull();
    await user.click(button('Mark as reviewed'));
    await waitFor(() => expect(comb.commands).toHaveLength(1));
    expect(comb.commands).toMatchObject([{ hash: 'components/payments@2' }]);
  });

  it('asks to read what arrives by itself, and keeps the reason', async () => {
    const { comb, queries, user } = openApp({ path: '/review/review/merge', comb: orchard() });
    await user.type(await screen.findByRole('textbox', { name: 'Reason' }), 'One is enough.');
    comb.append('review/merge', 'new.rs', 'They agree now.');
    await queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
    expect(await screen.findByText('They agree now.')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Accept' })).toBeNull();
    await user.click(button('I have read it'));
    expect(screen.getByRole('textbox', { name: 'Reason' })).toHaveValue('One is enough.');
    await user.click(button('Accept'));
    await screen.findByRole('heading', { name: 'Payments' });
    expect(comb.commands).toMatchObject([{ hash: 'review/merge@2', reason: 'One is enough.' }]);
  });

  it('happens once, even when its answer gets lost', async () => {
    const { comb, server, user } = openApp({ path, comb: orchard() });
    await screen.findByRole('heading', { name: 'Payments' });
    server.loseAnswers('/api/commands', 2);
    await user.click(button('Mark as reviewed'));
    await screen.findByRole('heading', { name: 'A note from Curator agent' });
    expect(comb.commands).toHaveLength(1);
  });

  it('marks the evidence that came after the last one', async () => {
    const comb = orchard();
    comb.add('components/payments', {
      title: 'Payments',
      evidence: [['old.rs', 'Old.']],
      reviewed: true,
    });
    comb.append('components/payments', 'new.rs', 'New.');
    openApp({ path, comb });
    const evidence = await screen.findByRole('region', { name: 'Evidence' });
    expect(within(evidence).getAllByText('New')).toHaveLength(1);
    expect(within(evidence).getByRole('article', { name: 'Evidence 1' })).toHaveTextContent(
      'new.rs',
    );
  });

  it('marks it also on a page that a person wrote, whose evidence Comb does not count', async () => {
    const comb = orchard();
    comb.add('components/payments', {
      title: 'Payments',
      evidence: [['old.rs', 'Old.']],
      reviewed: true,
      by: PERSON,
    });
    comb.append('components/payments', 'new.rs', 'New.');
    openApp({ path, comb });
    const evidence = await screen.findByRole('region', { name: 'Evidence' });
    const [piece, ...others] = within(evidence).getAllByText('New');
    expect(others).toEqual([]);
    expect(piece?.closest('article')).toHaveTextContent('new.rs');
  });
});

describe('removing', () => {
  it('asks first, and goes on with the next one', async () => {
    const { comb, user } = openApp({ path: '/review/inbox/1', comb: orchard() });
    await user.click(await screen.findByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Remove…' }));
    const dialog = screen.getByRole('dialog', { name: 'Remove this page?' });
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    expect(comb.commands).toEqual([]);
    await user.click(screen.getByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Remove…' }));
    await user.click(screen.getByRole('button', { name: 'Remove' }));
    expect(await screen.findByRole('heading', { name: 'Payments' })).toBeVisible();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(comb.commands).toEqual([{ op: 'remove', slug: 'inbox/1', hash: 'inbox/1@1' }]);
  });

  it('starts at the way out, and never takes more than was read', async () => {
    const { comb, queries, user } = openApp({ path: '/review/inbox/1', comb: orchard() });
    await user.click(await screen.findByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Remove…' }));
    expect(screen.getByRole('button', { name: 'Cancel' })).toHaveFocus();
    comb.append('inbox/1', 'new.rs', 'This matters.');
    await queries.invalidateQueries({ queryKey: ['knowledge', 'pages'] });
    expect(await screen.findByText(/Look at it again before you remove it/)).toBeVisible();
    expect(screen.getByRole('button', { name: 'Remove' })).toBeDisabled();
    expect(comb.commands).toEqual([]);
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await user.click(screen.getByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Remove…' }));
    await user.click(screen.getByRole('button', { name: 'Remove' }));
    await waitFor(() => expect(comb.commands).toMatchObject([{ hash: 'inbox/1@2' }]));
  });

  it('only asks to try again when the page says the same as before', async () => {
    const { comb, user } = openApp({ path: '/review/inbox/1', comb: orchard() });
    await user.click(await screen.findByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Remove…' }));
    comb.save('inbox/1');
    await user.click(button('Remove'));
    expect(await screen.findByText(/saved again meanwhile/)).toBeVisible();
    expect(comb.commands).toEqual([]);
    await user.click(button('Remove'));
    await waitFor(() => expect(comb.commands).toMatchObject([{ hash: 'inbox/1@2' }]));
  });
});

describe('the authors', () => {
  it('lead to their chats while Hive’s page runs', async () => {
    const address = 'http://127.0.0.1:4483';
    openApp({
      path: '/review/components/payments',
      comb: orchard(),
      prepare: (server) => (server.neighbour = { name: 'Hive', address }),
    });
    const [author] = await screen.findAllByRole('link', { name: 'Curator agent' });
    expect(author).toHaveAttribute('href', `${address}/chats/${CURATOR.id}`);
    expect(screen.getByRole('link', { name: 'Hive' })).toHaveAttribute('href', address);
  });
});
