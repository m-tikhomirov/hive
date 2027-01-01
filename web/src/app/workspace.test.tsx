import { MockHive } from '@/testing/mock-hive';
import { openApp } from '@/testing/render';
import { darkSystem } from '@shared/testing/system';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';

const question = {
  title: 'Ship it?',
  message: 'The tests pass.',
  schema: { properties: { when: { type: 'string', enum: ['now', 'later'] } }, required: ['when'] },
};

describe('the hive', () => {
  it('shows each agent with its state, and counts', async () => {
    const hive = new MockHive();
    hive.start(hive.add({ name: 'Juniper' }));
    hive.ask(hive.add({ name: 'Fern' }), question);
    openApp({ hive });
    expect(await screen.findByRole('heading', { name: '1 agent working' })).toBeVisible();
    expect(screen.getByText(/1 needs you/)).toBeVisible();
    const comb = screen.getByRole('group', { name: 'Honeycomb' });
    expect(within(comb).getByRole('link', { name: 'Juniper, working' })).toBeVisible();
    expect(within(comb).getByRole('link', { name: 'Fern, needs you' })).toBeVisible();
    await waitFor(() => expect(document.title).toBe('(1) Hive'));
  });

  it('opens a conversation beside it, and closes it', async () => {
    const hive = new MockHive();
    const id = hive.add({ name: 'Juniper', task: 'Look at **this**' });
    const { user, navigation } = openApp({ hive });
    await user.click(await screen.findByRole('link', { name: 'Juniper, idle' }));
    expect(navigation.path()).toBe(`/hive/${id}`);
    const pane = await screen.findByRole('region', { name: 'Conversation with Juniper' });
    expect(await within(pane).findByText('this')).toBeVisible();
    await user.click(within(pane).getByRole('button', { name: 'Close' }));
    expect(navigation.path()).toBe('/');
  });
});

describe('needs you', () => {
  it('collects every question and takes the answers', async () => {
    const hive = new MockHive();
    const fern = hive.add({ name: 'Fern' });
    const approval = hive.ask(fern, question);
    const { user } = openApp({ hive, path: '/needs-you' });
    const item = await screen.findByRole('article', { name: 'Fern is asking' });
    await user.click(await within(item).findByRole('button', { name: 'now' }));
    expect(await screen.findByText('All answered')).toBeVisible();
    expect(hive.commands).toEqual([
      { op: 'respond', approval_id: approval, action: 'accept', content: { when: 'now' } },
    ]);
  });

  it('can load a question again', async () => {
    const hive = new MockHive();
    const approval = hive.ask(hive.add({ name: 'Fern' }), question);
    const app = openApp({ hive, path: '/machines' });
    app.server.refuse(`/api/approvals/${approval}`, 503, { message: 'Hive is busy.' });
    await app.user.click(screen.getByRole('link', { name: /Needs you/ }));
    expect(await screen.findByText('Hive is busy.')).toBeVisible();
    await app.user.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByRole('button', { name: 'now' })).toBeVisible();
  });
});

describe('machines', () => {
  it('show who works where, and which are away', async () => {
    const hive = new MockHive();
    hive.nodes = [
      { alias: 'mac', local: true },
      {
        alias: 'studio',
        online: true,
        projects: { api: { roles: ['lead'] } },
        combs: [{ name: 'notes' }],
      },
      { alias: 'lab', online: false },
    ];
    hive.add({ name: 'Juniper', node: 'studio' });
    openApp({ hive, path: '/machines' });
    expect(await screen.findByText(/2 connected, 1 offline/)).toBeVisible();
    const list = screen.getByRole('list', { name: 'Agents on studio' });
    expect(within(list).getByRole('link', { name: 'Juniper' })).toBeVisible();
    expect(screen.getByText('notes')).toBeVisible();
  });
});

describe('logins', () => {
  it('show how much of each limit is used', async () => {
    const hive = new MockHive();
    hive.logins = {
      ...hive.logins,
      usage: [{ auth: 'main', windows: [{ name: 'weekly', minutes: 10_080, used_percent: 93 }] }],
    };
    openApp({ hive, path: '/logins' });
    const meter = await screen.findByRole('meter', { name: 'Per week' });
    expect(meter).toHaveAttribute('aria-valuetext', '93% used');
  });

  it('say how to add the first one', async () => {
    const hive = new MockHive();
    hive.logins = { profiles: [], groups: [], usage: [] };
    openApp({ hive, path: '/logins' });
    expect(await screen.findByText('No logins yet')).toBeVisible();
  });
});

describe('a new agent', () => {
  it('starts with a task and opens', async () => {
    const { user, hive } = openApp();
    await user.click(await screen.findByRole('button', { name: 'New agent' }));
    const dialog = screen.getByRole('dialog', { name: 'New agent' });
    await user.click(within(dialog).getByRole('button', { name: 'Start agent' }));
    expect(within(dialog).getByText('Say what it should do.')).toBeVisible();
    expect(within(dialog).getByLabelText('What should it do?')).toHaveFocus();
    await user.type(within(dialog).getByLabelText('What should it do?'), 'Tidy up');
    await user.type(within(dialog).getByLabelText('Name (optional)'), 'Hazel');
    await user.click(within(dialog).getByRole('radio', { name: /Reviewer/ }));
    await user.click(within(dialog).getByRole('radio', { name: /Read only/ }));
    await user.click(within(dialog).getByRole('button', { name: 'Start agent' }));
    expect(await screen.findByRole('region', { name: 'Conversation with Hazel' })).toBeVisible();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(hive.commands).toEqual([
      {
        op: 'spawn',
        body: 'Tidy up',
        name: 'Hazel',
        role: 'reviewer',
        sandbox: 'read-only',
        cwd: '/work/project',
      },
    ]);
  });

  it('starts once when it is tried again in a new form', async () => {
    const { user, hive, server } = openApp();
    server.loseAnswers('/api/commands', 4);
    const fill = async () => {
      await user.click(await screen.findByRole('button', { name: 'New agent' }));
      await user.type(screen.getByLabelText('What should it do?'), 'Tidy up');
      await user.click(screen.getByRole('button', { name: 'Start agent' }));
    };
    await fill();
    await screen.findByRole('alert');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await fill();
    expect(await screen.findByRole('region', { name: /^Conversation with/ })).toBeVisible();
    expect(hive.commands).toHaveLength(1);
  });

  it('starts once, also when the form changes before the answer', async () => {
    const { user, hive, server } = openApp();
    const answer = server.hold('/api/commands');
    await user.click(await screen.findByRole('button', { name: 'New agent' }));
    await user.type(screen.getByLabelText('What should it do?'), 'Tidy up');
    await user.click(screen.getByRole('button', { name: 'Start agent' }));
    await user.type(screen.getByLabelText('What should it do?'), ' well');
    expect(screen.getByRole('button', { name: 'Starting…' })).toBeDisabled();
    await user.type(screen.getByLabelText('Name (optional)'), 'Hazel{Enter}');
    act(answer);
    expect(await screen.findByRole('region', { name: /^Conversation with/ })).toBeVisible();
    expect(hive.commands).toMatchObject([{ body: 'Tidy up' }]);
  });

  it('gets a role on another machine, also after it had none here', async () => {
    const hive = new MockHive();
    hive.nodes = [
      { alias: 'mac', local: true },
      { alias: 'studio', projects: { api: { roles: ['lead'] } }, online: true },
    ];
    const { user } = openApp({ hive });
    await user.click(await screen.findByRole('button', { name: 'New agent' }));
    await user.type(screen.getByLabelText('What should it do?'), 'Tidy up');
    await user.click(await screen.findByRole('radio', { name: 'No role' }));
    await user.selectOptions(screen.getByLabelText('Machine'), 'studio');
    expect(screen.getByRole('radio', { name: 'Lead' })).toBeChecked();
    await user.click(screen.getByRole('button', { name: 'Start agent' }));
    await waitFor(() => expect(hive.commands).toMatchObject([{ node: 'studio', role: 'lead' }]));
  });

  it('never starts elsewhere when its machine goes away', async () => {
    const hive = new MockHive();
    const studio = { alias: 'studio', projects: { api: { roles: ['lead'] } } };
    const online = [
      { alias: 'mac', local: true },
      { ...studio, online: true },
    ];
    hive.nodes = online;
    const { user } = openApp({ hive });
    await user.click(await screen.findByRole('button', { name: 'New agent' }));
    await user.selectOptions(screen.getByLabelText('Machine'), 'studio');
    await user.type(screen.getByLabelText('What should it do?'), 'Tidy up');
    act(() =>
      hive.setNodes([
        { alias: 'mac', local: true },
        { ...studio, online: false },
      ]),
    );
    const machine = screen.getByLabelText('Machine');
    await waitFor(() => expect(machine).toHaveAccessibleDescription(/^studio is offline/));
    expect(machine).toHaveValue('studio');
    await user.click(screen.getByRole('button', { name: 'Start agent' }));
    expect(machine).toHaveFocus();
    expect(hive.commands).toEqual([]);
    act(() => hive.setNodes(online));
    await user.click(screen.getByRole('button', { name: 'Start agent' }));
    await waitFor(() => expect(hive.commands).toMatchObject([{ node: 'studio', project: 'api' }]));
  });

  it('keeps the form and points at the problem when Hive refuses', async () => {
    const { user, server } = openApp();
    server.refuse('/api/commands', 422, {
      field: '/cwd',
      message: 'Invalid operation arguments.',
      expected: 'an existing accessible directory',
    });
    await user.click(await screen.findByRole('button', { name: 'New agent' }));
    await user.type(screen.getByLabelText('What should it do?'), 'Tidy up');
    await user.click(screen.getByRole('button', { name: 'Start agent' }));
    const directory = screen.getByLabelText('Directory');
    await waitFor(() =>
      expect(directory).toHaveAccessibleDescription(
        'Hive expects an existing accessible directory.',
      ),
    );
    expect(directory).toHaveFocus();
    await user.type(directory, '/web');
    expect(directory).not.toHaveAccessibleDescription();
    expect(screen.getByLabelText('What should it do?')).toHaveValue('Tidy up');
  });
});

describe('the finder', () => {
  it('opens on keyboards with other letters, and wherever K is', async () => {
    const { user } = openApp();
    const open = (init: KeyboardEventInit) => {
      act(
        () => void document.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, ...init })),
      );
      return screen.queryByRole('combobox');
    };
    expect(open({ key: 'л', code: 'KeyK', metaKey: true })).toBeVisible();
    await user.keyboard('{Escape}');
    act(
      () =>
        void screen.queryByRole('dialog')?.dispatchEvent(new Event('cancel', { cancelable: true })),
    );
    expect(screen.queryByRole('combobox')).toBeNull();
    // On a Dvorak keyboard, the key in this place types a T.
    expect(open({ key: 't', code: 'KeyK', metaKey: true })).toBeNull();
    expect(open({ key: 'k', code: 'KeyV', ctrlKey: true })).toBeVisible();
  });

  it('goes to an agent or a page from the keyboard', async () => {
    const hive = new MockHive();
    const wren = hive.add({ name: 'Wren', role: 'reviewer' });
    hive.add({ name: 'Juniper' });
    const { user, navigation } = openApp({ hive });
    await screen.findByRole('link', { name: 'Wren, idle' });
    await user.keyboard('{Meta>}k{/Meta}');
    await user.keyboard('review');
    expect(screen.getAllByRole('option')).toHaveLength(1);
    await user.keyboard('{Enter}');
    expect(navigation.path()).toBe(`/hive/${wren}`);
    await user.keyboard('{Control>}k{/Control}');
    await user.keyboard('zzz');
    expect(screen.getByText('Nothing found.')).toBeVisible();
    await user.clear(screen.getByRole('combobox'));
    await user.keyboard('{ArrowUp}{Enter}');
    expect(navigation.path()).toBe('/logins');
  });
});

describe('colors', () => {
  const click = (name: string) => userEvent.click(screen.getByRole('button', { name }));
  const shown = () => document.documentElement.dataset.theme;

  it('change with every click, and follow the system again at its own colors', async () => {
    openApp();
    await click('Switch to dark colors');
    expect(shown()).toBe('dark');
    expect(localStorage.getItem('hive.theme')).toBe('dark');
    await click('Switch to light colors');
    expect(shown()).toBeUndefined();
    expect(localStorage.getItem('hive.theme')).toBeNull();
  });

  it('change with every click after the system has changed', async () => {
    openApp();
    act(() => {
      darkSystem.matches = true;
      darkSystem.dispatchEvent(new Event('change'));
    });
    await click('Switch to light colors');
    expect(shown()).toBe('light');
    await click('Switch to dark colors');
    expect(shown()).toBeUndefined();
  });
});

describe('an unknown address', () => {
  it('leads to the hive', () => {
    openApp({ path: '/nowhere' });
    act(() => undefined);
    expect(screen.getByRole('region', { name: 'Agents by machine' })).toBeVisible();
  });
});
