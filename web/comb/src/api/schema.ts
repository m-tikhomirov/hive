/** Comb's replies, as far as this page uses them. */
import { z } from 'zod';
import { isRecord, readable } from './records';

const text = z.string().nullish().default(null);
/** Seconds since 1970. Files that people write can have no time, or spell it in other ways. */
const time = z.string().transform((value): number | null => {
  const seconds = Date.parse(value.toUpperCase().replace(' ', 'T')) / 1000;
  return Number.isNaN(seconds) ? null : seconds;
});

const actor = z.object({ kind: z.string(), id: text, name: text, role: text });
export type Actor = z.infer<typeof actor>;
/** Whoever wrote a file without saying so. */
const OUTSIDE: Actor = { kind: 'external', id: null, name: null, role: null };

/** What Comb makes of the reviews of a page. */
const standing = {
  /** Whether a person wrote or reviewed all of it, with its evidence. */
  reviewed: z.boolean(),
  /** Whether a person should look at it. */
  waits: z.boolean(),
};

export const summary = z.object({
  slug: z.string(),
  hash: z.string(),
  kind: z.string(),
  title: z.string(),
  ...standing,
  /**
   * Whether Comb has read it. It reads a large number of pages in several steps, and says
   * neither of the others about a page before that.
   */
  known: z.boolean(),
});
export type Summary = z.infer<typeof summary>;

const signed = z.object({ by: actor, at: time });
const entry = z
  .object({
    metadata: z.object({
      id: z.string(),
      at: time,
      source: z.string(),
      actor,
      /** Set when this was copied from a note. */
      consolidation: z.object({ source: z.string() }).nullish().default(null),
    }),
    text: z.string(),
  })
  .transform(({ metadata, text: body }) => ({
    ...metadata,
    consolidation: undefined,
    /** The note that this was copied from. */
    note: metadata.consolidation?.source ?? null,
    text: readable(body),
  }));
export type Entry = z.infer<typeof entry>;

export const page = z
  .object({
    slug: z.string(),
    hash: z.string(),
    ...standing,
    /** The evidence that no person wrote or reviewed, by its ID. */
    unreviewed: z.array(z.string()).transform((ids): ReadonlySet<string> => new Set(ids)),
    page: z.object({
      compiled: z.string(),
      metadata: z.object({
        title: z.string(),
        type: z.string(),
        tags: z.array(z.string()),
        aliases: z.array(z.string()),
        created_at: time,
        updated_at: time,
        author: actor.nullish().transform((value) => value ?? OUTSIDE),
        promotion: signed.nullish().default(null),
        decision: signed
          .extend({ decision: z.enum(['accept', 'reject']), reason: z.string() })
          .nullish()
          .default(null),
        external: z.boolean(),
      }),
      /** Newest first. */
      timeline: z.array(entry),
    }),
  })
  .transform(({ page: { compiled, metadata, timeline }, ...rest }) => ({
    ...rest,
    title: metadata.title,
    kind: metadata.type,
    tags: metadata.tags,
    aliases: metadata.aliases,
    created: metadata.created_at,
    updated: metadata.updated_at,
    author: metadata.author,
    /** The last review of its text, which may say something else by now. */
    review: metadata.promotion,
    decision: metadata.decision,
    external: metadata.external,
    text: compiled,
    timeline,
  }));
export type Page = z.infer<typeof page>;

export const links = z.object({
  references: z.array(
    z.object({ slug: z.string(), typed: z.array(z.object({ predicate: z.string() })) }),
  ),
  /** Where to go on when there are more. */
  next_after: text,
  /** Another one after every change in Comb. */
  generation: z.object({ identity: z.string(), revision: z.number() }),
  /** False while there are relations that Comb cannot read. */
  complete: z.boolean(),
});
export type LinkPage = z.infer<typeof links>;
export type Reference = z.infer<typeof links>['references'][number];

/** Instead of an excerpt from a record, which nobody could read. */
const RECORD = { snippet: 'These words are in its evidence.', highlights: [] };

const result = z
  .object({
    slug: z.string(),
    title: z.string(),
    type: z.string(),
    /** Such as `text+vector`. */
    matched_by: z.string(),
    snippet: z.string(),
    /** Ranges of UTF-8 bytes. */
    highlights: z.array(z.tuple([z.number(), z.number()])),
    /** Whether nobody has reviewed the words that were found, and the same for the summary. */
    unverified: z.boolean(),
    page_unverified: z.boolean(),
  })
  .transform((found) => (isRecord(found.snippet) ? { ...found, ...RECORD } : found));
export type Result = z.infer<typeof result>;
const coverage = z.object({ total: z.number(), pending: z.number() });
export const found = z.object({
  results: z.array(result),
  /** Why it was not searched by meaning. */
  fallback: text,
  coverage,
});
export type Found = z.infer<typeof found>;

export const problems = z.object({
  findings: z.array(z.object({ slug: z.string(), kind: z.string(), detail: z.string() })),
  findings_truncated: z.boolean(),
  embedding_worker_error: z.unknown(),
  /** What is wrong with the relations between pages. */
  graph: z.object({
    problems: z.array(
      z.object({
        kind: z.string(),
        /** With the kind `extraction`, what could not be read. */
        extraction_issue: text,
        /** The page or the evidence that is missing. */
        reference: text,
        location: z.object({ source: z.string() }),
      }),
    ),
    problems_omitted: z.number(),
  }),
});
export type Problems = z.infer<typeof problems>;

export const session = z.object({ version: z.string(), name: z.string() });
export type Session = z.infer<typeof session>;
