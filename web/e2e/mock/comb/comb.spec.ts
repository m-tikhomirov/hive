import type { MockComb } from '@comb/testing/mock-comb';
import { check } from '../accessible';
import { expect, test } from './fixtures';

function fill(comb: MockComb) {
  comb.add('components/orders', {
    title: 'Orders',
    reviewed: true,
    text: 'It sells. [1]',
    evidence: [['a.rs', 'It sells.']],
  });
  comb.add('components/payments', {
    title: 'Payments',
    text: '# Cards\n\nIt charges [[components/orders]] and [[gone]]. [1] [evidence:lost]\n\n| Card | Fee |\n| --- | --- |\n| Blue | 1 |',
    evidence: [
      ['src/payments/a-file-with-a-rather-long-name.rs @ 4be1c07', 'It charges `once`.'],
      ['Design review', 'Agreed by everybody.'],
    ],
    metadata: { tags: ['money'] },
  });
  comb.add('review/merge', { title: 'Merge two pages about the same thing', kind: 'proposal' });
  comb.add('inbox/1', { title: 'The index is old', kind: 'note', text: 'The index is old.' });
  comb.findings = [{ slug: 'components/orders', kind: 'uncited_paragraph', detail: 'It sells.' }];
}

for (const colorScheme of ['light', 'dark'] as const) {
  test.describe(`in ${colorScheme} colors`, () => {
    test.use({ colorScheme });

    test('every page is accessible', async ({ open, comb, server }) => {
      fill(comb);
      server.neighbour = { name: 'Hive', address: 'http://127.0.0.1:4483' };
      const page = await open();
      await expect(page.getByRole('heading', { name: /^Merge/ })).toBeVisible();
      await check(page);
      for (const path of [
        '/review/components/payments',
        '/pages',
        '/pages/components/payments',
        '/problems',
      ]) {
        await page.goto(new URL(path, page.url()).href);
        await expect(page.getByRole('heading', { level: 1 }).last()).toBeVisible();
        await check(page);
      }
      await page.goto(new URL('/pages', page.url()).href);
      await page.getByRole('searchbox').fill('charges');
      await expect(page.getByText('charges', { exact: true })).toBeVisible();
      await check(page);
    });

    test('removing a page asks in an accessible dialog', async ({ open, comb }) => {
      fill(comb);
      const page = await open('/pages/inbox/1');
      await page.getByRole('button', { name: 'More' }).click();
      await page.getByRole('menuitem', { name: 'Remove…' }).click();
      await expect(page.getByRole('dialog')).toBeVisible();
      // So that Enter does not take away what nobody can bring back.
      await expect(page.getByRole('button', { name: 'Cancel' })).toBeFocused();
      await check(page);
      await page.keyboard.press('Escape');
      await expect(page.getByRole('button', { name: 'More' })).toBeFocused();
    });
  });
}

test('a whole queue is reviewed from the keyboard', async ({ open, comb }) => {
  fill(comb);
  const page = await open();
  await page.getByRole('textbox', { name: 'Reason' }).focus();
  await page.keyboard.type('One is enough.');
  await page.keyboard.press('Enter');
  for (const name of ['Payments', 'A note from Curator agent']) {
    await expect(page.getByRole('heading', { name, level: 1 })).toBeFocused();
    const done = page.getByRole('button', { name: 'Mark as reviewed' });
    while (!(await done.evaluate((button) => button === document.activeElement)))
      await page.keyboard.press('Tab');
    await page.keyboard.press('Enter');
  }
  await expect(page.getByText('Everything is reviewed')).toBeVisible();
  expect(comb.commands.map(({ op }) => op)).toEqual(['decide', 'review', 'review']);
});

test('the evidence is beside the text, and a number leads to it', async ({ open, comb }) => {
  fill(comb);
  const page = await open('/pages/components/payments');
  const number = page.getByRole('link', { name: 'Evidence 1' });
  const card = page.getByRole('article', { name: 'Evidence 1' });
  const beside = async () => (await card.boundingBox())!.x > (await number.boundingBox())!.x;
  expect(await beside()).toBe(true);
  await number.click();
  await expect(card).toBeFocused();
  await page.setViewportSize({ width: 700, height: 800 });
  await expect.poll(beside).toBe(false);
});

test('nothing is cut off on a phone', async ({ open, comb }) => {
  fill(comb);
  const page = await open();
  await page.setViewportSize({ width: 360, height: 700 });
  const overflow = () =>
    page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
  const views = page.getByRole('navigation', { name: 'Views' });
  for (const name of [/^To review/, 'Pages', 'Problems']) {
    await views.getByRole('link', { name }).click();
    expect(await overflow()).toBe(0);
  }
  await views.getByRole('link', { name: /^To review/ }).click();
  // The list comes first, and a page takes its place.
  await expect(page.getByRole('heading', { name: 'To review' })).toBeVisible();
  await page.getByRole('link', { name: 'Payments Component' }).click();
  await expect(page.getByRole('heading', { name: 'To review' })).toBeHidden();
  await expect(page.getByRole('button', { name: 'Mark as reviewed' })).toBeInViewport();
  expect(await overflow()).toBe(0);
  await page
    .getByRole('region', { name: 'The page to review' })
    .getByRole('link', { name: 'To review' })
    .click();
  await expect(page.getByRole('heading', { name: 'To review' })).toBeVisible();
});
