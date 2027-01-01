import { MockHive } from '@/testing/mock-hive';
import { openApp } from '@/testing/render';
import { act, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

/** One open conversation; `studio` is another machine. */
async function openChat(
  prepare: (hive: MockHive, id: string) => void = () => undefined,
  { remote = false, row = {} }: { remote?: boolean; row?: object } = {},
) {
  const hive = new MockHive();
  hive.nodes = [
    { alias: 'mac', local: true },
    { alias: 'studio', online: true },
  ];
  const id = hive.add({ name: 'Juniper', node: remote ? 'studio' : 'mac', row: { ...row } });
  prepare(hive, id);
  const app = openApp({ hive, path: `/chats/${id}` });
  const log = await screen.findByRole('log');
  const menu = async () => {
    await app.user.click(screen.getByRole('button', { name: 'More for Juniper' }));
    return screen.getAllByRole('menuitem').map(({ textContent }) => textContent);
  };
  return { ...app, id, log, menu };
}

describe('an agent that failed', () => {
  it('says why, and can be resumed or told something', async () => {
    const { hive, id, log, menu, user } = await openChat((ready, agent) => {
      ready.start(agent);
      ready.fail(agent, 'No credit is left.');
    });
    expect(within(log).getByText(/stopped because of a problem. No credit is left./)).toBeVisible();
    expect(within(log).queryByText(/^Working for/)).toBeNull();
    expect(screen.queryByText(/This agent has ended/)).toBeNull();
    expect(screen.getByText(/It reads messages once you resume it/)).toBeVisible();

    await user.type(screen.getByRole('textbox', { name: 'Message Juniper' }), 'Try again{Enter}');
    await waitFor(() => expect(hive.commands).toHaveLength(1));
    act(() => hive.fail(id, 'No credit is left.'));
    expect(await menu()).toEqual(['Rename', 'Resume', 'End agent']);
    await user.click(screen.getByRole('menuitem', { name: 'Resume' }));
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Resume' }));
    await waitFor(() => expect(hive.commands.at(-1)).toEqual({ op: 'resume', target: id }));
  });
});

describe('the menu', () => {
  it('offers to stop an agent that Hive itself let rest', async () => {
    const { menu } = await openChat(undefined, { row: { state: 'stopped' } });
    expect(await menu()).toEqual(['Rename', 'Stop', 'End agent']);
  });

  it('offers to resume an agent that a person stopped', async () => {
    const { menu } = await openChat((hive, id) => void hive.run('x', { op: 'stop', target: id }));
    expect(await menu()).toEqual(['Rename', 'Resume', 'End agent']);
  });

  it('offers both for a resting agent elsewhere, and never a new name', async () => {
    const { menu } = await openChat((hive, id) => void hive.run('x', { op: 'stop', target: id }), {
      remote: true,
    });
    expect(await menu()).toEqual(['Stop', 'Resume', 'End agent']);
  });
});

describe('JSON', () => {
  it('is laid out in a message and in the output of a tool', async () => {
    const { log } = await openChat((hive, id) => {
      hive.start(id);
      hive.ran(id, 'curl /orders', { output: '{"orders":[{"id":1,"state":"paid"}],"more":false}' });
      hive.reply(
        id,
        'Here it is:\n\n{"version":"1.2","files":["a","b"],"ready":true,"tested":true}',
      );
    });
    const linesOf = (block: Element) =>
      [...block.querySelectorAll('code > span')].map(({ textContent }) => textContent);
    const [output = [], answer = []] = [...log.querySelectorAll('pre')].map(linesOf);
    expect(output).toContain('  "more": false');
    expect(answer).toEqual([
      '{',
      '  "version": "1.2",',
      '  "files": ["a", "b"],',
      '  "ready": true,',
      '  "tested": true',
      '}',
    ]);
    expect(within(log).getByText('Here it is:')).toBeVisible();
  });
});

describe('messages', () => {
  it('say who wrote them', async () => {
    const { hive, id, log } = await openChat();
    const wrote = (sender: unknown, body: string) => act(() => hive.receive(id, sender, body));
    wrote('hive', 'You can go on.');
    wrote('external:phone', 'Hello from afar.');
    wrote('somebody', 'I am gone.');
    expect(await within(log).findByText('Hive')).toBeVisible();
    expect(await within(log).findByText('Someone on another machine')).toBeVisible();
    expect(await within(log).findByText('Another agent')).toBeVisible();
  });

  it('to an agent elsewhere are mentioned, as their words stay there', async () => {
    const { log } = await openChat(undefined, { remote: true });
    expect(within(log).queryByText('Look around')).toBeNull();
    expect(within(log).queryByRole('article')).toBeNull();
    expect(within(log).getAllByText(/message/i).length).toBeGreaterThan(0);
  });
});

describe('a question', () => {
  const schema = {
    properties: { site: { type: 'string', format: 'uri', title: 'Address' } },
    required: ['site'],
  };

  it('keeps what was typed when the stream starts again', async () => {
    const { server, log, user } = await openChat(
      (hive, id) => void hive.ask(id, { title: 'Where?', schema }),
    );
    const field = () => within(log).getByLabelText('Address');
    await user.type(field(), 'https://exa');
    act(() => server.cut({ up: true }));
    await waitFor(() => expect(server.hive.viewers).toBe(1));
    expect(field()).toHaveValue('https://exa');
  });

  it('checks an address before it is sent', async () => {
    const { hive, log, user } = await openChat(
      (ready, id) => void ready.ask(id, { title: 'Where?', schema }),
    );
    const field = within(log).getByLabelText('Address');
    await user.type(field, 'example{Enter}');
    expect(field).toHaveAccessibleDescription(/Enter a full address/);
    await user.clear(field);
    await user.type(field, 'https://example.com{Enter}');
    await waitFor(() => expect(hive.commands).toHaveLength(1));
    expect(hive.commands[0]).toMatchObject({ content: { site: 'https://example.com' } });
  });

  it('with one choice explains it', async () => {
    const when = { type: 'string', enum: ['now', 'later'], description: 'It takes an hour.' };
    const { log } = await openChat(
      (hive, id) =>
        void hive.ask(id, {
          title: 'Ship it?',
          schema: { properties: { when }, required: ['when'] },
        }),
    );
    expect(within(log).getByText('It takes an hour.')).toBeVisible();
    expect(within(log).getByRole('button', { name: 'now' })).toBeVisible();
  });

  it('can be answered with a choice whose value is empty', async () => {
    const model = { type: 'string', oneOf: [{ const: '', title: 'Use default' }] };
    const { hive, log, user } = await openChat(
      (ready, id) =>
        void ready.ask(id, {
          title: 'Which model?',
          schema: { properties: { model }, required: ['model'] },
        }),
    );
    await user.click(within(log).getByRole('button', { name: 'Use default' }));
    await waitFor(() => expect(hive.commands).toHaveLength(1));
    expect(hive.commands[0]).toMatchObject({ action: 'accept', content: { model: '' } });
    expect(await within(log).findByText(/Asked: Which model\? You accepted/)).toBeVisible();
  });

  it('sends the exact number of spaces shown on a choice', async () => {
    const gap = { type: 'string', enum: [' ', '  '] };
    const { hive, log, user } = await openChat(
      (ready, id) => void ready.ask(id, { schema: { properties: { gap } } }),
    );
    expect(within(log).getByRole('button', { name: 'Leave empty: “␣”' })).toBeVisible();
    await user.click(within(log).getByRole('button', { name: 'Leave empty: “␣␣”' }));
    await waitFor(() => expect(hive.commands).toHaveLength(1));
    expect(hive.commands[0]).toMatchObject({ action: 'accept', content: { gap: '  ' } });
  });

  it('keeps an answer named Decline separate from declining the question', async () => {
    const reply = { type: 'string', oneOf: [{ const: 'no', title: ' Decline ' }] };
    const { hive, log, user } = await openChat(
      (ready, id) => void ready.ask(id, { schema: { properties: { reply }, required: ['reply'] } }),
    );
    expect(within(log).getByRole('button', { name: 'Decline' })).toBeVisible();
    await user.click(within(log).getByRole('radio', { name: 'Decline' }));
    await user.click(within(log).getByRole('button', { name: 'Send answer' }));
    await waitFor(() => expect(hive.commands).toHaveLength(1));
    expect(hive.commands[0]).toMatchObject({ action: 'accept', content: { reply: 'no' } });
  });
});
