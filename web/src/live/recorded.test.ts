import { createClient, type Api } from '@/api/client';
import { recordedFrames, recordedReplies } from '@/testing/recorded';
import { describe, expect, it } from 'vitest';
import { openConversation } from './conversation';
import { entries, shownText, type Entry } from './entries';
import { applyFrame, emptyState, type LiveState } from './store';

const said = (entry: Entry): string => {
  switch (entry.kind) {
    case 'message':
      return `you: ${entry.body.split('{')[0] ?? ''}`;
    case 'text':
      return `agent: ${shownText(entry).split('\n')[0] ?? ''}`;
    case 'tool':
      return `${entry.doing.done} ${entry.subject}`;
    case 'question':
      return `asked: ${entry.title ?? ''} ${entry.answers.join()}`;
    default:
      return entry.text;
  }
};

describe('a recorded conversation', () => {
  const frames = recordedFrames();
  const agent = frames.flatMap((one) => (one.type === 'snapshot' ? one.agent : []))[0] ?? '';
  const start: LiveState = { ...emptyState, conversation: openConversation(agent) };

  it('reads as it happened', () => {
    const { workspace, conversation } = frames.reduce(applyFrame, start);
    const shown = conversation ? entries(conversation.transcript) : [];
    expect(shown.map(said)).toMatchInlineSnapshot(`
      [
        "you: reply: Hello **there**",
        "Ran echo live",
        "agent: reply: Hello **there**",
        "you: reply: a few words that arrive one after another",
        "Ran echo live",
        "agent: reply: a few words that arrive one after another",
        "you: ask:",
        "asked: Ship it? now",
        "Ran echo live",
        "agent: Approval d16e2859-3cb9-43c9-b2c4-273658f78d8a ("Ship it?"): accept",
      ]
    `);
    expect(workspace.agents.find(({ id }) => id === agent)).toMatchObject({
      label: 'Hazel',
      role: 'implementor',
      status: 'idle',
    });
    expect(conversation?.approval).toBeNull();
    expect(conversation?.transcript.turnStartedAt).toBeNull();
  });

  it('shows words before they are complete', () => {
    const texts = new Set<string>();
    frames.reduce((state, frame) => {
      const next = applyFrame(state, frame);
      const last = entries(next.conversation!.transcript).at(-1);
      if (last?.kind === 'text' && last.seq === null) texts.add(shownText(last));
      return next;
    }, start);
    expect(texts.size).toBeGreaterThan(5);
    expect([...texts].join('\n')).toMatch(/^reply: a few words that arri$/m);
  });

  it('is unchanged by receiving everything again', () => {
    const once = frames.reduce(applyFrame, start);
    const again = frames.filter(({ type }) => type !== 'live').reduce(applyFrame, once);
    expect(entries(again.conversation!.transcript)).toEqual(entries(once.conversation!.transcript));
  });
});

describe('recorded replies', () => {
  const calls: [keyof typeof recordedReplies, (api: Api) => Promise<unknown>][] = [
    ['session', (api) => api.session()],
    ['choices', (api) => api.choices()],
    ['logins', (api) => api.logins()],
    ['approval', (api) => api.approval('a')],
    ['history', (api) => api.history('a', 8)],
  ];

  it.each(calls)('include a %s the page understands', async (name, call) => {
    const fetch = () => Promise.resolve(Response.json(recordedReplies[name]));
    await expect(call(createClient({ key: null, fetch }))).resolves.toBeDefined();
  });

  it('say of each login whether it can be used', async () => {
    const fetch = () => Promise.resolve(Response.json(recordedReplies.logins));
    const { profiles } = await createClient({ key: null, fetch }).logins();
    expect(profiles).toMatchObject([{ name: 'mock', availability: [{ state: 'available' }] }]);
  });
});
