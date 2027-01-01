import { agentEvent, eventPage, liveItem, type AgentEvent } from '@/api/schema';
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import { emptyTranscript, entries, shownText, type Transcript } from './entries';
import { addLive } from './live-items';
import { addEvents, addOlder, dropLive, startTranscript } from './transcript';

const event = (seq: number, type: string, data: object = {}): AgentEvent =>
  agentEvent.parse({ seq, timestamp: 1000 + seq, type, data });
const events = (...list: AgentEvent[]) => addEvents(emptyTranscript, list);
const live = (transcript: Transcript, ...items: object[]) =>
  addLive(
    transcript,
    items.map((item) => liveItem.parse({ turn_id: 't', ...item })),
  );
const words = (transcript: Transcript) =>
  entries(transcript).map((entry) => {
    if (entry.kind === 'text') return shownText(entry);
    return entry.kind === 'message' ? entry.body : entry.kind;
  });
const text = (item: string, part: string) => ({ kind: 'text', item_id: item, text: part });
const message = (seq: number, item: string, part: string, extra = {}) =>
  event(seq, 'assistant_message', { turn_id: 't', item_id: item, text: part, ...extra });

const ran = (seq: number, item: object, turn = 't') =>
  event(seq, 'tool_completed', { turn_id: turn, item: { id: 'c', ...item } });

describe('finished events', () => {
  it('count once, however often and in whatever pieces they arrive', async () => {
    const all = [
      event(1, 'spawned', { body: 'Go' }),
      event(2, 'turn_started', { turn_id: 't' }),
      message(3, 'm1', 'One'),
      event(4, 'tool_completed', { item: { id: 'c', type: 'commandExecution', command: 'ls' } }),
      message(5, 'm2', 'Two'),
      event(6, 'turn_finished', { turn_id: 't', status: 'completed' }),
    ];
    const slices = fc.array(fc.tuple(fc.nat(6), fc.nat(6)), { maxLength: 8 });
    await fc.assert(
      fc.property(slices, (cuts) => {
        // Deliveries start anywhere that was already reached, as after a reconnect.
        let transcript = emptyTranscript;
        for (const [from, length] of [...cuts, [0, 6]] as const) {
          const start = Math.min(from, transcript.seq);
          transcript = addEvents(transcript, all.slice(start, start + length));
        }
        expect(transcript).toEqual(events(...all));
      }),
    );
  });

  it('mark a message as seen once a turn picks it up', () => {
    const accepted = event(1, 'message_accepted', { id: 'm', sender: 'human', body: 'Hi' });
    expect(events(accepted).finished[0]).toMatchObject({ seen: false });
    const started = event(2, 'turn_started', { message_id: 'm' });
    expect(events(accepted, started).finished[0]).toMatchObject({ seen: true });
    const rejected = event(2, 'steering_rejected', { message_id: 'm' });
    expect(events(accepted, rejected).finished[0]).toMatchObject({ seen: true });
  });

  it('join the parts of one answer, and replace them by the whole', () => {
    const parts = events(message(1, 'm', 'One'), message(2, 'm', 'Two'));
    expect(words(parts)).toEqual(['One\n\nTwo']);
    const whole = message(3, 'm', 'Everything', { aggregation: 'native_message' });
    expect(words(addEvents(parts, [whole]))).toEqual(['Everything']);
  });

  it('say how a question ended', () => {
    const asked = event(1, 'approval_requested', { approval_id: 'q', title: 'Ship it?' });
    const closed = event(2, 'approval_closed', { approval_id: 'q', action: 'accept' });
    const body = 'Approval q: accept\n{"when":"now","to":["a","b"]}';
    const answer = event(3, 'message_accepted', { approval_id: 'q', body });
    expect(events(asked).finished).toMatchObject([{ action: null }]);
    expect(events(asked, closed, answer).finished).toMatchObject([
      { action: 'accept', answers: ['now', 'a', 'b'] },
    ]);
    const bare = event(3, 'message_accepted', { approval_id: 'q', body: 'Approval q: accept' });
    expect(events(asked, closed, bare).finished).toMatchObject([{ answers: [] }]);
  });

  it('explain failures and point to stored output', () => {
    const failed = event(1, 'execution_failed', { error: { code: 'x', message: 'No credit.' } });
    const stored = event(2, 'assistant_message', { artifact: { id: 'out-1' } });
    expect(events(failed, stored).finished).toMatchObject([
      { tone: 'problem', text: 'The agent stopped because of a problem. No credit.' },
      { text: expect.stringContaining('hivectl output out-1') as string },
    ]);
  });
});

describe('a run that fails', () => {
  it('ends its turn', () => {
    const started = events(event(1, 'turn_started', { turn_id: 't' }));
    expect(started.turnStartedAt).not.toBeNull();
    const failed = event(2, 'execution_failed', { turn_id: 't', error: { message: 'Gone.' } });
    expect(addEvents(live(started, text('m', 'Half')), [failed])).toMatchObject({
      turnStartedAt: null,
      live: [],
    });
  });
});

describe('streamed text and its finished event', () => {
  it('say everything once, wherever the event overtakes the stream', async () => {
    const words3 = fc.array(fc.stringMatching(/^[a-c ]{1,3}$/), { minLength: 1, maxLength: 6 });
    await fc.assert(
      fc.property(words3, fc.nat(6), (deltas, cut) => {
        const whole = deltas.join('');
        const streaming = live(emptyTranscript, ...deltas.slice(0, cut).map((d) => text('m', d)));
        const finished = addEvents(streaming, [message(1, 'm', whole)]);
        // What was still on its way arrives in one piece.
        const late = deltas.slice(cut).join('');
        const settled = late ? live(finished, text('m', late)) : finished;
        expect(words(settled)).toEqual([whole]);
      }),
    );
  });

  it('also match when the stream was joined in the middle', () => {
    const streaming = live(emptyTranscript, text('m', 'is a ans'));
    const finished = addEvents(streaming, [message(1, 'm', 'This is a answer')]);
    expect(words(live(finished, text('m', 'wer')))).toEqual(['This is a answer']);
    const snapshot = events(message(1, 'm', 'This is a answer'));
    expect(words(live(snapshot, text('m', 'swer')))).toEqual(['This is a answer']);
  });

  it('leave room for the next part of the same message', () => {
    const first = addEvents(live(emptyTranscript, text('m', 'On')), [message(1, 'm', 'One')]);
    const second = live(first, text('m', 'e'), text('m', 'Tw'));
    expect(words(second)).toEqual(['One\n\nTw']);
    const both = addEvents(second, [message(2, 'm', 'Two')]);
    expect(words(both)).toEqual(['One\n\nTwo']);
    expect(words(live(both, text('m', 'oThr')))).toEqual(['One\n\nTwo\n\nThr']);
  });
});

describe('streamed items', () => {
  it('give way to the finished answer under the same key', () => {
    const streaming = live(emptyTranscript, text('m', 'Hel'), text('m', 'lo'));
    expect(words(streaming)).toEqual(['Hello']);
    const finished = addEvents(streaming, [message(1, 'm', 'Hello')]);
    expect(finished.live).toEqual([]);
    expect(words(finished)).toEqual(['Hello']);
    expect(finished.finished[0]?.key).toBe(streaming.live[0]?.key);
  });

  it('show a command and its output while it runs', () => {
    const started = { kind: 'tool_started', item_id: 'c', tool: 'command', text: 'make' };
    const running = live(emptyTranscript, started, {
      kind: 'tool_output',
      item_id: 'c',
      text: 'ok',
    });
    expect(running.live).toMatchObject([{ subject: 'make', output: 'ok', running: true }]);
    const made = { type: 'commandExecution', command: 'make', exitCode: 2 };
    const done = addEvents(running, [ran(1, made)]);
    expect(done.finished).toMatchObject([{ output: 'ok', failed: true, running: false }]);
    // The stream can repeat a start that the finished event has overtaken.
    expect(live(done, started).live).toEqual([]);
  });

  it('have keys of their own when thinking and text share an ID', () => {
    const streaming = live(
      emptyTranscript,
      { kind: 'reasoning', item_id: 'm', text: 'Hmm' },
      text('m', 'So'),
    );
    expect(words(streaming)).toEqual(['thinking', 'So']);
    expect(new Set(streaming.live.map(({ key }) => key)).size).toBe(2);
    // The thinking has led to the text, and goes with it.
    const finished = addEvents(streaming, [message(1, 'm', 'So be it')]);
    expect(words(finished)).toEqual(['So be it']);
    expect(finished.live).toEqual([]);
  });

  it('name a tool that its finished event does not', () => {
    const started = { kind: 'tool_started', item_id: 'c', tool: 'mcp__hive__hive_send' };
    const done = addEvents(live(emptyTranscript, started), [ran(1, { type: 'dynamicToolCall' })]);
    expect(done.finished).toMatchObject([{ doing: { done: 'Sent a message' }, running: false }]);
  });

  it('leave a question to its own event', () => {
    const asking = live(emptyTranscript, {
      kind: 'tool_started',
      item_id: 'c',
      tool: 'mcp__hive__hive_ask',
    });
    expect(asking.live).toEqual([]);
    expect(addEvents(asking, [ran(1, { type: 'dynamicToolCall' })]).finished).toEqual([]);
  });

  it('keep what an interrupted turn had said, without its thinking', () => {
    const reasoning = { kind: 'reasoning', item_id: 'r', text: 'Hmm' };
    const streaming = live(emptyTranscript, reasoning, text('m', 'Half an ans'));
    const over = event(1, 'turn_finished', { turn_id: 't', status: 'interrupted' });
    expect(words(addEvents(streaming, [over]))).toEqual(['Half an ans', 'notice']);
  });

  it('leave the next turn alone when the last one ends', () => {
    const next = live(emptyTranscript, { ...text('m', 'New'), turn_id: 'next' });
    const over = event(1, 'turn_finished', { turn_id: 't', status: 'completed' });
    expect(addEvents(next, [over]).live).toHaveLength(1);
  });

  it('no longer count once their turn is over', () => {
    const over = events(event(1, 'turn_finished', { turn_id: 't', status: 'interrupted' }));
    const late = live(over, text('m', 'more'), { kind: 'reasoning', item_id: 'r', text: 'Hm' });
    expect(late).toBe(over);
  });

  it('can be dropped after a gap', () => {
    expect(dropLive(live(emptyTranscript, text('m', 'Hel'))).live).toEqual([]);
  });
});

describe('an item ID that comes again in the next turn', () => {
  const said = (seq: number, turn: string, part: string, extra = {}) =>
    message(seq, 'm', part, { turn_id: turn, ...extra });
  const WHOLE = { aggregation: 'native_message' };

  it('is another message', () => {
    const both = events(said(1, 't', 'First', WHOLE), said(2, 'u', 'Second', WHOLE));
    expect(words(both)).toEqual(['First', 'Second']);
    const more = live(both, { ...text('m', ' and more'), turn_id: 'u' });
    expect(words(more)).toEqual(['First', 'Second\n\n and more']);
  });

  it('is another message while it streams', () => {
    const first = live(events(said(1, 't', 'First')), { ...text('m', 'Sec'), turn_id: 'u' });
    expect(words(first)).toEqual(['First', 'Sec']);
    expect(words(addEvents(first, [said(2, 'u', 'Second')]))).toEqual(['First', 'Second']);
  });

  it('is another command, also after one that asked a person', () => {
    const start = (turn: string, tool: string, subject: string) =>
      ({ kind: 'tool_started', item_id: 'c', turn_id: turn, tool, text: subject }) as const;
    const command = (name: string) => ({ type: 'commandExecution', command: name, exitCode: 0 });
    const done = addEvents(live(events(ran(1, command('ls'))), start('u', 'command', 'make')), [
      ran(2, command('make'), 'u'),
    ]);
    expect(done.finished).toMatchObject([{ subject: 'ls' }, { subject: 'make' }]);
    const asked = live(emptyTranscript, start('t', 'mcp__hive__hive_ask', ''));
    expect(addEvents(asked, [ran(1, command('ls'), 'u')]).finished).toHaveLength(1);
  });

  it('is another message on an earlier page', () => {
    const newest = startTranscript(
      eventPage.parse({ events: [said(5, 'u', 'Second', WHOLE)], older: 5 }),
    );
    const earlier = eventPage.parse({
      events: [event(1, 'spawned', { body: 'Go' }), said(3, 't', 'First')],
      older: null,
    });
    expect(words(addOlder(newest, earlier, 5))).toEqual(['Go', 'First', 'Second']);
  });

  it('may have started to stream before its turn was known', () => {
    const early = live(emptyTranscript, { ...text('m', 'Hel'), turn_id: null });
    const finished = addEvents(early, [said(1, 't', 'Hello')]);
    expect([finished.live, words(finished)]).toEqual([[], ['Hello']]);
  });
});

describe('history', () => {
  const page = (older: number | null, ...list: AgentEvent[]) =>
    eventPage.parse({ events: list, older });

  it('goes in front and stops at the start', () => {
    const newest = startTranscript(page(5, message(5, 'b', 'Later')));
    const full = addOlder(newest, page(null, event(1, 'spawned', { body: 'Go' })), 5);
    expect(words(full)).toEqual(['Go', 'Later']);
    expect(full).toMatchObject({ older: null, seq: 5 });
  });

  it('tells which messages still wait, wherever their turns are', () => {
    const accepted = (seq: number, id: string) =>
      event(seq, 'message_accepted', { id, sender: 'human', body: id });
    const earlier = page(null, accepted(1, 'a'), accepted(2, 'b'));
    const started = event(3, 'turn_started', { turn_id: 't', message_id: 'a' });
    const busy = startTranscript(page(3, started, message(4, 'x', 'Working')));
    expect(addOlder(busy, earlier, 3).finished).toMatchObject([
      { body: 'a', seen: true },
      { body: 'b', seen: false },
      { kind: 'text' },
    ]);
    // Also when the turn's own event has made room for later ones.
    const many = Array.from({ length: 1600 }, (_, index) => message(index + 5, `m${index}`, 'x'));
    const long = addEvents(busy, many);
    expect(addOlder(long, earlier, long.older ?? 0).finished).toMatchObject(
      [{ seen: true }, { seen: false }].concat(Array(1500).fill({})),
    );
  });

  it('is cut where it can be loaded again when a conversation gets long', () => {
    const many = Array.from({ length: 1600 }, (_, index) => message(index + 1, `m${index}`, 'x'));
    const transcript = events(...many);
    expect(transcript.finished).toHaveLength(1500);
    expect(transcript.older).toBe(101);
    // What the person asks for after that stays, also while new messages arrive.
    const asked = addOlder(transcript, page(null, ...many.slice(0, 100)), 101);
    const later = addEvents(asked, [message(1601, 'new', 'x')]);
    expect(later.finished).toHaveLength(1600);
    expect(later.older).toBe(2);
  });

  it('is asked for from the first stored entry, past text that was never stored', () => {
    const streaming = live(events(message(1, 'm', 'Old')), text('n', 'Half'));
    const over = event(2, 'turn_finished', { turn_id: 't', status: 'completed' });
    const many = Array.from({ length: 1499 }, (_, index) => message(index + 3, `m${index}`, 'x'));
    const transcript = addEvents(addEvents(streaming, [over]), many);
    expect(transcript.finished[0]).toMatchObject({ text: 'Half', seq: null });
    expect(transcript.older).toBe(3);
  });

  it('shows a message once when its parts and its whole are on different pages', () => {
    const whole = message(9, 'm', 'One Two', { aggregation: 'native_message' });
    const newest = startTranscript(page(5, whole));
    const earlier = page(null, event(1, 'spawned', { body: 'Go' }), message(3, 'm', 'One'));
    expect(words(addOlder(newest, earlier, newest.older ?? 0))).toEqual(['Go', 'One Two']);
  });

  it('may come before a first page that does not say so', () => {
    const silent = startTranscript(page(null, message(5, 'b', 'Later')));
    expect(silent.older).toBe(5);
    expect(startTranscript(page(null, event(1, 'spawned', { body: 'Go' }))).older).toBeNull();
  });

  it('ignores a page that no longer fits', () => {
    const newest = startTranscript(page(5, message(5, 'b', 'Later')));
    expect(addOlder(newest, page(null, message(1, 'a', 'Early')), 4)).toBe(newest);
  });

  it('reads the same wherever its pages were cut', async () => {
    const all = [
      event(1, 'spawned', { body: 'Go' }),
      event(2, 'turn_started', { turn_id: 't' }),
      message(3, 'm1', 'One'),
      event(4, 'approval_requested', { approval_id: 'q', title: 'Ship it?' }),
      event(5, 'tool_completed', { item: { id: 'c', type: 'commandExecution', command: 'ls' } }),
      event(6, 'approval_closed', { approval_id: 'q', action: 'accept' }),
      event(7, 'message_accepted', { approval_id: 'q', body: 'Approval q\n{"when":"now"}' }),
      event(8, 'message_accepted', { id: 'n', body: 'Next' }),
      event(9, 'turn_finished', { turn_id: 't', status: 'failed' }),
      event(10, 'turn_started', { turn_id: 'u', message_id: 'n' }),
      message(11, 'm2', 'Two'),
    ];
    const whole = { ...events(...all), older: null };
    const cuts = fc.uniqueArray(fc.integer({ min: 1, max: 10 }), { maxLength: 4 });
    await fc.assert(
      fc.property(cuts, (places) => {
        const starts = [0, ...places.toSorted((a, b) => a - b)];
        const pages = starts.map((from, index) =>
          page(from === 0 ? null : from + 1, ...all.slice(from, starts[index + 1])),
        );
        const last = startTranscript(pages.pop()!);
        const read = pages.reduceRight((t, one) => addOlder(t, one, t.older ?? 0), last);
        expect(read.finished).toEqual(whole.finished);
      }),
    );
  });
});
