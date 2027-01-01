import { test as base, expect, type Page } from '@playwright/test';
import { launched, linked } from './process';

/** What `hive.py` prints once its daemon is ready. */
interface Hive {
  binary: string;
  state: string;
  project: string;
}

interface Worker {
  /** A daemon of its own, with an agent provider that does what its messages say. */
  hive: Hive;
  /** The link that `hivectl web` printed. */
  link: string;
}

interface Fixtures {
  /** The page, opened through the printed link. */
  app: Page;
}

export const test = base.extend<Fixtures, Worker>({
  hive: [
    async ({}, provide) => launched('hive.py', (ready) => provide(ready as Hive)),
    { scope: 'worker', timeout: 120_000 },
  ],
  link: [
    async ({ hive }, provide) =>
      linked([hive.binary, '--state-dir', hive.state], provide, hive.project),
    { scope: 'worker', timeout: 120_000 },
  ],
  app: async ({ page, link }, provide) => {
    await page.goto(link);
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
    await provide(page);
  },
});
export { expect };
