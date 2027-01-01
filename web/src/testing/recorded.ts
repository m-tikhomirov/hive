/** What a real `hivectl web` sent for one short conversation with its mock provider. */
import { frame, type Frame } from '@/api/schema';
import conversation from './recorded/conversation.ndjson?raw';
import replies from './recorded/replies.json';

export const recordedFrames = (): Frame[] =>
  conversation
    .trim()
    .split('\n')
    .map((line) => frame.parse(JSON.parse(line)));

export const recordedReplies = replies;
