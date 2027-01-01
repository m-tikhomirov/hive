/** What a conversation consists of, oldest first. */
import type { Tone, Tool } from './event-text';

export interface Common {
  key: string;
  /** Null while it is still streaming. */
  seq: number | null;
  turn: string | null;
}
export interface MessageEntry extends Common {
  kind: 'message';
  /** An agent's ID, "human", "hive", or a name the daemon gives to others. */
  from: string;
  body: string;
  at: number;
  /** Whether it has left the agent's queue. */
  seen: boolean;
  messageId: string | null;
}
export interface TextEntry extends Common {
  kind: 'text';
  item: string | null;
  /** The finished parts. */
  text: string;
  /** The part that is streaming now. */
  streamed: string;
  /** The end of the last finished part that the stream has not repeated yet. */
  unstreamed: string;
  /** The complete message, which its parts only repeat. */
  whole: boolean;
}
export interface ThinkingEntry extends Common {
  kind: 'thinking';
  item: string | null;
  text: string;
}
export interface ToolEntry extends Common, Tool {
  kind: 'tool';
  item: string | null;
  output: string;
  running: boolean;
}
export interface QuestionEntry extends Common {
  kind: 'question';
  approvalId: string;
  title: string | null;
  /** How it was closed, or null while it is open. */
  action: string | null;
  /** What was filled in or chosen. */
  answers: string[];
}
export interface NoticeEntry extends Common {
  kind: 'notice';
  text: string;
  tone: Tone;
}
export type Entry =
  MessageEntry | TextEntry | ThinkingEntry | ToolEntry | QuestionEntry | NoticeEntry;

export interface Transcript {
  finished: Entry[];
  live: Entry[];
  /** How many live entries there have been; each is keyed by its number. */
  arrived: number;
  /** The newest event applied; events may arrive twice after a reconnect. */
  seq: number;
  /** Where to read earlier events from, or null at the start. */
  older: number | null;
  /** Earlier events existed but were removed from storage. */
  expired: boolean;
  /** When the running turn started, in seconds. */
  turnStartedAt: number | null;
  /** The last turn that ended; the stream can trail behind that. */
  endedTurn: string | null;
  /** Keys of the tool items that ask a person; the question itself is an entry. */
  asking: string[];
  /** What is known about how questions ended, also those that are not loaded. */
  closings: Record<string, Closing>;
  /** IDs of the messages that left the queue, also of those that are not loaded. */
  seen: string[];
  /** How many entries may stay loaded. */
  room: number;
}
/** How a question ended; two events tell one half each. */
export type Closing = Partial<Pick<QuestionEntry, 'action' | 'answers'>>;

/** Enough to scroll back through; earlier entries load again on request. */
const MAX_ENTRIES = 1500;

/** Tool output and streamed text keep their newest characters. */
const MAX_OUTPUT = 16_000;
export const tail = (text: string): string => text.slice(-MAX_OUTPUT);

export const emptyTranscript: Transcript = {
  finished: [],
  live: [],
  arrived: 0,
  seq: 0,
  older: null,
  expired: false,
  turnStartedAt: null,
  endedTurn: null,
  asking: [],
  closings: {},
  seen: [],
  room: MAX_ENTRIES,
};

export const entries = ({ finished, live }: Transcript): Entry[] => [...finished, ...live];

export const shownText = ({ text, streamed }: TextEntry): string => join(text, streamed);

/** Parts of one message, as paragraphs. */
export const join = (...parts: string[]): string => parts.filter(Boolean).join('\n\n');

/** One of the provider's items. Another turn can use the same ID for something else. */
export interface Item {
  turn: string | null;
  item: string | null;
}
type Kinds = 'text' | 'thinking' | 'tool';

/** The entry for an item, which streams first and finishes later. */
export const isItem =
  <Kind extends Kinds>(kind: Kind, { turn, item }: Item) =>
  (entry: Entry): entry is Extract<Entry, { kind: Kind }> =>
    item !== null &&
    entry.kind === kind &&
    'item' in entry &&
    entry.item === item &&
    entry.turn === turn;

export const itemKey = ({ turn, item }: Item): string => `${turn ?? ''} ${item ?? ''}`;

/** Replace every entry that `wanted` accepts. */
export const change = <Wanted extends Entry>(
  list: Entry[],
  wanted: (entry: Entry) => entry is Wanted,
  to: (entry: Wanted) => Entry,
): Entry[] => list.map((entry) => (wanted(entry) ? to(entry) : entry));
