/** A piece of JSON, as written: a member's name, a string, another value or a mark. */
export interface Token {
  kind: 'name' | 'string' | 'value' | 'mark';
  text: string;
}
export interface Line {
  depth: number;
  tokens: Token[];
}

/** A list or object this short stays on one line, unless it is all there is. */
const SHORT = 44;
/** Longer JSON stays plain, so that a huge answer cannot slow the page down. */
const LONGEST = 20_000;
const TOKEN = /"(?:[^"\\]|\\.)*"|[{}[\]:,]|[^\s{}[\]:,"]+/g;

/**
 * JSON with one member or item per line. It is null for other text and for plain values.
 * Values keep their spelling, because parsing would round long numbers. `alone` is JSON
 * outside a sentence, which is never squeezed into one line.
 */
export function jsonLines(text: string, { alone }: { alone: boolean }): Line[] | null {
  const tokens = tokensOf(text);
  return tokens && layOut(tokens, alone);
}

/**
 * Markdown in which every piece of JSON is code, so that nothing inside it is formatting.
 * JSON on lines of its own becomes a block.
 */
export function markJson(markdown: string): string {
  let marked = '';
  let done = 0;
  START.lastIndex = 0;
  for (let found = START.exec(markdown); found; found = START.exec(markdown)) {
    if (!found.groups?.json) continue;
    const start = START.lastIndex - 1;
    const end = endOf(markdown, start);
    // The rest may still be on its way.
    if (end === null) break;
    START.lastIndex = end;
    const tokens = tokensOf(markdown.slice(start, end));
    if (!tokens) continue;
    const json = tokens.map(({ text }) => text).join('');
    const before = markdown.slice(markdown.lastIndexOf('\n', start) + 1, start);
    const alone = /^[ \t]*$/.test(before) && /^[ \t\r]*(?:\n|$)/.test(markdown.slice(end));
    marked += markdown.slice(done, start) + (alone ? asBlock(json, before) : asCode(json));
    done = end;
  }
  return marked + markdown.slice(done);
}

/** Code, which stays as it is, or the first bracket of what may be JSON. */
const START = new RegExp(
  [
    /^[ \t]*(?<fence>`{3,}|~{3,})[^\n]*(?:\n(?![ \t]*\k<fence>)[^\n]*)*(?:\n[ \t]*\k<fence>[^\n]*)?/, // A fenced block.
    /(?<!`)(?<ticks>`+)(?!`)[^]*?(?<!`)\k<ticks>(?!`)/, // Code in a sentence.
    /^(?: {4}|\t)[^\n]*/, // An indented block.
    /(?<json>\{(?=\s*")|\[(?=\s*\{\s*"))/,
  ]
    .map(({ source }) => source)
    .join('|'),
  'gm',
);

/** Where the bracket at `start` is closed. */
function endOf(text: string, start: number): number | null {
  // A string that is not closed yet goes on to the end.
  const mark = /"(?:[^"\\]|\\[^]?)*(?:"|$)|[{}[\]]/g;
  mark.lastIndex = start;
  let depth = 0;
  for (let found = mark.exec(text); found; found = mark.exec(text)) {
    if (opens(found[0])) depth += 1;
    else if (closes(found[0])) depth -= 1;
    if (depth === 0) return mark.lastIndex;
  }
  return null;
}

function asCode(json: string): string {
  const ticks = '`'.repeat(longestRun(json) + 1);
  return `${ticks} ${json} ${ticks}`;
}

function asBlock(json: string, indent: string): string {
  const fence = '`'.repeat(Math.max(3, longestRun(json) + 1));
  return [fence, json, fence].join(`\n${indent}`);
}

/** The most backticks in a row. */
const longestRun = (text: string) =>
  (text.match(/`+/g) ?? []).reduce((longest, run) => Math.max(longest, run.length), 0);

function tokensOf(text: string): Token[] | null {
  if (text.length > LONGEST || !/^\s*[[{]/.test(text)) return null;
  try {
    JSON.parse(text);
  } catch {
    return null;
  }
  const texts = text.match(TOKEN) ?? [];
  return texts.map((token, at) => ({ kind: kindOf(token, texts[at + 1]), text: token }));
}

function kindOf(token: string, next: string | undefined): Token['kind'] {
  if (token.startsWith('"')) return next === ':' ? 'name' : 'string';
  return /^[{}[\]:,]$/.test(token) ? 'mark' : 'value';
}

function layOut(tokens: Token[], alone: boolean): Line[] {
  const ends = closings(tokens);
  let line: Line = { depth: 0, tokens: [] };
  const lines = [line];
  const startLine = (depth: number) => lines.push((line = { depth, tokens: [] }));
  let next = 0;
  for (const [at, token] of tokens.entries()) {
    if (at < next) continue;
    const end = ends.get(at);
    if (end !== undefined) {
      const whole = tokens.slice(at, Math.min(end, at + SHORT) + 1).map(spacedOut);
      const empty = end === at + 1;
      if (empty || (widthOf(whole) <= SHORT && !(alone && at === 0))) {
        line.tokens.push(...whole);
        next = end + 1;
      } else {
        // Brackets that belong together stand below each other.
        if (line.tokens.length > 0) {
          line.tokens.splice(-1, 1, ...tokens.slice(at - 1, at));
          startLine(line.depth);
        }
        line.tokens.push(token);
        startLine(line.depth + 1);
      }
    } else if (closes(token.text)) {
      startLine(line.depth - 1);
      line.tokens.push(token);
    } else if (token.text === ',') {
      line.tokens.push(token);
      startLine(line.depth);
    } else {
      line.tokens.push(spacedOut(token));
    }
  }
  return lines;
}

/** The place of each opening bracket, with that of the bracket which closes it. */
function closings(tokens: Token[]): Map<number, number> {
  const ends = new Map<number, number>();
  const open: number[] = [];
  tokens.forEach(({ text }, at) => {
    if (opens(text)) open.push(at);
    else if (closes(text)) ends.set(open.pop() ?? 0, at);
  });
  return ends;
}

const opens = (text: string) => text === '{' || text === '[';
const closes = (text: string) => text === '}' || text === ']';
const spacedOut = (token: Token): Token =>
  token.text === ':' || token.text === ',' ? { ...token, text: `${token.text} ` } : token;
const widthOf = (tokens: Token[]) => tokens.reduce((width, { text }) => width + text.length, 0);
