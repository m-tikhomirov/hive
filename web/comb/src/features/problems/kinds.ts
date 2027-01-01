/** What Comb's checks found, in words for a person. */
import type { Problems } from '@comb/api/schema';
import { isNote, isProposal } from '@comb/lib/sections';
import { plural, spaced } from '@shared/lib/words';

interface Kind {
  title: string;
  advice: string;
  /** What the detail is. Without this, every detail of a kind says the same. */
  detail?: 'page' | 'text';
}

/** What could mislead a reader comes first. */
const KINDS: Record<string, Kind> = {
  invalid_page: {
    title: 'Pages that Comb can’t read',
    advice: 'Search leaves them out until somebody repairs their files.',
    detail: 'text',
  },
  dangling_citation: {
    title: 'Missing evidence',
    advice: 'These pages cite evidence that they don’t have.',
  },
  broken_link: {
    title: 'Links to pages that don’t exist',
    advice: 'Somebody should write the page or change the link.',
    detail: 'page',
  },
  external_edit: {
    title: 'Edited outside Comb',
    advice: 'Nobody knows who changed these files, so their earlier reviews do not count.',
  },
  private_state_unprotected: {
    title: 'Private files that others can read',
    advice: 'Comb keeps keys next to its pages. Only you should be able to read them.',
    detail: 'text',
  },
  private_state_tracked: {
    title: 'Private files in Git',
    advice: 'Comb’s own files do not belong in a repository.',
    detail: 'text',
  },
  uncited_paragraph: {
    title: 'Statements without evidence',
    advice: 'Nothing on these pages says where this comes from.',
    detail: 'text',
  },
  unknown_relation: {
    title: 'Relations that Comb doesn’t know',
    advice: 'It knows “depends on”, “implements”, “owned by” and “related to”.',
  },
  unreadable_relation: {
    title: 'Relations that Comb can’t read',
    advice: 'They need a known relation and the name of a page, as in [[depends_on::page]].',
  },
  duplicate_section: {
    title: 'Pages with two lists of relations',
    advice: 'Comb uses neither of them until they are together under one heading.',
  },
  too_many_relations: {
    title: 'Pages with more relations than Comb follows',
    advice: 'Some of them are left out. Moving a part to another page helps.',
  },
  untraced_relation: {
    title: 'Relations whose evidence Comb can’t follow',
    advice: 'A mark for evidence is broken, or there are too many for one relation.',
  },
  index_stale: {
    title: 'Pages that search is behind on',
    advice: 'Run comb sync to bring it up to date.',
  },
  embedding_rejected: {
    title: 'Pages that can’t be found by meaning',
    advice: 'The embedding model refused a part of them. Words still find them.',
    detail: 'text',
  },
  page_near_limit: {
    title: 'Pages that are almost full',
    advice: 'Put further evidence on another page and link to it.',
  },
  orphan: {
    title: 'Pages that nothing links to',
    advice: 'Only a search leads to them.',
  },
  unknown_prefix: {
    title: 'Pages outside the usual sections',
    advice: 'They work, but people and agents may not look for them there.',
  },
  private_state_unchecked: {
    title: 'Private files that Comb could not check',
    advice: 'It can’t tell whether Git keeps them.',
  },
};
const ORDER = Object.keys(KINDS);

export interface Finding {
  slug: string;
  detail: string;
}

export interface Group extends Kind {
  kind: string;
  findings: Finding[];
}

/** Problems with relations, as the kind that says the same to a person. */
const RELATIONS: Record<string, string> = {
  missing_target: 'broken_link',
  unresolved_evidence: 'dangling_citation',
  unknown_predicate: 'unknown_relation',
  malformed_token: 'unreadable_relation',
  invalid_target: 'unreadable_relation',
  occurrence_limit: 'too_many_relations',
  support_limit: 'untraced_relation',
};
const keyOf = ({ kind, slug, detail }: Finding & { kind: string }) => `${kind} ${slug} ${detail}`;

/** Notes, proposals and reports are not meant to have evidence for every sentence. */
const informal = (slug: string) => isNote(slug) || isProposal(slug) || slug.startsWith('reports/');

/** Whether Comb listed everything it found. */
export const isComplete = ({ findings_truncated: cut, graph }: Problems): boolean =>
  !cut && graph.problems_omitted === 0;

const countOf = (problems: Problems): number =>
  grouped(problems).reduce((sum, { findings }) => sum + findings.length, 0);

/** Whether nothing at all is wrong, also with Comb itself. */
export const isSound = (problems: Problems): boolean =>
  isComplete(problems) && problems.embedding_worker_error === null && countOf(problems) === 0;

export function summaryOf(problems: Problems): string {
  const count = countOf(problems);
  if (count > 0) return `${plural(count, 'thing')} to look at.`;
  if (!isComplete(problems)) return 'There are things to look at.';
  return isSound(problems) ? 'Comb found nothing wrong.' : 'Nothing is wrong with the pages.';
}

export function grouped({ findings, graph }: Problems): Group[] {
  const seen = new Set(findings.map(keyOf));
  const relations = graph.problems
    .map(({ kind, extraction_issue: issue, reference, location }) => ({
      slug: location.source,
      kind: RELATIONS[issue ?? kind] ?? issue ?? kind,
      detail: reference ?? '',
    }))
    // A relation is a link too, and may be in the list already.
    .filter((problem) => {
      const key = keyOf(problem);
      return !seen.has(key) && seen.add(key);
    });
  const shown = findings.filter(({ kind, slug }) => {
    // It names every page that a relation elsewhere keeps from being complete.
    if (kind === 'reference_coverage_incomplete') return false;
    return kind !== 'uncited_paragraph' || !informal(slug);
  });
  const place = (kind: string) => (ORDER.includes(kind) ? ORDER.indexOf(kind) : ORDER.length);
  return [...Map.groupBy([...shown, ...relations], ({ kind }) => kind)]
    .toSorted(([a], [b]) => place(a) - place(b))
    .map(([kind, list]) => ({
      kind,
      ...(KINDS[kind] ?? { title: spaced(kind), advice: '', detail: 'text' }),
      findings: list,
    }));
}
