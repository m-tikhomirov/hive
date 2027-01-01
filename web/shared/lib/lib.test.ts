import { describe, expect, it, vi } from 'vitest';
import { browserNavigation } from './navigation';
import { at, duration } from './time';
import { plural, spaced } from './words';

describe('browser navigation', () => {
  it('reports its own moves and the back button, until unsubscribed', () => {
    window.history.replaceState(null, '', '/');
    const navigation = browserNavigation(window);
    const listener = vi.fn();
    const stop = navigation.subscribe(listener);
    navigation.go('/machines');
    navigation.go('/machines');
    expect(navigation.path()).toBe('/machines');
    expect(listener).toHaveBeenCalledTimes(1);
    window.dispatchEvent(new PopStateEvent('popstate'));
    expect(listener).toHaveBeenCalledTimes(2);
    stop();
    window.dispatchEvent(new PopStateEvent('popstate'));
    expect(listener).toHaveBeenCalledTimes(2);
  });
});

describe('words', () => {
  it('count, name and place things', () => {
    expect([plural(1, 'agent'), plural(0, 'agent')]).toEqual(['1 agent', '0 agents']);
    expect(spaced('needs_review-now')).toBe('Needs review now');
  });
});

describe('times', () => {
  it.each([
    [0, 'less than a minute'],
    [59, 'less than a minute'],
    [60, '1 min'],
    [3600, '1 h'],
    [3900, '1 h 5 min'],
    [86_400, '1 day'],
    [200_000, '2 days'],
  ])('say %d seconds as "%s"', (seconds, words) => {
    expect(duration(seconds)).toBe(words);
  });

  it('name the day only when it is not close', () => {
    const noon = Date.UTC(2026, 5, 15, 12) / 1000;
    expect(at(noon - 60, noon)).not.toMatch(/Jun/);
    expect(at(noon - 86_400, noon)).toMatch(/Jun/);
  });
});
