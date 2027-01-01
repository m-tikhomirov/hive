/** What the cell of a page means, in words. */
export function verdict({ reviewed, known }: { reviewed: boolean; known: boolean }): string {
  if (!known) return 'Comb is still reading this page';
  return reviewed ? 'Reviewed' : 'Not reviewed';
}
