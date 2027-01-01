/** A search result's excerpt, without the notation around its words. */
export interface Piece {
  text: string;
  /** Whether the query asked for this. */
  found: boolean;
}

/** What an excerpt is cleared of. It may start or end in the middle of a reference. */
const NOTATION =
  /^[\w:/-]*\]{1,2}|\[evidence:[^\]]*(?:\]|$)|\[\[(?:[a-z_]+::)?([^\]|]*)(?:\|([^\]]*))?(?:\]\]?|$)|[*`#|]+|^\s*[-\d.]+\s|\s-{3,}/gm;

/** `ranges` count UTF-8 bytes; `titleOf` names the pages that an excerpt links to. */
export function excerpt(
  raw: string,
  ranges: [number, number][],
  titleOf: (slug: string) => string,
): Piece[] {
  const bytes = new TextEncoder().encode(raw);
  const position = (count: number) => new TextDecoder().decode(bytes.subarray(0, count)).length;
  const marks = ranges.map(([start, end]) => ({ start: position(start), end: position(end) }));
  const marked = (at: number) => marks.some(({ start, end }) => at >= start && at < end);

  const pieces: Piece[] = [];
  const add = (text: string, found: boolean) => {
    const last = pieces.at(-1);
    if (last?.found === found) last.text += text;
    else if (text) pieces.push({ text, found });
  };
  const plain = (start: number, end: number) => {
    for (let at = start; at < end; at += 1) add(raw.charAt(at), marked(at));
  };
  let end = 0;
  for (const match of raw.matchAll(NOTATION)) {
    plain(end, match.index);
    end = match.index + match[0].length;
    const [, slug, words] = match;
    if (slug)
      add(
        words ?? titleOf(slug),
        marks.some((m) => m.start < end && m.end > match.index),
      );
  }
  plain(end, raw.length);
  return pieces;
}
