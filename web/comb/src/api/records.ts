/** Evidence that Comb wrote itself, as a record of what it did, in words to read. */
import { z } from 'zod';

const MARK = 'Source payload (JSON):';

const copy = z
  .object({
    /** The whole note, when it is copied for the first time. */
    original_markdown: z.string().nullable(),
    /** What it said after a change. */
    compiled: z.object({ summary: z.string() }).nullable(),
    /** What was added to it since the last copy. */
    entries: z.array(z.object({ text: z.string() })),
  })
  .transform(({ original_markdown: original, compiled, entries }) =>
    [body(original ?? ''), compiled?.summary ?? '', ...entries.map(({ text }) => text)]
      .filter(Boolean)
      .join('\n\n'),
  );
const decision = z
  .object({ decision: z.enum(['accept', 'reject']), reason: z.string() })
  .transform((made) => `${made.decision === 'accept' ? 'Accepted' : 'Rejected'}: ${made.reason}`);
const record = z.union([copy, decision]);

/** The text itself when it is no record, or one that this page does not know. */
export function readable(text: string): string {
  if (!isRecord(text)) return text;
  try {
    return record.safeParse(JSON.parse(text.slice(MARK.length))).data ?? text;
  } catch {
    return text;
  }
}

export const isRecord = (text: string): boolean => text.startsWith(MARK);

/** A stored page without what Comb keeps about it. */
const body = (markdown: string) =>
  markdown
    .replace(/^---\n.*?\n---\n/s, '')
    .replace(/\n---\n## Timeline\n/, '\n')
    .replace(/^<!-- comb-entry .*-->$/gm, '')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
