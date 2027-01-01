/** The open conversation: its agent, transcript and pending question. */
import type { Approval, AttachReply, ConversationFrame, EventPage, Failure } from '@/api/schema';
import { emptyTranscript, type Transcript } from './entries';
import { addLive } from './live-items';
import { addEvents, addOlder, dropLive, startTranscript } from './transcript';
import { agentOf, THIS_COMPUTER, type Agent } from './workspace';

export interface Details extends Agent {
  /** Whether a running turn can take in another message. */
  steerable: boolean;
  /** Whether somebody stopped it, or null when its machine does not say. */
  paused: boolean | null;
}

export type Phase =
  | 'loading'
  | 'ready'
  /** Too many conversations are open elsewhere; this one opens when there is room. */
  | 'waiting'
  /** Deleted from Hive. */
  | 'gone'
  /** Hive has stopped following it. What was loaded can still be read. */
  | 'refused';

export interface Conversation {
  agent: string;
  phase: Phase;
  details: Details | null;
  transcript: Transcript;
  approval: Approval | null;
  /** The daemon stopped answering for this agent; what is shown may be old. */
  lost: boolean;
  problem: Failure | null;
}

export const openConversation = (agent: string): Conversation => ({
  agent,
  phase: 'loading',
  details: null,
  transcript: emptyTranscript,
  approval: null,
  lost: false,
  problem: null,
});

function detailsOf({ agent, queued }: AttachReply): Details {
  return {
    ...agentOf({ ...agent, queued }, THIS_COMPUTER),
    steerable: agent.steering_supported,
    paused: agent.paused,
  };
}

export function applyConversation(
  conversation: Conversation,
  frame: ConversationFrame,
): Conversation {
  if (frame.agent !== conversation.agent) return conversation;
  const { transcript, approval } = conversation;
  switch (frame.type) {
    case 'snapshot': {
      const details = detailsOf(frame.attach);
      return {
        ...openConversation(frame.agent),
        phase: 'ready',
        details,
        transcript: resume(transcript, frame.attach.events),
        // Somebody may be filling in the answer.
        approval: approval?.id === details.approvalId ? approval : null,
      };
    }
    case 'refresh':
      return {
        ...conversation,
        phase: 'ready',
        details: detailsOf(frame.attach),
        transcript: addEvents(transcript, frame.attach.events.events),
        lost: false,
        problem: null,
      };
    case 'live':
      return { ...conversation, transcript: addLive(transcript, frame.items), lost: false };
    case 'resync':
      return { ...conversation, transcript: dropLive(transcript) };
    case 'approval':
      return { ...conversation, approval: frame.approval };
    case 'waiting':
      return waiting(conversation, frame.waiting);
    case 'lost':
      return { ...conversation, lost: true };
    case 'purged':
      return { ...conversation, phase: 'gone' };
    case 'problem':
      return { ...conversation, problem: frame.error };
    case 'refused':
      return {
        ...conversation,
        phase: UNKNOWN.includes(frame.error.code) ? 'gone' : 'refused',
        problem: frame.error,
      };
  }
}

/** The daemon does not know the agent, or the address cannot be one of an agent. */
const UNKNOWN = ['unknown_agent', 'agent_purged', 'not_found'];

/** After a reconnect, keep what was loaded if the new page reaches back to it. */
function resume(transcript: Transcript, page: EventPage): Transcript {
  const overlaps = (page.events[0]?.seq ?? Infinity) <= transcript.seq;
  return overlaps ? addEvents(dropLive(transcript), page.events) : startTranscript(page);
}

/** A conversation that is already on screen stays there while it waits. */
function waiting(conversation: Conversation, full: boolean): Conversation {
  if (conversation.details) return { ...conversation, lost: full };
  return { ...conversation, phase: full ? 'waiting' : 'loading' };
}

export function addHistory(
  conversation: Conversation,
  page: EventPage,
  before: number,
): Conversation {
  return { ...conversation, transcript: addOlder(conversation.transcript, page, before) };
}
