import { MockComb } from '@comb/testing/mock-comb';
import { openApp } from '@comb/testing/render';
import { screen, within } from '@testing-library/react';
import { expect, it } from 'vitest';

it('puts problems in plain words, and what misleads comes first', async () => {
  const comb = new MockComb();
  comb.add('components/orders', { title: 'Orders', text: 'See [[gone]]. [evidence:lost]' });
  comb.add('inbox/1', { title: 'A note', kind: 'note' });
  comb.findings = [
    { slug: 'components/orders', kind: 'uncited_paragraph', detail: 'See [[a|the a]] and `b`.' },
    { slug: 'inbox/1', kind: 'uncited_paragraph', detail: 'A note needs no evidence.' },
    { slug: 'components/orders', kind: 'reference_coverage_incomplete', detail: 'Internal.' },
    { slug: '.comb', kind: 'private_state_unchecked', detail: 'Git is missing.' },
    { slug: 'components/orders', kind: 'made_up', detail: 'From a later version.' },
  ];
  openApp({ path: '/problems', comb });
  await screen.findByText('5 things to look at.');
  const titles = screen.getAllByRole('heading', { level: 2 }).map(({ textContent }) => textContent);
  expect(titles).toEqual([
    'Missing evidence 1',
    'Links to pages that don’t exist 1',
    'Statements without evidence 1',
    'Private files that Comb could not check 1',
    'Made up 1',
  ]);
  const uncited = screen.getByRole('region', { name: 'Statements without evidence' });
  expect(within(uncited).getByRole('listitem')).toHaveTextContent('OrdersSee the a and b.');
  expect(within(uncited).getByRole('link', { name: 'Orders' })).toBeVisible();
});

it('says what is wrong with each relation, once', async () => {
  const comb = new MockComb();
  comb.add('components/orders', { title: 'Orders', text: 'It [[depends_on::gone]].' });
  const problem = (kind: string, issue: string | null = null, reference: string | null = null) => ({
    kind,
    extraction_issue: issue,
    reference,
    location: { source: 'components/orders' },
  });
  comb.relations = [
    problem('missing_target', null, 'gone'),
    problem('missing_target', null, 'lost'),
    problem('extraction', 'unknown_predicate'),
    problem('extraction', 'unknown_predicate'),
    problem('extraction', 'invalid_target'),
    problem('extraction', 'malformed_token'),
    problem('extraction', 'duplicate_section'),
    problem('extraction', 'occurrence_limit'),
    problem('support_limit'),
    problem('unresolved_evidence', null, '1f'),
  ];
  comb.omitted = 1;
  openApp({ path: '/problems', comb });
  expect(await screen.findByText(/more problems than Comb lists/)).toBeVisible();
  const titles = screen.getAllByRole('heading', { level: 2 }).map(({ textContent }) => textContent);
  expect(titles).toEqual([
    'Missing evidence 1',
    'Links to pages that don’t exist 2',
    'Relations that Comb doesn’t know 1',
    'Relations that Comb can’t read 1',
    'Pages with two lists of relations 1',
    'Pages with more relations than Comb follows 1',
    'Relations whose evidence Comb can’t follow 1',
  ]);
});

it('never calls all sound what is not', async () => {
  const comb = new MockComb();
  comb.stopped = { code: 'embedding_provider_error', message: 'No answer.' };
  const { queries } = openApp({ path: '/problems', comb });
  expect(await screen.findByText('Nothing is wrong with the pages.')).toBeVisible();
  expect(screen.getByRole('alert')).toHaveTextContent(/Searching by meaning has stopped/);
  expect(screen.queryByText('All sound')).toBeNull();
  comb.stopped = null;
  comb.omitted = 1;
  await queries.invalidateQueries({ queryKey: ['knowledge', 'problems'] });
  expect(await screen.findByText('There are things to look at.')).toBeVisible();
  expect(screen.queryByText('All sound')).toBeNull();
  comb.omitted = 0;
  await queries.invalidateQueries({ queryKey: ['knowledge', 'problems'] });
  expect(await screen.findByText('All sound')).toBeVisible();
});

it('says when it could not check', async () => {
  const { server, user } = openApp({ path: '/problems' });
  expect(await screen.findByText('All sound')).toBeVisible();
  server.refuse('/api/questions', 500, { message: 'The disk is full.' });
  await user.click(screen.getByRole('button', { name: 'Check again' }));
  expect(await screen.findByText('This check did not work.')).toBeVisible();
  expect(screen.queryByText('All sound')).toBeNull();
});

it('can check again', async () => {
  const { comb, user } = openApp({ path: '/problems' });
  expect(await screen.findByText('Comb found nothing wrong.')).toBeVisible();
  comb.add('components/orders', { title: 'Orders', text: 'See [[gone]].' });
  await user.click(screen.getByRole('button', { name: 'Check again' }));
  expect(await screen.findByText('1 thing to look at.')).toBeVisible();
});
