/**
 * One conversation, folded from two sources: finished events, which are
 * complete and numbered, and live items, which stream while a turn runs and
 * give way to the event that finishes them.
 */
import type { AgentEvent, EventPage } from '@/api/schema';
import {
  change,
  emptyTranscript,
  isItem,
  itemKey,
  join,
  shownText,
  tail,
  type Closing,
  type Common,
  type Entry,
  type Item,
  type MessageEntry,
  type QuestionEntry,
  type TextEntry,
  type Transcript,
} from './entries';
import { asksPerson, describeTool, noticeOf } from './event-text';

/** Start from the newest events. Whether any came before them, only history knows. */
export function startTranscript(page: EventPage): Transcript {
  const [first] = page.events;
  const older = first === undefined || first.type === 'spawned' ? null : first.seq;
  const start = { ...emptyTranscript, older, expired: page.history_expired };
  return addEvents(start, page.events);
}

export function addEvents(transcript: Transcript, events: AgentEvent[]): Transcript {
  const fresh = events.filter(({ seq }) => seq > transcript.seq);
  return fresh.length === 0 ? transcript : trim(fresh.reduce(addEvent, transcript));
}

/** Put the page before `before` in front, unless that is no longer the start. */
export function addOlder(transcript: Transcript, page: EventPage, before: number): Transcript {
  if (before !== transcript.older) return transcript;
  const earlier = page.events.filter(({ seq }) => seq < before).reduce(addEvent, emptyTranscript);
  // What came of these entries may have been told on a page after them.
  const seen = [...earlier.seen, ...transcript.seen];
  const closings = { ...transcript.closings };
  for (const [id, closing] of Object.entries(earlier.closings)) {
    closings[id] = { ...closing, ...closings[id] };
  }
  // A message may be split over both pages, and complete on the later one.
  const repeated = (entry: Entry) =>
    entry.kind === 'text' &&
    transcript.finished.some((later) => isItem('text', entry)(later) && later.whole);
  const kept = earlier.finished.filter((entry) => !repeated(entry));
  const finished = kept.map((entry) => {
    if (entry.kind === 'message') return { ...entry, seen: seen.includes(entry.messageId ?? '') };
    return entry.kind === 'question' ? { ...entry, ...closings[entry.approvalId] } : entry;
  });
  return {
    ...transcript,
    closings,
    seen,
    finished: [...finished, ...transcript.finished],
    older: page.older,
    expired: transcript.expired || page.history_expired,
    // What the person asked for stays.
    room: transcript.room + finished.length,
  };
}

/** Live items were lost; finished events will bring back what matters. */
export function dropLive(transcript: Transcript): Transcript {
  return { ...transcript, live: [] };
}

function trim(transcript: Transcript): Transcript {
  const extra = transcript.finished.length - transcript.room;
  if (extra <= 0) return transcript;
  const finished = transcript.finished.slice(extra);
  const first = finished.find(({ seq }) => seq !== null);
  return { ...transcript, finished, older: first?.seq ?? transcript.older };
}

function addEvent(before: Transcript, event: AgentEvent): Transcript {
  const { seq, data, timestamp } = event;
  const transcript = { ...before, seq };
  if (data.artifact) return storedElsewhere(transcript, event, data.artifact.id);
  switch (event.type) {
    case 'message_accepted':
      return data.approval_id
        ? closeQuestion(transcript, data.approval_id, { answers: answersIn(data.body ?? '') })
        : push(transcript, messageOf(event));
    case 'spawned':
    case 'redirect_accepted':
      return push(transcript, messageOf(event));
    case 'turn_started':
      return { ...markSeen(transcript, data.message_id), turnStartedAt: timestamp };
    case 'steering_submitted':
      return markSeen(transcript, data.message_id);
    // Hive does not try these again.
    case 'steering_rejected':
    case 'steering_uncertain':
      return addNotice(markSeen(transcript, data.message_id), event);
    case 'assistant_message':
      return finishText(transcript, event);
    case 'tool_completed':
      return finishTool(transcript, event);
    case 'approval_requested': {
      const { approval_id: approvalId, title = null } = data;
      const question = { approvalId: approvalId ?? '', title, ...OPEN };
      return push(transcript, { ...common(event), kind: 'question', ...question });
    }
    case 'approval_closed':
      return closeQuestion(transcript, data.approval_id, { action: data.action ?? 'closed' });
    default:
      return addNotice(transcript, event);
  }
}

const push = (transcript: Transcript, entry: Entry): Transcript => ({
  ...transcript,
  finished: [...transcript.finished, entry],
});

const common = ({ seq, data }: AgentEvent): Common => ({
  key: `event-${seq}`,
  seq,
  turn: data.turn_id ?? null,
});

function storedElsewhere(transcript: Transcript, event: AgentEvent, id: string): Transcript {
  const text = `A large entry is stored separately. Read it with: hivectl output ${id}`;
  return push(transcript, { ...common(event), kind: 'notice', text, tone: 'quiet' });
}

function messageOf(event: AgentEvent): Entry {
  const { data, timestamp, type } = event;
  if (data.body == null) {
    const text = "A message arrived. Its text stays on the agent's own machine.";
    return { ...common(event), kind: 'notice', text, tone: 'quiet' };
  }
  return {
    ...common(event),
    kind: 'message',
    from: (type === 'spawned' ? data.parent_id : data.sender) ?? 'human',
    body: data.body,
    at: timestamp,
    seen: false,
    messageId: data.initial_message_id ?? data.id ?? null,
  };
}

function finishTool(transcript: Transcript, event: AgentEvent): Transcript {
  const native = event.data.item ?? {};
  const item = native.id ?? null;
  const which = { turn: event.data.turn_id ?? null, item };
  const [streamed, rest] = takeLive(transcript, 'tool', which);
  if (asksPerson(native.tool) || transcript.asking.includes(itemKey(which))) return rest;
  // Claude names a tool only when it starts.
  const nameless = native.type === 'dynamicToolCall' && !native.tool;
  const { doing, subject, failed, exitCode } =
    nameless && streamed ? streamed : describeTool(native);
  const output = tail(native.aggregatedOutput ?? streamed?.output ?? '');
  const tool = { doing, subject, failed, exitCode, item, output, running: false };
  return push(rest, { ...common(event), kind: 'tool', ...tool });
}

/** Turn endings, and lifecycle events that people want to know about. */
function addNotice(before: Transcript, event: AgentEvent): Transcript {
  const ends = ['turn_finished', 'execution_stopped', 'execution_failed', 'lifetime_expired'];
  const transcript = ends.includes(event.type) ? endTurn(before, event.data.turn_id) : before;
  const notice = noticeOf(event);
  if (!notice) return transcript;
  return push(transcript, { ...common(event), kind: 'notice', ...notice });
}

function markSeen(transcript: Transcript, messageId: string | null | undefined): Transcript {
  if (!messageId) return transcript;
  const isThis = (entry: Entry): entry is MessageEntry =>
    entry.kind === 'message' && entry.messageId === messageId;
  const finished = change(transcript.finished, isThis, (entry) => ({ ...entry, seen: true }));
  return { ...transcript, finished, seen: [...transcript.seen, messageId] };
}

const OPEN = { action: null, answers: [] };

function closeQuestion(
  transcript: Transcript,
  approvalId: string | null | undefined,
  news: Closing,
): Transcript {
  if (!approvalId) return transcript;
  const closing = { ...transcript.closings[approvalId], ...news };
  const isThis = (entry: Entry): entry is QuestionEntry =>
    entry.kind === 'question' && entry.approvalId === approvalId;
  return {
    ...transcript,
    closings: { ...transcript.closings, [approvalId]: closing },
    finished: change(transcript.finished, isThis, (entry) => ({ ...entry, ...closing })),
  };
}

/** An answer reaches the agent as a message: a line about it, then its values as JSON. */
function answersIn(body: string): string[] {
  try {
    const content: unknown = JSON.parse(body.slice(body.indexOf('\n') + 1));
    return content && typeof content === 'object' ? Object.values(content).flat().map(String) : [];
  } catch {
    return [];
  }
}

/**
 * A message can finish in parts, which share its item. A whole-message event
 * replaces them; any other part is added below the ones before it.
 */
function finishText(transcript: Transcript, event: AgentEvent): Transcript {
  const { data } = event;
  const item = data.item_id ?? null;
  const part = data.text ?? '';
  const which = { turn: data.turn_id ?? null, item };
  const isThis = isItem('text', which);
  const whole = data.aggregation === 'native_message';
  const finish = (entry: TextEntry): TextEntry => ({
    ...entry,
    text: whole ? part : join(entry.text, part),
    streamed: '',
    unstreamed: after(entry.streamed, part),
    whole: entry.whole || whole,
  });
  if (transcript.finished.some(isThis)) {
    return { ...transcript, finished: change(transcript.finished, isThis, finish) };
  }
  const [streamed, rest] = takeLive(transcript, 'text', which);
  const empty: TextEntry = {
    ...common(event),
    kind: 'text',
    item,
    text: '',
    streamed: '',
    unstreamed: '',
    whole,
  };
  // Keeping the key keeps the element, so the text does not flash.
  const { key, streamed: seen } = streamed ?? empty;
  return push(rest, finish({ ...empty, key, streamed: seen }));
}

/** What of `part` comes after the text that has streamed already. */
function after(streamed: string, part: string): string {
  const start = part.startsWith(streamed) ? 0 : part.lastIndexOf(streamed);
  return start < 0 ? '' : part.slice(start + streamed.length);
}

function takeLive<Kind extends 'text' | 'tool'>(
  transcript: Transcript,
  kind: Kind,
  which: Item,
): [Extract<Entry, { kind: Kind }> | null, Transcript] {
  // The stream can begin before it says which turn it belongs to.
  const early = { ...which, turn: null };
  const found =
    transcript.live.find(isItem(kind, which)) ?? transcript.live.find(isItem(kind, early));
  if (!found) return [null, transcript];
  const place = transcript.live.indexOf(found);
  const live = transcript.live.filter(
    // What the agent thought before this has led to it.
    (entry, index) => index > place || (index < place && entry.kind !== 'thinking'),
  );
  return [found, { ...transcript, live }];
}

/**
 * What a finished turn streamed but never finished stays readable, except for
 * thinking. A later turn that already started keeps streaming.
 */
function endTurn(transcript: Transcript, turn: string | null | undefined): Transcript {
  const over = (entry: Entry) => !turn || entry.turn === null || entry.turn === turn;
  const settled = transcript.live
    .filter((entry) => over(entry) && entry.kind !== 'thinking')
    .map((entry) => (entry.kind === 'tool' ? { ...entry, running: false } : entry));
  const unfinished = (entry: Entry): entry is TextEntry =>
    entry.kind === 'text' && entry.streamed !== '' && over(entry);
  return {
    ...transcript,
    finished: change([...transcript.finished, ...settled], unfinished, (entry) => ({
      ...entry,
      text: shownText(entry),
      streamed: '',
    })),
    live: transcript.live.filter((entry) => !over(entry)),
    turnStartedAt: null,
    endedTurn: turn ?? transcript.endedTurn,
  };
}
