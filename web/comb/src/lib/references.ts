/**
 * Comb's own notation inside Markdown: `[evidence:ID]` cites an entry below, and
 * `[[slug]]`, `[[slug|words]]` and `[[relation::slug]]` name another page.
 */
const TOKEN = /\[evidence:([^\]\s]+)\]|\[\[(?:([a-z_]+)::)?([a-z0-9_/-]+)(?:\|([^\]]+))?\]\]/g;

/** The parts of Markdown's tree that matter here. */
interface Node {
  type: string;
  value?: string;
  url?: string;
  children?: Node[];
  data?: { hProperties: Record<string, string> };
}

const text = (value: string): Node => ({ type: 'text', value });
const link = (properties: Record<string, string>, words: string): Node => ({
  type: 'link',
  url: '#',
  children: [text(words)],
  data: { hProperties: properties },
});

function split(value: string): Node[] {
  const nodes: Node[] = [];
  let end = 0;
  for (const match of value.matchAll(TOKEN)) {
    const [token, evidence, relation, slug = '', words = ''] = match;
    if (match.index > end) nodes.push(text(value.slice(end, match.index)));
    end = match.index + token.length;
    if (evidence) nodes.push(link({ 'data-evidence': evidence }, evidence));
    else
      nodes.push(
        link({ 'data-page': slug, ...(relation && { 'data-relation': relation }) }, words),
      );
  }
  if (end < value.length) nodes.push(text(value.slice(end)));
  return nodes;
}

function rewrite(node: Node) {
  // A link inside a link would be no link at all.
  if (!node.children || node.type === 'link' || node.type === 'linkReference') return;
  node.children = node.children.flatMap((child) =>
    child.type === 'text' ? split(child.value ?? '') : [child],
  );
  node.children.forEach(rewrite);
}

/** A remark plugin: references become links that say what they refer to. */
export const references = () => rewrite;

/** The entries that a text cites, in the order in which it does. */
export const cited = (markdown: string): string[] => [
  ...new Set([...markdown.matchAll(TOKEN)].flatMap(([, evidence]) => evidence ?? [])),
];

/** The page that a relative Markdown link on `from` means. */
export function relative(href: string, from: string): string | null {
  if (/^([a-z][a-z0-9+.-]*:|[/#?])/i.test(href)) return null;
  const { pathname } = new URL(href, `http://comb/${from}`);
  return pathname.slice(1).replace(/\.md$/, '');
}
