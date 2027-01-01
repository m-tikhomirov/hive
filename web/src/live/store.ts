/**
 * Everything Hive pushes to the page, kept in one place. Each new stream
 * starts with the complete current state, so reconnecting needs no memory.
 */
import type { Api } from '@/api/client';
import { ApiError, ContractError, describe, signedOut } from '@shared/api/errors';
import type { EventPage, Frame } from '@/api/schema';
import { replaceEqualDeep } from '@tanstack/react-query';
import { addHistory, applyConversation, openConversation, type Conversation } from './conversation';
import { applyWorkspace, emptyWorkspace, withOutcome, type Workspace } from './workspace';

export interface LiveState {
  /** The page's own connection to hivectl web. */
  link: 'connecting' | 'open' | 'lost' | 'signed-out';
  /** Set when reloading is the only way forward. */
  fault: string | null;
  workspace: Workspace;
  conversation: Conversation | null;
}

export interface LiveStore {
  get: () => LiveState;
  subscribe: (listener: () => void) => () => void;
  /**
   * Follow the workspace and, when given, one agent's conversation. Opening one
   * again that Hive has stopped following starts it over.
   */
  open: (agent: string | null) => void;
  /** Stop following; what is on screen stays. */
  close: () => void;
  /** Show the page of history that was requested with `before`. */
  addHistory: (agent: string, page: EventPage, before: number) => void;
}

const RETRY_DELAYS = [300, 1000, 2000];
const LONGEST_DELAY = 5000;
/** The server sends a blank line every 15 seconds; silence means a dead link. */
const SILENCE_LIMIT = 40_000;

export const emptyState: LiveState = {
  link: 'connecting',
  fault: null,
  workspace: emptyWorkspace,
  conversation: null,
};

/** What did not change stays the same object, so that nothing renders for it. */
export function applyFrame(state: LiveState, frame: Frame): LiveState {
  if (frame.type === 'workspace') {
    const workspace = replaceEqualDeep(state.workspace, applyWorkspace(state.workspace, frame));
    return workspace === state.workspace ? state : { ...state, workspace };
  }
  if (!state.conversation) return state;
  const conversation = applyConversation(state.conversation, frame);
  const workspace = withOutcome(state.workspace, conversation.details);
  return { ...state, conversation, workspace: replaceEqualDeep(state.workspace, workspace) };
}

export function createLiveStore(api: Pick<Api, 'events'>): LiveStore {
  let state = emptyState;
  let stream: AbortController | null = null;
  const listeners = new Set<() => void>();

  const set = (next: LiveState) => {
    if (next === state) return;
    state = next;
    listeners.forEach((listener) => listener());
  };

  /** Show what arrives until the stream ends, and tell whether to try again. */
  async function read(agent: string | null, signal: AbortSignal, onLine: () => void) {
    try {
      for await (const frame of watched(api, agent, signal)) {
        onLine();
        const next = frame ? applyFrame(state, frame) : state;
        set(next.link === 'open' ? next : { ...next, link: 'open' });
      }
    } catch (error) {
      if (signal.aborted || !isFinal(error)) return !signal.aborted;
      if (signedOut(error)) set({ ...state, link: 'signed-out' });
      else if (agent === null || !(error instanceof ApiError)) {
        set({ ...state, fault: describe(error) });
      } else {
        // Without this conversation, the workspace can still be followed.
        set(applyFrame(state, { type: 'refused', agent, error }));
        void follow(null, signal);
      }
      return false;
    }
    return !signal.aborted;
  }

  async function follow(agent: string | null, signal: AbortSignal) {
    let failures = 0;
    const onLine = () => {
      failures = 0;
    };
    while (await read(agent, signal, onLine)) {
      set({ ...state, link: 'lost' });
      await pause(RETRY_DELAYS[failures] ?? LONGEST_DELAY, signal);
      failures += 1;
    }
  }

  return {
    get: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    open(agent) {
      stream?.abort();
      stream = new AbortController();
      const { conversation } = state;
      const over = conversation?.phase === 'refused' || conversation?.phase === 'gone';
      if (conversation?.agent !== agent || over) {
        set({ ...state, conversation: agent === null ? null : openConversation(agent) });
      }
      void follow(agent, stream.signal);
    },
    close() {
      stream?.abort();
      stream = null;
    },
    addHistory(agent, page, before) {
      const { conversation } = state;
      if (conversation?.agent !== agent) return;
      set({ ...state, conversation: addHistory(conversation, page, before) });
    },
  };
}

/** Whether asking again would get the same answer. */
const isFinal = (error: unknown): boolean =>
  error instanceof ContractError || (error instanceof ApiError && !error.unconfirmed);

/** The stream, ended once it has been silent for too long. */
async function* watched(
  api: Pick<Api, 'events'>,
  agent: string | null,
  parent: AbortSignal,
): AsyncGenerator<Frame | null> {
  const controller = new AbortController();
  const signal = AbortSignal.any([parent, controller.signal]);
  const silence = () => setTimeout(() => controller.abort(), SILENCE_LIMIT);
  let timer = silence();
  try {
    for await (const frame of api.events(agent, signal)) {
      clearTimeout(timer);
      timer = silence();
      yield frame;
    }
  } finally {
    clearTimeout(timer);
    controller.abort();
  }
}

function pause(milliseconds: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const timer = setTimeout(done, milliseconds);
    function done() {
      clearTimeout(timer);
      signal.removeEventListener('abort', done);
      resolve();
    }
    signal.addEventListener('abort', done);
  });
}
