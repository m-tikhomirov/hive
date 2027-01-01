/** Each names the content that was read, so nothing is reviewed or removed unread. */
interface About {
  slug: string;
  hash: string;
}

export type Decision = 'accept' | 'reject';

export type Command = About &
  ({ op: 'review' } | { op: 'decide'; decision: Decision; reason: string } | { op: 'remove' });
