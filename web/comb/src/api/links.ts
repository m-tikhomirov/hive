import type { LinkPage, Reference } from './schema';

export interface Links {
  references: Reference[];
  /** Why there may be more: Comb kept changing meanwhile, or cannot read some relations. */
  gap: 'changes' | 'relations' | null;
}

/** How often to start over because Comb changes at the same time. */
const AGAIN = 3;

/** The links of a page as they were at one moment, however many questions that takes. */
export async function allLinks(ask: (after?: string) => Promise<LinkPage>): Promise<Links> {
  let parts: LinkPage[] = [];
  let changes = 0;
  for (;;) {
    const part = await ask(parts.at(-1)?.next_after ?? undefined);
    if (parts[0] && momentOf(parts[0]) !== momentOf(part)) {
      changes += 1;
      // What belongs together stays together, even when it is not all.
      if (changes > AGAIN) return { references: joined(parts), gap: 'changes' };
      parts = [];
      continue;
    }
    parts.push(part);
    if (part.next_after === null)
      return { references: joined(parts), gap: part.complete ? null : 'relations' };
  }
}

const joined = (parts: LinkPage[]) => parts.flatMap(({ references }) => references);
const momentOf = ({ generation: { identity, revision } }: LinkPage) => `${identity} ${revision}`;
