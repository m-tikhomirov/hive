import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import { onMachine } from './machines';
import { formatRoute, parseRoute, VIEWS, type Route } from './routes';

describe('routes', () => {
  const agent = fc.option(fc.string({ minLength: 1, unit: 'grapheme' }));
  const route: fc.Arbitrary<Route> = fc.oneof(
    fc.record({ view: fc.constantFrom('hive' as const, 'chats' as const), agent }),
    fc.record({ view: fc.constantFrom('needs-you', 'machines', 'logins') }) as fc.Arbitrary<Route>,
  );

  it('read back as they were written', async () => {
    await fc.assert(
      fc.property(route, (value) => {
        expect(parseRoute(formatRoute(value))).toEqual(value);
      }),
    );
  });

  it.each(['/nowhere', '/machines/one', '/hive/a/b', '//'])('do not include %s', (path) => {
    expect(parseRoute(path)).toBeNull();
  });

  it('survive a broken escape', () => {
    expect(parseRoute('/hive/%E0')).toEqual({ view: 'hive', agent: '%E0' });
  });

  it('have every view in the navigation once', () => {
    expect(new Set(VIEWS.map(({ view }) => view)).size).toBe(5);
  });
});

it('places things on machines', () => {
  expect([onMachine('This computer'), onMachine('studio')]).toEqual([
    'on this computer',
    'on studio',
  ]);
});
