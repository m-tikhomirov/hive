import { MockHive } from '@/testing/mock-hive';
import { openApp } from '@/testing/render';
import { act, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

async function openChat(prepare: (hive: MockHive, id: string) => void = () => undefined) {
  const hive = new MockHive();
  const id = hive.add({ name: 'Juniper' });
  prepare(hive, id);
  const app = openApp({ hive, path: `/chats/${id}` });
  const log = await screen.findByRole('log');
  const box = screen.queryByRole('textbox', { name: 'Message Juniper' });
  return { ...app, id, log, box: box as HTMLTextAreaElement };
}

describe('a message', () => {
  it('is sent with Enter and answered word by word', async () => {
    const { user, hive, id, log, box } = await openChat();
    await user.type(box, 'First{Shift>}{Enter}{/Shift}second{Enter}');
    await waitFor(() => expect(box).toHaveValue(''));
    expect(hive.commands).toEqual([
      { op: 'send', target: id, body: 'First\nsecond', mode: 'next-turn' },
    ]);
    act(() => hive.stream(id, 'On '));
    act(() => hive.stream(id, 'it'));
    expect(await within(log).findByText('On it')).toBeVisible();
    expect(within(log).getByText(/^Working for/)).toBeVisible();
    act(() => hive.reply(id, 'On it, done.'));
    expect(await within(log).findByText('On it, done.')).toBeVisible();
    await waitFor(() => expect(within(log).queryByText(/^Working for/)).toBeNull());
  });

  it('waits for the turn to end, or goes in right away', async () => {
    const { user, hive, log, box } = await openChat((ready, agent) => ready.start(agent));
    await user.type(box, 'Later{Enter}');
    expect(await within(log).findByText(/waits for this turn to end/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Right away' }));
    await user.type(box, 'Now{Enter}');
    await waitFor(() => expect(hive.commands).toHaveLength(2));
    expect(hive.commands[1]).toMatchObject({ mode: 'steer' });
  });

  it('interrupts an agent that cannot be steered, and says so', async () => {
    const { user, hive, box } = await openChat((ready, agent) => {
      ready.steerable = false;
      ready.start(agent);
    });
    await user.click(screen.getByRole('button', { name: 'Interrupt now' }));
    await user.type(box, 'Stop that{Enter}');
    await waitFor(() => expect(hive.commands[0]).toMatchObject({ mode: 'redirect' }));
  });

  it('is sent once when its answer gets lost', async () => {
    const { user, hive, server, box } = await openChat();
    server.loseAnswers('/api/commands', 1);
    await user.type(box, 'Hello{Enter}');
    await waitFor(() => expect(box).toHaveValue(''));
    expect(hive.commands).toHaveLength(1);
  });

  it('is sent once when it is tried again by hand', async () => {
    const { user, hive, server, box } = await openChat();
    server.loseAnswers('/api/commands', 4);
    await user.type(box, 'Hello{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent("Hive didn't answer");
    expect(box).toHaveValue('Hello');
    await user.type(box, '{Enter}');
    await waitFor(() => expect(box).toHaveValue(''));
    expect(hive.commands).toHaveLength(1);
  });

  it('is sent once when the agent became busy before it is tried again', async () => {
    const { user, hive, server, id, box } = await openChat((ready, agent) => ready.start(agent));
    await user.click(screen.getByRole('button', { name: 'Right away' }));
    act(() => hive.finish(id));
    server.loseAnswers('/api/commands', 4);
    await user.type(box, 'Hello{Enter}');
    await screen.findByRole('alert');
    await user.type(box, '{Enter}');
    await waitFor(() => expect(box).toHaveValue(''));
    expect(hive.commands).toMatchObject([{ body: 'Hello', mode: 'next-turn' }]);
  });

  it('is delivered as chosen now when it never arrived before', async () => {
    const { user, hive, server, id, box } = await openChat((ready, agent) => ready.start(agent));
    await user.click(screen.getByRole('button', { name: 'Right away' }));
    server.up = false;
    await user.type(box, 'Hello{Enter}');
    await screen.findByRole('alert');
    server.up = true;
    act(() => hive.finish(id));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Right away' })).toBeNull());
    await user.type(box, '{Enter}');
    await waitFor(() => expect(box).toHaveValue(''));
    expect(hive.commands).toMatchObject([{ body: 'Hello', mode: 'next-turn' }]);
  });

  it('never interrupts an agent that can no longer be steered', async () => {
    const { user, hive, id, box } = await openChat((ready, agent) => ready.start(agent));
    await user.click(screen.getByRole('button', { name: 'Right away' }));
    hive.steerable = false;
    act(() => hive.ran(id, 'ls'));
    expect(await screen.findByRole('button', { name: 'Interrupt now' })).toBeVisible();
    await user.type(box, 'Hello{Enter}');
    await waitFor(() => expect(hive.commands).toMatchObject([{ mode: 'next-turn' }]));
  });

  it('is sent once when the chat is made wider meanwhile', async () => {
    const hive = new MockHive();
    const id = hive.add({ name: 'Juniper' });
    const { user, server } = openApp({ hive, path: `/hive/${id}` });
    const answer = server.hold('/api/commands');
    const box = () => screen.getByRole('textbox', { name: 'Message Juniper' });
    await user.type(
      await screen.findByRole('textbox', { name: 'Message Juniper' }),
      'Hello{Enter}',
    );
    await user.click(screen.getByRole('button', { name: 'Open full width' }));
    expect(box()).toHaveValue('Hello');
    expect(screen.getByRole('button', { name: 'Sending…' })).toBeDisabled();
    await user.type(box(), '{Enter}');
    act(answer);
    await waitFor(() => expect(box()).toHaveValue(''));
    expect(hive.commands).toHaveLength(1);
  });

  it('is sent once when it is tried again after looking elsewhere', async () => {
    const { user, hive, server, box } = await openChat();
    server.loseAnswers('/api/commands', 4);
    await user.type(box, 'Hello{Enter}');
    await screen.findByRole('alert');
    await user.click(screen.getByRole('link', { name: 'Machines' }));
    await user.click(screen.getByRole('link', { name: 'Chats' }));
    await user.click(screen.getAllByRole('link', { name: /Juniper/ }).at(-1)!);
    const again = await screen.findByRole('textbox', { name: 'Message Juniper' });
    await user.type(again, '{Enter}');
    await waitFor(() => expect(again).toHaveValue(''));
    expect(hive.commands).toHaveLength(1);
  });

  it('is a new one after the box was emptied', async () => {
    const { user, hive, server, box } = await openChat();
    server.loseAnswers('/api/commands', 4);
    await user.type(box, 'Yes{Enter}');
    await screen.findByRole('alert');
    await user.clear(box);
    await user.type(box, 'Yes{Enter}');
    await waitFor(() => expect(box).toHaveValue(''));
    expect(hive.commands).toHaveLength(2);
  });

  it('stays in the box when Hive refuses it, and while looking elsewhere', async () => {
    const { user, server, box } = await openChat();
    server.refuse('/api/commands', 409, { message: 'This agent takes no messages.' });
    await user.type(box, 'Hello{Enter}');
    expect(await screen.findByText('This agent takes no messages.')).toBeVisible();
    await user.click(screen.getByRole('link', { name: 'Machines' }));
    await user.click(screen.getByRole('link', { name: 'Chats' }));
    await user.click(screen.getAllByRole('link', { name: /Juniper/ }).at(-1)!);
    expect(await screen.findByRole('textbox', { name: 'Message Juniper' })).toHaveValue('Hello');
  });
});

describe('the transcript', () => {
  it('loads earlier messages on request', async () => {
    const { user, log } = await openChat((hive, id) => {
      for (let turn = 1; turn <= 20; turn += 1) {
        hive.start(id);
        hive.reply(id, `Answer ${turn}`);
      }
    });
    expect(within(log).queryByText('Look around')).toBeNull();
    await user.click(within(log).getByRole('button', { name: 'Show earlier messages' }));
    expect(await within(log).findByText('Look around')).toBeVisible();
    expect(within(log).queryByRole('button', { name: 'Show earlier messages' })).toBeNull();
    expect(within(log).getAllByText('Answer 20')).toHaveLength(1);
  });

  it('shows commands with their output and failures', async () => {
    const { log } = await openChat((hive, id) => {
      hive.start(id);
      hive.ran(id, 'make test', { output: '2 failed', exitCode: 2 });
      hive.finish(id, 'failed');
    });
    expect(within(log).getByText('make test')).toBeVisible();
    expect(within(log).getByText('exit 2')).toBeVisible();
    expect(within(log).getByText('2 failed')).toBeInTheDocument();
    expect(within(log).getByText('This turn failed.')).toBeVisible();
  });

  it('never loads pictures or runs HTML from an agent', async () => {
    const { log } = await openChat((hive, id) => {
      hive.start(id);
      hive.reply(id, '![chart](https://example.com/a.png) <img src=x> [go](javascript:alert(1))');
    });
    expect(within(log).getByRole('link', { name: 'chart' })).toHaveAttribute(
      'rel',
      'noopener noreferrer',
    );
    expect(log.querySelector('img')).toBeNull();
    expect(within(log).getByText('go')).toHaveAttribute('href', '');
  });

  it('continues after the connection was lost', async () => {
    const { hive, server, id, log } = await openChat();
    act(() => server.cut({ up: false }));
    hive.start(id);
    hive.reply(id, 'While you were away');
    server.up = true;
    expect(
      await within(log).findByText('While you were away', {}, { timeout: 3000 }),
    ).toBeVisible();
    expect(within(log).getAllByText('Look around')).toHaveLength(1);
  });
});

describe('a conversation that Hive stops following', () => {
  const error = { code: 'incompatible_protocol', message: 'Update Hive first.' };

  it('can be read on, and followed again', async () => {
    const { user, hive, id, log } = await openChat();
    act(() => hive.drop(id, error));
    expect(await screen.findByText('Update Hive first.')).toBeVisible();
    expect(within(log).getByText('Look around')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(screen.queryByText('Update Hive first.')).toBeNull());
    expect(await screen.findByText('Look around')).toBeVisible();
  });

  it('can be tried again when it never opened', async () => {
    const hive = new MockHive();
    const id = hive.add({ name: 'Juniper' });
    hive.refusal = error;
    const { user } = openApp({ hive, path: `/chats/${id}` });
    expect(await screen.findByText("This conversation can't be opened")).toBeVisible();
    hive.refusal = null;
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByText('Look around')).toBeVisible();
  });
});

describe('people who listen', () => {
  it('hear about finished answers and questions, not about every word', async () => {
    const { hive, id, log } = await openChat();
    const news = within(log).getByRole('status');
    expect(news).toBeEmptyDOMElement();
    act(() => hive.start(id));
    act(() => hive.stream(id, 'On '));
    expect(news).toBeEmptyDOMElement();
    act(() => hive.reply(id, 'On it'));
    await waitFor(() => expect(news).toHaveTextContent('New message from Juniper'));
    act(() => void hive.ask(id, { title: 'Ship it?' }));
    await waitFor(() => expect(news).toHaveTextContent('Juniper is asking: Ship it?'));
  });

  it('hear when a turn could not be interrupted', async () => {
    const { user, server } = await openChat((hive, id) => hive.start(id));
    server.refuse('/api/commands', 409, { message: 'This turn has just ended.' });
    await user.click(screen.getByRole('button', { name: 'Interrupt this turn' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('This turn has just ended.');
  });
});

describe('a question in a conversation', () => {
  it('checks the form before answering', async () => {
    const { user, hive, log } = await openChat((ready, agent) =>
      ready.ask(agent, {
        title: 'Which version?',
        schema: {
          properties: {
            version: { type: 'string', title: 'Version' },
            notes: { type: 'boolean', title: 'Write notes' },
          },
          required: ['version'],
        },
      }),
    );
    const form = within(log).getByRole('form', { name: 'Which version?' });
    await user.click(within(form).getByRole('button', { name: 'Send answer' }));
    expect(within(form).getByLabelText('Version')).toHaveAccessibleDescription('Needs an answer.');
    expect(within(form).getByLabelText('Version')).toHaveFocus();
    await user.type(within(form).getByLabelText('Version'), '1.2');
    await user.click(within(form).getByRole('checkbox', { name: 'Write notes' }));
    await user.click(within(form).getByRole('button', { name: 'Send answer' }));
    expect(await within(log).findByText(/You answered: 1.2, true/)).toBeVisible();
    expect(hive.commands[0]).toMatchObject({ content: { version: '1.2', notes: true } });
  });

  it('can be declined without filling anything in', async () => {
    const { user, hive, log } = await openChat((ready, agent) =>
      ready.ask(agent, { message: 'Delete the branch?', destructive: true }),
    );
    expect(within(log).getByText("This can't be undone.")).toBeVisible();
    await user.click(within(log).getByRole('button', { name: 'Decline' }));
    expect(await within(log).findByText(/You declined/)).toBeVisible();
    expect(hive.commands[0]).toMatchObject({ action: 'decline' });
  });
});

describe('an agent', () => {
  it('can be interrupted, renamed and ended', async () => {
    const { user, hive, id } = await openChat((ready, agent) => ready.start(agent));
    await user.click(screen.getByRole('button', { name: 'Interrupt this turn' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: /Interrupt/ })).toBeNull());

    await user.click(screen.getByRole('button', { name: 'More for Juniper' }));
    await user.keyboard('{Enter}');
    await user.clear(screen.getByLabelText('Name'));
    await user.type(screen.getByLabelText('Name'), 'Linden{Enter}');
    expect(await screen.findByRole('heading', { name: 'Linden' })).toBeVisible();

    await user.click(screen.getByRole('button', { name: 'More for Linden' }));
    await user.click(screen.getByRole('menuitem', { name: 'End agent' }));
    const dialog = screen.getByRole('dialog', { name: 'End Linden?' });
    await user.click(within(dialog).getByRole('button', { name: 'End agent' }));
    expect(await screen.findByText(/This agent has ended/)).toBeVisible();
    expect(hive.commands.map(({ op }) => op)).toEqual(['interrupt', 'set_name', 'terminate']);
    expect(hive.commands[2]).toEqual({ op: 'terminate', target: id });
  });

  it('can be stopped and resumed', async () => {
    const { user, hive } = await openChat();
    for (const action of ['Stop', 'Resume']) {
      await user.click(screen.getByRole('button', { name: 'More for Juniper' }));
      await user.click(await screen.findByRole('menuitem', { name: action }));
      await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: action }));
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    }
    expect(hive.commands.map(({ op }) => op)).toEqual(['stop', 'resume']);
  });

  it('keeps the question that was asked when its state changes meanwhile', async () => {
    const { user, hive, id } = await openChat();
    await user.click(screen.getByRole('button', { name: 'More for Juniper' }));
    await user.click(screen.getByRole('menuitem', { name: 'Stop' }));
    expect(screen.getByRole('dialog', { name: 'Stop Juniper?' })).toBeVisible();
    // Somebody stops it in a terminal.
    act(() => void hive.run('elsewhere', { op: 'stop', target: id }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    act(() => void hive.run('elsewhere too', { op: 'resume', target: id }));
    await act(() => Promise.resolve());
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('has a menu that the keyboard can leave', async () => {
    const { user } = await openChat();
    const more = screen.getByRole('button', { name: 'More for Juniper' });
    await user.click(more);
    await user.keyboard('{ArrowDown}{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
    expect(more).toHaveFocus();
    await user.keyboard('{Enter}');
    act(() => more.focus());
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
    await user.keyboard('{Enter}');
    await user.tab();
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('may be unknown', async () => {
    openApp({ path: '/chats/gone' });
    expect(await screen.findByText('This agent no longer exists')).toBeVisible();
  });
});
