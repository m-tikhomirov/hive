import { expect, test } from './fixtures';

test('the comb opens a conversation and starts an agent in the picked cell', async ({
  open,
  hive,
}) => {
  const juniper = hive.add({ name: 'Juniper' });
  const page = await open();
  await page.getByRole('link', { name: 'Juniper, idle' }).click();
  await expect(page).toHaveURL(new RegExp(`/hive/${juniper}$`));
  await page.getByRole('button', { name: 'Close' }).click();

  const comb = page.getByRole('group', { name: 'Honeycomb' });
  const box = (await comb.boundingBox())!;
  const spot = { x: box.width / 2, y: box.height - 90 };
  await comb.hover({ position: spot });
  await comb.click({ position: spot });
  await page.getByLabel('What should it do?').fill('Tidy up');
  await page.getByLabel('Name (optional)').fill('Hazel');
  await page.getByRole('button', { name: 'Start agent' }).click();
  await expect(page.getByRole('region', { name: 'Conversation with Hazel' })).toBeVisible();
  await page.getByRole('button', { name: 'Close' }).click();

  const hazel = (await page.getByRole('link', { name: 'Hazel, working' }).boundingBox())!;
  const other = (await page.getByRole('link', { name: 'Juniper, idle' }).boundingBox())!;
  expect(hazel.y).toBeGreaterThan(other.y + other.height);
});

test('selecting an agent keeps the focus, and the comb stands still', async ({ open, hive }) => {
  hive.add({ name: 'Juniper' });
  hive.add({ name: 'Fern' });
  const page = await open();
  const juniper = page.getByRole('link', { name: 'Juniper, idle' });
  await expect(juniper).toBeVisible();
  const comb = page.getByRole('group', { name: 'Honeycomb' });
  /** Cells fade in once. A cell that is drawn anew would do it again. */
  const settling = () =>
    comb.evaluate(
      (element) =>
        element
          .getAnimations({ subtree: true })
          .filter((one) => one.effect?.getTiming().iterations === 1 && one.playState !== 'finished')
          .length,
    );
  await expect.poll(settling).toBe(0);
  await juniper.focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('region', { name: 'Conversation with Juniper' })).toBeVisible();
  await expect(juniper).toBeFocused();
  expect(await settling()).toBe(0);
  await page.getByRole('button', { name: 'Close' }).click();
  await expect(page.getByRole('region', { name: 'Conversation with Juniper' })).toBeHidden();
  expect(await settling()).toBe(0);
});

test('a picked cell only counts on its own machine', async ({ open, hive }) => {
  hive.nodes = [
    { alias: 'mac', local: true },
    { alias: 'studio', online: true, projects: { api: { roles: ['lead'] } } },
  ];
  hive.add({ name: 'Juniper', node: 'mac' });
  hive.add({ name: 'Wren', node: 'studio' });
  const page = await open();
  const middle = async (name: string) => {
    const box = (await page.getByRole('link', { name }).boundingBox())!;
    return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  };
  const away = async (from: string, to: string) => {
    const [a, b] = [await middle(from), await middle(to)];
    return Math.hypot(a.x - b.x, a.y - b.y);
  };
  const juniper = await middle('Juniper, idle');
  const comb = (await page.getByRole('group', { name: 'Honeycomb' }).boundingBox())!;
  // An empty cell below Juniper, and then an agent on the other machine.
  await page.mouse.click(juniper.x, comb.y + comb.height - 90);
  const dialog = page.getByRole('dialog', { name: 'New agent' });
  await dialog.getByLabel('What should it do?').fill('Tidy up');
  await dialog.getByLabel('Name (optional)').fill('Hazel');
  const machine = dialog.getByLabel('Machine');
  await expect(machine).toHaveValue('mac');
  await machine.selectOption('studio');
  await dialog.getByRole('button', { name: 'Start agent' }).click();
  await expect(page.getByRole('region', { name: 'Conversation with Hazel' })).toBeVisible();
  await page.getByRole('button', { name: 'Close' }).click();
  const hazel = 'Hazel, working';
  expect(await away(hazel, 'Wren, idle')).toBeLessThan(await away(hazel, 'Juniper, idle'));
});

test('agents stay where they are while others come and go', async ({ open, hive }) => {
  const ids = ['Ash', 'Birch', 'Cedar', 'Dogwood'].map((name) => hive.add({ name }));
  const page = await open();
  const cedar = page.getByRole('link', { name: 'Cedar, idle' });
  const place = () => cedar.evaluate((link) => link.parentElement?.getAttribute('transform'));
  const before = await place();
  hive.add({ name: 'Elm' });
  hive.end(ids[0]!);
  await expect(page.getByRole('link', { name: 'Elm, idle' })).toBeVisible();
  await page.getByRole('navigation').getByRole('link', { name: 'Machines' }).click();
  await page.getByRole('navigation').getByRole('link', { name: 'Hive' }).click();
  expect(await place()).toBe(before);
});

test('a long conversation stays at the end, and keeps its place in history', async ({
  open,
  hive,
}) => {
  const id = hive.add({ name: 'Juniper' });
  for (let turn = 1; turn <= 30; turn += 1) {
    hive.start(id);
    hive.reply(id, `Answer ${turn}\n\n${'Words. '.repeat(40)}`);
  }
  const page = await open(`/chats/${id}`);
  const log = page.getByRole('log');
  await expect(log.getByText('Answer 30')).toBeInViewport();
  hive.start(id);
  hive.stream(id, 'Streaming now');
  await expect(log.getByText('Streaming now')).toBeInViewport();

  await log.evaluate((element) => element.scrollTo(0, 0));
  const button = log.getByRole('button', { name: 'Show earlier messages' });
  await expect(button).toBeInViewport();
  const first = log.getByText(/^Answer \d+$/).first();
  const name = (await first.textContent())!;
  const above = (await first.boundingBox())!.y;
  await button.click();
  await expect(log.getByText(/^Answer \d+$/).first()).not.toHaveText(name);
  const after = (await log.getByText(name, { exact: true }).boundingBox())!.y;
  expect(Math.abs(after - above)).toBeLessThan(60);
  hive.stream(id, ' and more');
  await expect(log.getByText('Streaming now and more')).not.toBeInViewport();
});

test('a message survives an unreliable connection exactly once', async ({ open, hive, server }) => {
  const id = hive.add({ name: 'Juniper' });
  const page = await open(`/chats/${id}`);
  server.loseAnswers('/api/commands', 2);
  await page.getByRole('textbox', { name: 'Message Juniper' }).fill('Hello');
  await page.getByRole('button', { name: 'Send' }).dblclick();
  await expect(page.getByRole('textbox', { name: 'Message Juniper' })).toHaveValue('');
  expect(hive.commands).toHaveLength(1);

  server.cut({ up: false });
  await expect(page.getByText(/Connecting again/)).toBeVisible();
  hive.reply(id, 'Hello yourself');
  server.up = true;
  await expect(page.getByRole('log').getByText('Hello yourself')).toBeVisible();
  await expect(page.getByText(/Connecting again/)).toBeHidden();
});

test('the back button and a reload lead to the same place', async ({ open, hive }) => {
  const id = hive.add({ name: 'Juniper' });
  const page = await open();
  await page.getByRole('link', { name: 'Juniper, idle' }).click();
  await page.getByRole('button', { name: 'Open full width' }).click();
  await page.reload();
  await expect(page).toHaveURL(new RegExp(`/chats/${id}$`));
  await expect(page.getByRole('region', { name: 'Conversation with Juniper' })).toBeVisible();
  expect(page.url()).not.toContain('key');
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`/hive/${id}$`));
});

test('requests get through however many pages are open', async ({ open, hive, context }) => {
  const id = hive.add({ name: 'Juniper' });
  const first = await open();
  const address = new URL(`/chats/${id}`, first.url()).href;
  const pages = [first];
  while (pages.length < 7) {
    const page = await context.newPage();
    await page.goto(address);
    pages.push(page);
  }
  const notice = pages.at(-1)!.getByText(/open in too many windows/);
  await expect(notice).toBeVisible();
  await expect.poll(() => hive.viewers).toBe(4);

  const box = pages[1]!.getByRole('textbox', { name: 'Message Juniper' });
  await box.fill('Hello');
  await box.press('Enter');
  await expect(box).toHaveValue('');
  expect(hive.commands).toHaveLength(1);

  for (const page of pages.slice(0, 6)) await page.close();
  await expect(notice).toBeHidden();
  await expect(pages.at(-1)!.getByRole('log').getByText('Hello')).toBeVisible();
});
