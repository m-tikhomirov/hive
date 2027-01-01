import type { MockHive } from '@/testing/mock-hive';
import { check } from './accessible';
import { expect, test } from './fixtures';

function fill(hive: MockHive): string {
  hive.nodes = [
    { alias: 'mac', local: true },
    { alias: 'studio', online: true, projects: { api: { roles: ['lead'] } } },
    { alias: 'lab', online: false },
  ];
  hive.logins = {
    profiles: [{ name: 'main', provider: 'codex' }],
    groups: [],
    usage: [{ auth: 'main', windows: [{ name: 'weekly', minutes: 10_080, used_percent: 93 }] }],
  };
  const lead = hive.add({ name: 'Juniper', node: 'mac', role: 'lead' });
  hive.start(lead);
  hive.ran(lead, 'make test', { output: '2 failed', exitCode: 2 });
  hive.stream(lead, 'Looking at `the` [result](https://example.com)');
  const schema = { properties: { version: { type: 'string', title: 'Version' } } };
  hive.ask(hive.add({ name: 'Fern', node: 'mac', parent: lead }), { title: 'Which one?', schema });
  hive.add({ name: 'Wren', node: 'studio', row: { waiting_reason: 'quota' } });
  hive.add({ name: 'Moss', node: 'lab', row: { online: false } });
  hive.end(hive.add({ name: 'Ash', node: 'mac' }));
  return lead;
}

for (const colorScheme of ['light', 'dark'] as const) {
  test.describe(`in ${colorScheme} colors`, () => {
    test.use({ colorScheme });

    test('every page is accessible', async ({ open, hive }) => {
      const lead = fill(hive);
      const page = await open();
      await expect(page.getByRole('link', { name: 'Fern, needs you' })).toBeVisible();
      await check(page);
      for (const path of [
        `hive/${lead}`,
        `chats/${lead}`,
        'chats',
        'needs-you',
        'machines',
        'logins',
      ]) {
        await page.goto(new URL(path, page.url()).href);
        await expect(
          page.getByRole('heading', { level: path.startsWith('hive/') ? 2 : 1 }).last(),
        ).toBeVisible();
        await check(page);
      }
    });

    test('dialogs are accessible', async ({ open, hive }) => {
      fill(hive);
      const page = await open();
      await page.getByRole('button', { name: 'New agent' }).click();
      await page.getByRole('button', { name: 'Start agent' }).click();
      await check(page);
      await page.keyboard.press('Escape');
      await page.keyboard.press('ControlOrMeta+k');
      await expect(page.getByRole('combobox')).toBeFocused();
      await check(page);
    });
  });
}

test('everything works from the keyboard', async ({ open, hive }) => {
  hive.add({ name: 'Juniper' });
  const page = await open();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('link', { name: 'Skip to content' })).toBeFocused();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Tab');
  await page.keyboard.press('Tab');
  await expect(page.getByRole('button', { name: 'New agent' })).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('link', { name: 'Juniper, idle' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('region', { name: 'Conversation with Juniper' })).toBeVisible();
  await expect(page.getByRole('dialog')).toBeHidden();
  await page.getByRole('button', { name: 'More for Juniper' }).focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Enter');
  await expect(page.getByRole('dialog', { name: 'End Juniper?' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(page.getByRole('button', { name: 'More for Juniper' })).toBeFocused();
});

test('nothing is cut off on a phone', async ({ open, hive }) => {
  const lead = fill(hive);
  const page = await open();
  await page.setViewportSize({ width: 360, height: 700 });
  const overflow = () =>
    page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
  for (const name of ['Hive', 'Chats', 'Needs you', 'Machines', 'Logins']) {
    await page.getByRole('navigation').getByRole('link', { name }).click();
    expect(await overflow()).toBe(0);
  }
  await page.goto(new URL(`/hive/${lead}`, page.url()).href);
  await expect(page.getByRole('textbox', { name: 'Message Juniper' })).toBeInViewport();
  await page.getByRole('button', { name: 'Close' }).click();
  await expect(page.getByRole('navigation')).toBeVisible();
});
