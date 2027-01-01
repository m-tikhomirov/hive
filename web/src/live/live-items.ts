/** Items that stream while a turn runs, before any of it is stored. */
import type { LiveItem } from '@/api/schema';
import {
  change,
  isItem,
  itemKey,
  tail,
  type Entry,
  type TextEntry,
  type Transcript,
} from './entries';
import { asksPerson, liveTool } from './event-text';

const MAX_LIVE = 200;

export function addLive(transcript: Transcript, items: LiveItem[]): Transcript {
  return items.reduce(addLiveItem, transcript);
}

function addLiveItem(transcript: Transcript, item: LiveItem): Transcript {
  if (item.turn_id !== null && item.turn_id === transcript.endedTurn) return transcript;
  const { finished, live } = transcript;
  const text = item.text ?? '';
  const which = { turn: item.turn_id, item: item.item_id };
  // Claude streams a message's thinking and its text under one ID.
  const streaming = { key: `live-${transcript.arrived}`, seq: null, ...which };
  switch (item.kind) {
    case 'text': {
      const isThis = isItem('text', which);
      // A later part of a message whose first part has finished.
      if (finished.some(isThis)) {
        return { ...transcript, finished: change(finished, isThis, (e) => continued(e, text)) };
      }
      if (live.some(isThis)) {
        return { ...transcript, live: change(live, isThis, (e) => continued(e, text)) };
      }
      const empty = { text: '', streamed: text, unstreamed: '', whole: false };
      return push(transcript, { ...streaming, kind: 'text', ...empty });
    }
    case 'reasoning': {
      const isThis = isItem('thinking', which);
      if (!live.some(isThis)) {
        return push(transcript, { ...streaming, kind: 'thinking', text: tail(text) });
      }
      const longer = change(live, isThis, (e) => ({ ...e, text: tail(e.text + text) }));
      return { ...transcript, live: longer };
    }
    case 'tool_started': {
      // After a reconnect the finished event may already be here.
      const known = finished.some(isItem('tool', which));
      if (known) return transcript;
      if (asksPerson(item.tool)) {
        return { ...transcript, asking: [...transcript.asking, itemKey(which)] };
      }
      const tool = { ...liveTool(item), output: '', running: true };
      return push(transcript, { ...streaming, kind: 'tool', ...tool });
    }
    case 'tool_output': {
      const isThis = isItem('tool', which);
      const longer = change(live, isThis, (e) => ({ ...e, output: tail(e.output + text) }));
      return { ...transcript, live: longer };
    }
    case 'tool_completed': {
      const failed = item.status === 'failed';
      const isThis = isItem('tool', which);
      const done = change(live, isThis, (e) => ({ ...e, running: false, failed }));
      return { ...transcript, live: done };
    }
    default:
      return transcript;
  }
}

/**
 * Text that was on its way when its part finished is in that part already. It
 * arrives in one piece: either the exact rest, or, when the stream was joined
 * late, just the end.
 */
function continued(entry: TextEntry, text: string): TextEntry {
  const { unstreamed } = entry;
  const late = unstreamed !== '' && text.startsWith(unstreamed) ? unstreamed.length : 0;
  const fresh = unstreamed.endsWith(text) ? '' : text.slice(late);
  return { ...entry, unstreamed: '', streamed: entry.streamed + fresh };
}

const push = (transcript: Transcript, entry: Entry): Transcript => ({
  ...transcript,
  live: [...transcript.live, entry].slice(-MAX_LIVE),
  arrived: transcript.arrived + 1,
});
