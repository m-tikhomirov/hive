import { ApiError, ContractError, NetworkError } from '@shared/api/errors';
import { frame, type Frame } from '@/api/schema';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { openConversation } from './conversation';
import { applyFrame, createLiveStore, emptyState } from './store';

const workspace: Frame = { type: 'workspace', connection: 'live', tree: null, error: null };

/** Each connection takes the next script: lines, then how it ends. */
function scripted(...scripts: { lines?: (Frame | null)[]; end?: Error | 'open' }[]) {
  const calls: (string | null)[] = [];
  const store = createLiveStore({
    async *events(agent, signal) {
      calls.push(agent);
      const { lines = [], end = 'open' } = scripts.shift() ?? {};
      yield* lines;
      if (end !== 'open') throw end;
      await new Promise((_, reject) => {
        signal.addEventListener('abort', () => reject(new DOMException('Gone', 'AbortError')));
      });
    },
  });
  return { store, calls };
}

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe('the live store', () => {
  it('connects again after losing the stream, slower each time', async () => {
    const lost = { end: new NetworkError('gone') };
    const { store, calls } = scripted(lost, lost, { lines: [workspace] });
    store.open(null);
    await vi.advanceTimersByTimeAsync(0);
    expect(store.get().link).toBe('lost');
    await vi.advanceTimersByTimeAsync(300);
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(999);
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1);
    expect(store.get()).toMatchObject({ link: 'open', workspace: { connection: 'live' } });
    store.close();
  });

  it('treats a long silence as a lost stream, and blank lines as life', async () => {
    const { store, calls } = scripted({ lines: [workspace, null] }, { lines: [workspace] });
    store.open(null);
    await vi.advanceTimersByTimeAsync(39_000);
    expect(store.get().link).toBe('open');
    await vi.advanceTimersByTimeAsync(1500);
    expect(calls).toHaveLength(2);
    store.close();
  });

  it('stops when the key is refused', async () => {
    const { store, calls } = scripted({ end: new ApiError(401, 'signed_out', 'No') }, {});
    store.open(null);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(store.get().link).toBe('signed-out');
    expect(calls).toHaveLength(1);
    store.close();
    expect(store.get().link).toBe('signed-out');
  });

  it('stops for good when it cannot understand Hive', async () => {
    const { store, calls } = scripted({ end: new ContractError('Reload the page.') });
    store.open(null);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(store.get().fault).toMatch(/Reload/);
    expect(calls).toHaveLength(1);
  });

  it('goes on without a conversation that the server refuses', async () => {
    const { store, calls } = scripted(
      { end: new ApiError(404, 'not_found', 'There is nothing here.') },
      { lines: [workspace] },
      { lines: [workspace] },
    );
    store.open('no agent');
    await vi.advanceTimersByTimeAsync(60_000);
    expect(calls.slice(0, 2)).toEqual(['no agent', null]);
    expect(store.get()).toMatchObject({ link: 'open', conversation: { phase: 'gone' } });
    store.close();
  });

  it('starts a refused conversation over when it is opened again', async () => {
    const error = { code: 'incompatible_protocol', message: 'No.' } as const;
    const refused = frame.parse({ type: 'refused', agent: 'a', error });
    const { store, calls } = scripted({ lines: [refused] }, {});
    store.open('a');
    await vi.advanceTimersByTimeAsync(0);
    expect(store.get().conversation).toMatchObject({ phase: 'refused', problem: error });
    store.open('a');
    expect(store.get().conversation).toMatchObject({ phase: 'loading', problem: null });
    expect(calls).toEqual(['a', 'a']);
    store.close();
  });

  it('does not tell anyone when nothing has changed', () => {
    const tree = { agents: [{ id: 'a' }], nodes: [{ alias: 'mac', local: true }] };
    const arrive = (observed: number) =>
      frame.parse({
        ...workspace,
        tree: {
          ...tree,
          nodes: [...tree.nodes, { alias: 'lab', online: true, observed_at: observed }],
        },
      });
    const once = applyFrame(emptyState, arrive(1));
    expect(applyFrame(once, arrive(2))).toBe(once);
  });

  it('learns from a conversation how its agent ended', () => {
    const listed = frame.parse({ ...workspace, tree: { agents: [{ id: 'a' }, { id: 'b' }] } });
    const gone = frame.parse({ ...workspace, tree: { agents: [] } });
    const row = { id: 'a', state: 'stopped', ended_at: 5, task_outcome: 'completed' };
    const attach = { agent: row, queued: 0, events: { events: [], older: null } };
    const told = frame.parse({ type: 'snapshot', agent: 'a', attach });
    const open = { ...emptyState, conversation: openConversation('a') };
    const statuses = [listed, gone, told, gone]
      .reduce(applyFrame, open)
      .workspace.agents.map(({ id, status }) => [id, status]);
    expect(statuses).toEqual([
      ['a', 'done'],
      ['b', 'cancelled'],
    ]);
  });

  it('follows one agent at a time', async () => {
    const { store, calls } = scripted({}, {});
    store.open('a');
    store.open('b');
    await vi.advanceTimersByTimeAsync(0);
    expect(calls).toEqual(['a', 'b']);
    expect(store.get().conversation?.agent).toBe('b');
    store.addHistory('a', { events: [], older: 3, history_expired: false }, 9);
    expect(store.get().conversation?.transcript.older).toBeNull();
    store.close();
  });
});
