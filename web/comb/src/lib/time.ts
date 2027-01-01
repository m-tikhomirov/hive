const DAY = 24 * 3600;
const clock = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
const day = new Intl.DateTimeFormat(undefined, { day: 'numeric', month: 'short' });
const dated = new Intl.DateTimeFormat(undefined, {
  day: 'numeric',
  month: 'short',
  year: 'numeric',
});
const whole = new Intl.DateTimeFormat(undefined, { dateStyle: 'full', timeStyle: 'short' });

/** "14:54" for today, otherwise the day, with the year when it is not this one. */
export function when(seconds: number, now: number): string {
  const year = (value: number) => new Date(value * 1000).getFullYear();
  if (Math.abs(now - seconds) < DAY / 2) return clock.format(seconds * 1000);
  return (year(seconds) === year(now) ? day : dated).format(seconds * 1000);
}

export const inFull = (seconds: number): string => whole.format(seconds * 1000);
