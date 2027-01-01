import { openApp } from '@/testing/render';
import { sharedLocks } from '@shared/testing/locks';
import { createClient } from '@/api/client';
import { MockHive } from '@/testing/mock-hive';
import { MockServer } from '@/testing/mock-server';
import { LINK_KEY } from '@shared/testing/page-server';
import { act, screen, waitFor } from '@testing-library/react';
import { focusManager } from '@tanstack/react-query';
import { describe, expect, it, onTestFinished, vi } from 'vitest';
import { HIVE } from './product';
import { createKeyring, enter, keyIn } from '@shared/page/session';

describe('a link from the terminal', () => {
  const visit = (hash: string) => ({
    location: { hash, pathname: '/chats', port: '4483' } as Location,
    history: { replaceState } as unknown as History,
  });
  const replaceState = vi.fn();
  const keyring = () => createKeyring(localStorage, HIVE);
  const server = () =>
    createClient({ key: null, fetch: new MockServer(new MockHive()).fetch }).signIn;

  it('is exchanged for a key to keep, and leaves the address bar', async () => {
    expect(await enter(visit(`#key=${LINK_KEY}`), server(), keyring())).toBe('signed-in');
    expect(keyring().get()).toBe('kept-key');
    expect(replaceState).toHaveBeenCalledWith(null, '', '/chats');
  });

  it('may be old in a browser that is signed in', async () => {
    expect(await enter(visit('#key=old'), server(), keyring())).toBe('link-expired');
    keyring().set('kept-key');
    expect(await enter(visit('#key=old'), server(), keyring())).toBe('signed-in');
    expect(await enter(visit(''), server(), keyring())).toBe('signed-in');
  });

  it.each([
    ['http://127.0.0.1:4483/#key=abc-1_2', 'abc-1_2'],
    ['http://localhost:4483/chats#key=abc', 'abc'],
    ['#key=abc', 'abc'],
    [' abc ', 'abc'],
    ['http://127.0.0.1:4483/', null],
    // Another Hive's key must not be sent to this one.
    ['http://127.0.0.1:5000/#key=abc', null],
    ['http://hive.test:4483/#key=abc', null],
  ])('can be pasted whole or as its key: %s', (text, key) => {
    expect(keyIn(text, '4483')).toBe(key);
  });

  it('has no port when that is 80', () => {
    expect(keyIn('http://127.0.0.1/#key=abc', '')).toBe('abc');
    expect(keyIn('http://127.0.0.1:4483/#key=abc', '')).toBeNull();
  });
});

describe('signing in', () => {
  it('asks for the link and opens the hive with it', async () => {
    const { user } = openApp({ entry: 'signed-out' });
    await user.type(screen.getByRole('textbox', { name: 'Link' }), 'wrong{Enter}');
    expect(await screen.findByText('This link does not work here.')).toBeVisible();
    await user.clear(screen.getByRole('textbox', { name: 'Link' }));
    await user.type(
      screen.getByRole('textbox', { name: 'Link' }),
      `http://127.0.0.1:4483/#key=${LINK_KEY}{Enter}`,
    );
    expect(await screen.findByRole('heading', { name: 'No agents yet' })).toBeVisible();
  });

  it('says so for every kind of wrong link, one after the other', async () => {
    const { user, server } = openApp({ entry: 'signed-out' });
    const link = screen.getByRole('textbox', { name: 'Link' });
    const tryWith = async (text: string) => {
      await user.clear(link);
      await user.type(link, `${text}{Enter}`);
    };
    server.up = false;
    await tryWith(LINK_KEY);
    await waitFor(() => expect(link).toHaveAccessibleDescription(/hivectl web/));
    server.up = true;
    await tryWith('http://127.0.0.1:5000/#key=abc');
    await waitFor(() => expect(link).toHaveAccessibleDescription('This link does not work here.'));
    await tryWith('wrong');
    await waitFor(() => expect(link).toHaveAccessibleDescription('This link does not work here.'));
  });

  it('says when a link is used up', () => {
    openApp({ entry: 'link-expired' });
    expect(screen.getByText(/That link no longer works/)).toBeVisible();
  });

  it('is needed again after Hive was started again', async () => {
    const { server, user } = openApp();
    await screen.findByRole('heading', { name: 'No agents yet' });
    server.key = 'another-key';
    act(() => server.cut({ up: true }));
    expect(await screen.findByText(/Hive was started again/)).toBeVisible();
    await user.type(screen.getByRole('textbox', { name: 'Link' }), `${LINK_KEY}{Enter}`);
    expect(await screen.findByRole('heading', { name: 'No agents yet' })).toBeVisible();
  });
});

describe('something that was sent just before Hive’s page was started again', () => {
  /** Hive gets the next command, but its answer is lost, and the next try has an old key. */
  async function interrupt({ server }: ReturnType<typeof openApp>, sent: () => Promise<void>) {
    server.loseAnswers('/api/commands');
    const release = server.hold('/api/commands');
    await sent();
    await waitFor(() => expect(server.hive.commands).toHaveLength(1));
    server.key = 'another-key';
    release();
    await screen.findByText(/Open the link again/);
  }
  const signInAgain = async ({ server, user }: ReturnType<typeof openApp>) => {
    act(() => server.cut({ up: true }));
    await user.type(await screen.findByRole('textbox', { name: 'Link' }), `${LINK_KEY}{Enter}`);
  };

  const box = () => screen.findByRole('textbox', { name: 'Message Juniper' });
  const chat = async () => {
    const hive = new MockHive();
    const id = hive.add({ name: 'Juniper' });
    return { ...openApp({ hive, path: `/chats/${id}` }), box: await box() };
  };

  it.each([
    ['while it was still trying', interrupt],
    [
      'after it gave up',
      async ({ server }: ReturnType<typeof openApp>, sent: () => Promise<void>) => {
        server.loseAnswers('/api/commands', 4);
        await sent();
        await screen.findByRole('alert');
        server.key = 'another-key';
      },
    ],
  ])('is a message that arrives once: %s', async (_, stop) => {
    const app = await chat();
    await stop(app, () => app.user.type(app.box, 'Deploy it{Enter}'));
    await signInAgain(app);
    const again = await box();
    expect(again).toHaveValue('Deploy it');
    await app.user.type(again, '{Enter}');
    await waitFor(() => expect(again).toHaveValue(''));
    expect(app.hive.commands).toHaveLength(1);
  });

  it('is an agent that starts once', async () => {
    const app = openApp();
    const start = async () => {
      await app.user.click(await screen.findByRole('button', { name: 'New agent' }));
      await app.user.type(screen.getByLabelText('What should it do?'), 'Tidy up');
      await app.user.click(screen.getByRole('button', { name: 'Start agent' }));
    };
    await interrupt(app, start);
    await signInAgain(app);
    await start();
    expect(await screen.findByRole('region', { name: /^Conversation with/ })).toBeVisible();
    expect(app.hive.commands).toHaveLength(1);
  });
});

describe('another Hive at the same address', () => {
  /** The one this page knows ends, and another tab signs in at the next one. */
  function replace({ server, keyring }: ReturnType<typeof openApp>) {
    server.key = 'another-key';
    server.hive = new MockHive();
    keyring.set('another-key');
  }
  const chat = async () => {
    const hive = new MockHive();
    const id = hive.add({ name: 'Juniper' });
    const app = openApp({ hive, path: `/chats/${id}` });
    return { ...app, box: await screen.findByRole('textbox', { name: 'Message Juniper' }) };
  };

  it('never gets what was meant for the one before', async () => {
    const app = await chat();
    app.server.loseAnswers('/api/commands', 4);
    await app.user.type(app.box, 'Deploy it{Enter}');
    await screen.findByRole('alert');
    replace(app);
    await app.user.type(app.box, '{Enter}');
    expect(await screen.findByText(/Open the link again/)).toBeVisible();
    expect(app.server.hive.commands).toEqual([]);
    expect(app.box).toHaveValue('Deploy it');
  });

  it('opens with the key that another tab was given, and keeps what was being written', async () => {
    const app = await chat();
    await app.user.type(app.box, 'Half a tho');
    app.server.key = 'another-key';
    app.keyring.set('another-key');
    act(() => app.server.cut({ up: true }));
    await waitFor(() => expect(app.box).not.toBeInTheDocument());
    expect(await screen.findByRole('textbox', { name: 'Message Juniper' })).toHaveValue(
      'Half a tho',
    );
    expect(screen.queryByRole('textbox', { name: 'Link' })).toBeNull();
  });

  it('lets go of what a hidden page was still sending to the one before', async () => {
    onTestFinished(() => focusManager.setFocused(undefined));
    const app = await chat();
    app.server.loseAnswers('/api/commands');
    const release = app.server.hold('/api/commands');
    await app.user.type(app.box, 'Deploy it{Enter}');
    await waitFor(() => expect(app.server.hive.commands).toHaveLength(1));
    focusManager.setFocused(false);
    release();
    app.server.key = 'another-key';
    app.keyring.set('another-key');
    act(() => app.server.cut({ up: true }));
    await waitFor(() => expect(app.box).not.toBeInTheDocument());
    act(() => focusManager.setFocused(true));
    const box = await screen.findByRole('textbox', { name: 'Message Juniper' });
    expect(box).toHaveValue('Deploy it');
    await waitFor(() => expect(screen.getByRole('button', { name: 'Send' })).toBeEnabled());
  });

  it('opens with a new link in the same tab, which does not load the page again', async () => {
    const app = openApp();
    await screen.findByRole('heading', { name: 'No agents yet' });
    app.server.key = 'another-key';
    act(() => app.server.cut({ up: true }));
    expect(await screen.findByText(/Hive was started again/)).toBeVisible();
    act(() => void (window.location.hash = `#key=${LINK_KEY}`));
    expect(await screen.findByRole('heading', { name: 'No agents yet' })).toBeVisible();
    expect(window.location.hash).toBe('');
  });

  it('opens once another tab signs in', async () => {
    const app = openApp();
    await screen.findByRole('heading', { name: 'No agents yet' });
    app.server.key = 'another-key';
    act(() => app.server.cut({ up: true }));
    expect(await screen.findByText(/Hive was started again/)).toBeVisible();
    app.keyring.set('another-key');
    act(() => void window.dispatchEvent(new StorageEvent('storage')));
    expect(await screen.findByRole('heading', { name: 'No agents yet' })).toBeVisible();
  });
});

describe('the connection', () => {
  it('is announced while it is gone, and what was known stays', async () => {
    const app = openApp();
    app.hive.add({ name: 'Juniper' });
    await screen.findByRole('link', { name: 'Juniper, idle' });
    act(() => app.server.cut({ up: false }));
    expect(await screen.findByText(/Connecting again/)).toBeVisible();
    expect(screen.getByRole('link', { name: 'Juniper, idle' })).toBeVisible();
    app.server.up = true;
    await waitFor(() => expect(screen.queryByText(/Connecting again/)).toBeNull(), {
      timeout: 3000,
    });
  });

  it('tells when the daemon itself is away', async () => {
    const { hive } = openApp();
    await screen.findByRole('heading', { name: 'No agents yet' });
    act(() => hive.setConnection('lost'));
    expect(await screen.findByText(/Hive is not answering/)).toBeVisible();
  });

  describe('of a hidden page', () => {
    const look = (state: DocumentVisibilityState) => {
      vi.spyOn(document, 'visibilityState', 'get').mockReturnValue(state);
      act(() => void document.dispatchEvent(new Event('visibilitychange')));
    };
    const asking = () => {
      const hive = new MockHive();
      hive.ask(hive.add({ name: 'Fern' }), { title: 'Ship it?' });
      return hive;
    };

    it('stays in one page, for the count in its title', async () => {
      const { hive } = openApp({ hive: asking() });
      await waitFor(() => expect(document.title).toBe('(1) Hive'));
      vi.useFakeTimers();
      look('hidden');
      await act(() => vi.advanceTimersByTimeAsync(60_000));
      vi.useRealTimers();
      expect(hive.viewers).toBe(1);
      expect(document.title).toBe('(1) Hive');
    });

    it('is let go by every other one, together with the count', async () => {
      sharedLocks().hold('hive.keeper');
      const { hive } = openApp({ hive: asking() });
      await waitFor(() => expect(document.title).toBe('(1) Hive'));
      vi.useFakeTimers();
      look('hidden');
      await act(() => vi.advanceTimersByTimeAsync(9000));
      expect(hive.viewers).toBe(1);
      await act(() => vi.advanceTimersByTimeAsync(2000));
      vi.useRealTimers();
      expect(hive.viewers).toBe(0);
      expect(document.title).toBe('Hive');
      look('visible');
      await waitFor(() => expect(hive.viewers).toBe(1));
      expect(document.title).toBe('(1) Hive');
    });

    it('does not start before somebody looks', async () => {
      sharedLocks().hold('hive.keeper');
      look('hidden');
      const { hive } = openApp();
      await act(() => Promise.resolve());
      expect(hive.viewers).toBe(0);
      look('visible');
      expect(await screen.findByRole('heading', { name: 'No agents yet' })).toBeVisible();
    });
  });

  it('waits while other pages of the browser have taken every place', async () => {
    const release = [1, 2, 3, 4].map((place) => sharedLocks().hold(`hive.place-${place}`));
    const { hive } = openApp();
    expect(await screen.findByText(/open in too many windows/)).toBeVisible();
    expect(hive.viewers).toBe(0);
    release[2]?.();
    expect(await screen.findByRole('heading', { name: 'No agents yet' })).toBeVisible();
    expect(screen.queryByText(/too many windows/)).toBeNull();
    expect(hive.viewers).toBe(1);
  });
});

it('leads to Comb’s page while it runs', async () => {
  const address = 'http://127.0.0.1:2662';
  openApp({ prepare: (server) => (server.neighbour = { name: 'Comb', address }) });
  expect(await screen.findByRole('link', { name: 'Comb' })).toHaveAttribute('href', address);
});
