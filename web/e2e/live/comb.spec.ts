import { expect, test as base, type Page } from '@playwright/test';
import { launched, linked } from './process';

const test = base.extend<{ app: Page }, { link: string }>({
  link: [
    async ({}, provide) =>
      launched('comb.py', (ready) => linked((ready as { command: string[] }).command, provide)),
    { scope: 'worker', timeout: 120_000 },
  ],
  app: async ({ page, link }, provide) => {
    await page.goto(link);
    await expect(page.getByRole('navigation', { name: 'Views' })).toBeVisible();
    await provide(page);
  },
});

const views = (app: Page) => app.getByRole('navigation', { name: 'Views' });

test('a queue is worked through, and Comb remembers it', async ({ app }) => {
  await expect(views(app).getByRole('link', { name: 'To review 5' })).toBeVisible();
  await expect(app.getByRole('heading', { name: 'Merge two pages' })).toBeVisible();
  await app.getByRole('textbox', { name: 'Reason' }).fill('One is enough.');
  await app.getByRole('button', { name: 'Accept' }).click();

  await expect(app.getByRole('heading', { name: 'Orders', level: 1 })).toBeFocused();
  await app.getByRole('button', { name: 'Mark as reviewed' }).click();
  await expect(app.getByRole('heading', { name: 'Payments', level: 1 })).toBeFocused();
  await expect(app.getByRole('article', { name: 'Evidence 1' })).toContainText('retry.rs');
  await app.getByRole('button', { name: 'Mark as reviewed' }).click();

  // A person wrote this one, so only what an agent added to it is new.
  await expect(app.getByRole('heading', { name: 'Retries', level: 1 })).toBeFocused();
  await expect(app.getByText('Last reviewed')).toBeVisible();
  await expect(app.getByRole('article', { name: 'Evidence 1' })).toContainText('New');
  await app.getByRole('button', { name: 'Mark as reviewed' }).click();

  await expect(app.getByText('The staging index is old.').first()).toBeVisible();
  await app.getByRole('button', { name: 'More' }).click();
  await app.getByRole('menuitem', { name: 'Remove…' }).click();
  await app.getByRole('dialog').getByRole('button', { name: 'Remove' }).click();
  await expect(app.getByText('Everything is reviewed')).toBeVisible();

  await app.reload();
  await expect(app.getByText('Everything is reviewed')).toBeVisible();
  await views(app).getByRole('link', { name: 'Pages' }).click();
  await app.getByRole('link', { name: 'Merge two pages' }).click();
  await expect(app.getByText(/Accepted by you: One is enough./)).toBeVisible();
  await expect(app.getByRole('article', { name: 'Evidence 1' })).toContainText('Decision');
});

test('pages are found, read and followed', async ({ app }) => {
  await views(app).getByRole('link', { name: 'Pages' }).click();
  await app.getByRole('searchbox').fill('repeated');
  await expect(app.getByText('repeated', { exact: true })).toBeVisible();
  await expect(app.getByText(/found by their words/)).toBeVisible();
  await app.getByRole('link', { name: /^Payments/ }).click();
  const from = app.getByRole('navigation', { name: 'Linked from' });
  await from.getByRole('link', { name: 'Orders' }).click();
  await expect(app.getByText(/^Depends on/)).toBeVisible();
});

test('a check finds the page that does not exist', async ({ app }) => {
  await views(app).getByRole('link', { name: 'Problems' }).click();
  const broken = app.getByRole('region', { name: 'Links to pages that don’t exist' });
  await expect(broken.getByRole('link', { name: 'Orders' })).toBeVisible();
});
