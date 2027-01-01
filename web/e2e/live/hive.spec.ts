import type { Page } from '@playwright/test';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { expect, test } from './fixtures';

/** The mock provider does what the message says, for example `reply: text`. */
async function start(app: Page, name: string, task: string) {
  await app.getByRole('button', { name: 'New agent' }).click();
  const dialog = app.getByRole('dialog', { name: 'New agent' });
  await dialog.getByLabel('What should it do?').fill(task);
  await dialog.getByLabel('Name (optional)').fill(name);
  await dialog.getByRole('radio', { name: 'Implementor' }).check({ force: true });
  await dialog.getByRole('button', { name: 'Start agent' }).click();
  await expect(dialog).toBeHidden();
  const pane = app.getByRole('region', { name: `Conversation with ${name}` });
  await expect(pane).toBeVisible();
  return { pane, log: pane.getByRole('log'), box: pane.getByRole('textbox') };
}

test('an agent is started, answers and can be told more', async ({ app }) => {
  const { log, box } = await start(app, 'Hazel', 'reply: Hello **from Hive**');
  await expect(log.getByText('from Hive').last()).toBeVisible();
  await expect(log.getByText('echo live')).toBeVisible();
  await expect(app.getByRole('link', { name: 'Hazel, idle' })).toBeVisible();

  const answer = 'one two three four five six seven eight nine ten';
  await box.fill(`reply: ${answer}`);
  await box.press('Enter');
  await expect(box).toHaveValue('');
  // The command and the answer's text appear once each, below the message itself.
  await expect(log.getByText(answer)).toHaveCount(2);
  await expect(log.getByText('echo live')).toHaveCount(2);
  await expect(log.getByText(/^Working/)).toBeHidden();

  await app.reload();
  await expect(log.getByText(answer)).toHaveCount(2);
});

test('a long conversation is read back to its first message', async ({ app }) => {
  const { log, box } = await start(app, 'Cedar', 'reply: the very first');
  await expect(app.getByRole('link', { name: 'Cedar, idle' })).toBeVisible();
  for (let turn = 1; turn <= 24; turn += 1) {
    await box.fill(`reply: turn ${turn}`);
    await box.press('Enter');
    await expect(box).toHaveValue('');
  }
  // The message, and the answer that repeats it.
  await expect(log.getByText(/turn 24$/)).toHaveCount(2, { timeout: 30_000 });
  await expect(app.getByRole('link', { name: 'Cedar, idle' })).toBeVisible();
  await app.reload();
  await expect(log.getByText(/turn 24$/)).toHaveCount(2);
  const earlier = log.getByRole('button', { name: 'Show earlier messages' });
  await expect(earlier).toBeVisible();
  await expect(log.getByText(/the very first$/)).toHaveCount(0);
  await expect(async () => {
    if (await earlier.isVisible()) await earlier.click();
    await expect(earlier).toBeHidden({ timeout: 1000 });
  }).toPass();
  await expect(log.getByText(/the very first$/)).toHaveCount(2);
  await expect(log.getByText(/turn 7$/)).toHaveCount(2);
});

test('a question reaches the person and the answer reaches the agent', async ({ app }) => {
  const question = {
    request_id: 'ship',
    title: 'Ship it?',
    message: 'The tests pass.',
    schema: {
      type: 'object',
      properties: {
        when: { type: 'string', title: 'When', enum: ['now', 'later'] },
        note: { type: 'string', title: 'Note' },
      },
      required: ['when'],
    },
  };
  await start(app, 'Fern', `ask:${JSON.stringify(question)}`);
  await expect(app.getByRole('link', { name: 'Fern, needs you' })).toBeVisible();
  await expect(app).toHaveTitle('(1) Hive');
  await app.getByRole('navigation').getByRole('link', { name: 'Needs you' }).click();
  const item = app.getByRole('article', { name: 'Fern is asking' });
  await item.getByText('now', { exact: true }).click();
  await item.getByLabel('Note (optional)').fill('After lunch');
  await item.getByRole('button', { name: 'Send answer' }).click();
  await expect(app.getByText('All answered')).toBeVisible();
  await app.getByRole('complementary').getByRole('link', { name: 'Fern' }).click();
  await expect(app.getByRole('log').getByText(/You answered:.*After lunch/)).toBeVisible();
});

test('a working agent can be interrupted, stopped, renamed and ended', async ({ app }) => {
  const { pane, log, box } = await start(app, 'Wren', 'hold');
  await expect(app.getByRole('link', { name: 'Wren, working' })).toBeVisible();
  await expect(pane.getByRole('group', { name: 'When to deliver' })).toBeVisible();
  await box.fill('reply: after the turn');
  await box.press('Enter');
  await expect(log.getByText(/waits for this turn to end/)).toBeVisible();
  await pane.getByRole('button', { name: 'Interrupt this turn' }).click();
  await expect(log.getByText('Interrupted')).toBeVisible();
  await expect(log.getByText('after the turn')).toHaveCount(2);

  const choose = async (name: string, action: string, confirm = action) => {
    await app.getByRole('button', { name: `More for ${name}` }).click();
    await app.getByRole('menuitem', { name: action }).click();
    if (action === 'Rename') await app.getByLabel('Name', { exact: true }).fill('Linden');
    await app.getByRole('dialog').getByRole('button', { name: confirm }).click();
    await expect(app.getByRole('dialog')).toBeHidden();
  };
  await choose('Wren', 'Rename');
  await expect(app.getByRole('link', { name: 'Linden, idle' })).toBeVisible();
  await choose('Linden', 'Stop');
  await choose('Linden', 'Resume');
  await choose('Linden', 'End agent');
  await expect(app.getByText(/This agent has ended/)).toBeVisible();
});

test('what Hive refuses is shown where it belongs', async ({ app }) => {
  await app.getByRole('button', { name: 'New agent' }).click();
  await app.getByLabel('What should it do?').fill('reply: no');
  await app.getByRole('textbox', { name: 'Directory' }).fill('/no/such/directory');
  await app.getByRole('button', { name: 'Start agent' }).click();
  await expect(app.getByRole('textbox', { name: 'Directory' })).toHaveAttribute(
    'aria-invalid',
    'true',
  );
  await expect(app.getByLabel('What should it do?')).toHaveValue('reply: no');
});

test('logins and machines come from the daemon', async ({ app }) => {
  await app.getByRole('navigation').getByRole('link', { name: 'Logins' }).click();
  const pool = app.getByRole('region', { name: 'pool' });
  await expect(pool.getByRole('heading', { name: 'mock' })).toBeVisible();
  await app.getByRole('navigation').getByRole('link', { name: 'Machines' }).click();
  await expect(app.getByRole('heading', { name: 'This computer Connected' })).toBeVisible();
});

test('the page is closed to anyone without the link', async ({ app, browser, link }) => {
  expect(app.url()).not.toContain('key');
  const { origin } = new URL(link);
  const stranger = await (await browser.newContext()).newPage();
  await stranger.goto(`${origin}/hive`);
  await expect(stranger.getByRole('heading', { name: 'Open your hive' })).toBeVisible();
  const reply = await stranger.request.get(`${origin}/api/session`);
  expect(reply.status()).toBe(401);
  await stranger.getByLabel('Link').fill(link);
  await stranger.getByRole('button', { name: 'Open' }).click();
  await expect(stranger.getByRole('navigation', { name: 'Views' })).toBeVisible();
});

/** Last, because it takes the daemon away. */
test('a daemon that stops is noticed, and the page keeps what it knew', async ({ app, hive }) => {
  await start(app, 'Ash', 'reply: here');
  await expect(app.getByRole('link', { name: 'Ash, idle' })).toBeVisible();
  await promisify(execFile)(hive.binary, ['--state-dir', hive.state, 'daemon', 'stop']);
  await expect(app.getByText(/Hive is not answering/)).toBeVisible();
  await expect(app.getByRole('link', { name: 'Ash, idle' })).toBeVisible();
  await app.getByRole('textbox', { name: 'Message Ash' }).fill('Are you there?');
  await app.getByRole('button', { name: 'Send' }).click();
  await expect(app.getByRole('alert').last()).toBeVisible({ timeout: 15_000 });
  await expect(app.getByRole('textbox', { name: 'Message Ash' })).toHaveValue('Are you there?');
});
