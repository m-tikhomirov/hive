/**
 * A small Comb in memory. Tests talk to it through the same requests as to the
 * real one, and play the agents' part by calling its methods.
 */
import type { Command } from '@comb/api/commands';
import { cited } from '@comb/lib/references';

type Data = Record<string, unknown>;

interface Entry {
  metadata: Data & { id: string; actor: Data };
  text: string;
}

interface Stored {
  slug: string;
  version: number;
  /** Whether its text is as somebody reviewed it, whatever its evidence is. */
  unverified: boolean;
  /** The version of a note that other pages have taken up. */
  filed: number | null;
  text: string;
  metadata: Data & { title: string; type: string; decision: Data | null; promotion: Review | null };
  timeline: Entry[];
}

interface Review extends Data {
  /** How many pieces of evidence it covered, the oldest ones. */
  evidence: { count: number } | null;
}

export interface NewPage {
  title?: string;
  kind?: string;
  text?: string;
  /** The source and the words of each piece of evidence; the newest comes last. */
  evidence?: [source: string, text: string][];
  /** Whether a person has reviewed it. */
  reviewed?: boolean;
  by?: Data;
  metadata?: Data;
}

/** How many links it lists at a time. */
const LINKED = 1000;
/** Noon, so that no test depends on the day it runs. */
export const NOW = Date.UTC(2026, 5, 15, 12) / 1000;
export const at = (hour: number) => new Date(Date.UTC(2026, 5, 15, hour)).toISOString();
export const PERSON = { kind: 'human' };
export const CURATOR = { kind: 'agent', bridge: 'b', id: 'agent-1', role: 'curator' };

export class MockComb {
  /** Every command that was carried out, in order. */
  readonly commands: Command[] = [];
  readonly #done = new Set<string>();
  readonly #pages = new Map<string, Stored>();
  /** Another one after every change of a page. */
  #revision = 0;
  /** What a check of this Comb finds, besides what the pages themselves show. */
  findings: { slug: string; kind: string; detail: string }[] = [];
  /** What is wrong with relations, as Comb reports it. */
  relations: Data[] = [];
  /** How many more there are of those. */
  omitted = 0;
  /** Why it no longer asks the embedding model about new pages. */
  stopped: { code: string; message: string } | null = null;
  /** How many pages it reads to answer one question about all of them. */
  pace = Infinity;
  /** The version in which it has read each page. */
  readonly #read = new Map<string, number>();
  /** Whether a search can find pages by meaning. */
  embeddings = false;
  /** Why not, when it cannot. */
  fallback = 'embeddings_unavailable';

  /** In `text`, `[1]` cites the first piece of evidence. */
  add(slug: string, page: NewPage = {}) {
    const { title = slug, kind = 'component', text = 'Some words.', reviewed = false } = page;
    const { evidence = [], by = CURATOR, metadata = {} } = page;
    const id = (index: number) => `${slug.replaceAll('/', '-')}-${index + 1}`;
    const timeline = evidence.map(([source, words], index) => ({
      metadata: { id: id(index), at: at(9), source, actor: by, run: null, consolidation: null },
      text: words,
    }));
    this.#revision += 1;
    this.#pages.set(slug, {
      slug,
      version: 1,
      unverified: !reviewed,
      filed: null,
      text: text.replace(/\[(\d)\]/g, (_, count) => `[evidence:${id(Number(count) - 1)}]`),
      metadata: {
        title,
        type: kind,
        tags: [],
        aliases: [],
        created_at: at(9),
        updated_at: at(9),
        author: by,
        promotion: reviewed ? review(by === PERSON ? null : evidence.length) : null,
        consolidated_into: [],
        decision: null,
        external: false,
        ...metadata,
      },
      timeline: timeline.toReversed(),
    });
  }

  /** An agent adds to a page. The review of its text still counts, but nobody has seen this. */
  append(slug: string, source: string, text: string) {
    const page = this.#get(slug);
    const metadata = { at: at(11), source, actor: CURATOR, run: null, consolidation: null };
    page.timeline.unshift({ metadata: { ...metadata, id: `${slug}-new` }, text });
    page.metadata.decision = null;
    this.#change(page);
  }

  /** Comb saves a page again, as it does with a file that somebody edited by hand. */
  save(slug: string) {
    this.#change(this.#get(slug));
  }

  /** Somebody has decided a proposal elsewhere. */
  decide(slug: string, page?: NewPage) {
    if (page) this.add(slug, page);
    const record = { decision: 'accept', reason: 'Yes.', by: PERSON, at: at(10) };
    this.#get(slug).metadata.decision = record;
  }

  /** An agent makes a note part of another page. */
  consolidate(slug: string) {
    const page = this.#get(slug);
    this.#change(page);
    page.filed = page.version;
  }

  ask(question: Data): unknown {
    const slug = typeof question.slug === 'string' ? question.slug : '';
    switch (question.op) {
      case 'pages':
        return this.#list();
      case 'page':
        return this.#pages.has(slug) ? this.#reply(this.#get(slug)) : null;
      case 'links':
        return this.#links(slug, question.incoming === true, question.after);
      case 'search':
        return this.#search(question.query as string);
      case 'problems':
        return this.#problems();
      default:
        return null;
    }
  }

  /** The error's status, or null once it happened. */
  run(id: string, command: Command): 404 | 409 | null {
    if (this.#done.has(id)) return null;
    const page = this.#pages.get(command.slug);
    if (!page) return 404;
    if (command.hash !== hash(page)) return 409;
    this.#done.add(id);
    this.commands.push(command);
    this.#change(page);
    if (command.op === 'remove') this.#pages.delete(command.slug);
    if (command.op === 'review') {
      page.unverified = false;
      page.metadata.promotion = review(page.timeline.length);
    }
    if (command.op === 'decide') {
      const { decision, reason } = command;
      const record = { decision, reason, by: PERSON, at: at(12) };
      page.metadata.decision = record;
      const metadata = {
        id: `${page.slug}-decided`,
        at: at(12),
        source: 'review:explicit-decision',
      };
      page.timeline.unshift({
        metadata: { ...metadata, actor: PERSON, run: null, consolidation: null },
        text: `Source payload (JSON):\n\n    ${JSON.stringify(record)}`,
      });
    }
    return null;
  }

  #change(page: Stored) {
    page.version += 1;
    this.#revision += 1;
  }

  #get(slug: string): Stored {
    const page = this.#pages.get(slug);
    if (!page) throw new Error(`There is no page ${slug}`);
    return page;
  }

  #list() {
    let left = this.pace;
    return [...this.#pages.values()]
      .toSorted((a, b) => (a.slug < b.slug ? -1 : 1))
      .map((page) => {
        const { slug, version, unverified, metadata } = page;
        if (this.#read.get(slug) !== version && left > 0) {
          this.#read.set(slug, version);
          left -= 1;
        }
        const known = this.#read.get(slug) === version;
        return {
          slug,
          hash: hash(page),
          kind: metadata.type,
          title: metadata.title,
          unverified,
          ...(known ? standing(page) : { reviewed: false, waits: false }),
          known,
        };
      });
  }

  #reply(page: Stored) {
    const { slug, unverified, text: compiled, metadata, timeline } = page;
    return {
      slug,
      hash: hash(page),
      markdown: '',
      unverified,
      ...standing(page),
      unreviewed: unreviewed(page),
      page: { compiled, metadata, timeline },
    };
  }

  #links(slug: string, incoming: boolean, after: unknown) {
    const from = [...this.#pages.values()].flatMap((page) =>
      targets(page.text).map(([target, relation]) => ({ source: page.slug, target, relation })),
    );
    const references = from
      .filter(({ source, target }) => slug === (incoming ? target : source))
      .map(({ source, target, relation }) => ({
        slug: incoming ? source : target,
        ordinary: relation ? [] : ['slug'],
        typed: relation ? [{ predicate: relation, unverified: false }] : [],
      }))
      .toSorted((a, b) => (a.slug < b.slug ? -1 : 1))
      .filter((reference) => typeof after !== 'string' || reference.slug > after);
    const listed = references.slice(0, LINKED);
    const more = references.length > LINKED;
    return {
      slug,
      incoming,
      references: listed,
      next_after: more ? listed.at(-1)?.slug : null,
      generation: { identity: 'mock', revision: this.#revision },
      complete: this.relations.every(({ kind }) => kind !== 'extraction'),
    };
  }

  #search(query: string) {
    const words = query.toLowerCase().split(/\s+/);
    const results = [...this.#pages.values()].flatMap((page) => {
      const { slug, metadata, unverified } = page;
      const fresh = new Set(unreviewed(page));
      const places = [
        { text: page.text, unverified },
        ...page.timeline.map((entry) => ({
          text: entry.text,
          unverified: fresh.has(entry.metadata.id),
        })),
      ];
      const wordIn = (text: string) => words.find((each) => text.toLowerCase().includes(each));
      const place = places.find(({ text }) => wordIn(text)) ?? { text: page.text, unverified };
      const word = wordIn(`${metadata.title} ${place.text}`);
      if (!word && !this.embeddings) return [];
      const start = word ? place.text.toLowerCase().indexOf(word) : -1;
      const bytes = (length: number) =>
        new TextEncoder().encode(place.text.slice(0, length)).length;
      return {
        slug,
        title: metadata.title,
        type: metadata.type,
        matched_by: word ? 'text' : 'vector',
        snippet: place.text,
        highlights: word && start >= 0 ? [[bytes(start), bytes(start + word.length)]] : [],
        unverified: place.unverified,
        page_unverified: unverified,
      };
    });
    const total = this.#pages.size;
    return {
      results,
      mode: this.embeddings ? 'hybrid' : 'text',
      fallback: this.embeddings ? null : this.fallback,
      coverage: {
        total,
        embedded: this.embeddings ? total : 0,
        pending: this.embeddings ? 0 : total,
        rejected: 0,
      },
    };
  }

  #problems() {
    const pages = [...this.#pages.values()];
    const broken = pages.flatMap(({ slug, text }) =>
      targets(text)
        .filter(([target]) => !this.#pages.has(target))
        .map(([detail]) => ({ slug, kind: 'broken_link', detail })),
    );
    const dangling = pages.flatMap(({ slug, text, timeline }) =>
      cited(text)
        .filter((id) => timeline.every(({ metadata }) => metadata.id !== id))
        .map((detail) => ({ slug, kind: 'dangling_citation', detail })),
    );
    return {
      findings: [...this.findings, ...broken, ...dangling],
      findings_truncated: false,
      embedding_worker_error: this.stopped,
      graph: { problems: this.relations, problems_omitted: this.omitted },
    };
  }
}

const hash = ({ slug, version }: Stored) => `${slug}@${version}`;
/** The evidence that no person wrote or reviewed. */
function unreviewed({ metadata: { promotion }, timeline }: Stored): string[] {
  return timeline
    .slice(0, timeline.length - (promotion?.evidence?.count ?? 0))
    .filter(({ metadata }) => metadata.actor.kind !== 'human')
    .map(({ metadata }) => metadata.id);
}
function standing(page: Stored) {
  const { slug, version, unverified, filed, metadata } = page;
  const reviewed = !unverified && unreviewed(page).length === 0;
  const waits = slug.startsWith('review/')
    ? metadata.decision === null
    : !reviewed && filed !== version;
  return { reviewed, waits };
}
const review = (count: number | null) => ({
  digest: '',
  by: PERSON,
  at: at(10),
  evidence: count === null ? null : { count, digest: '', by: PERSON, at: at(10) },
});
const targets = (text: string) =>
  [...text.matchAll(/\[\[(?:([a-z_]+)::)?([a-z0-9_/-]+)[^\]]*\]\]/g)].map(
    ([, relation, target = '']) => [target, relation] as const,
  );
