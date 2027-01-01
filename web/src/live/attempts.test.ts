import type { Command, DeliveryMode } from '@/api/commands';
import { describe, expect, it } from 'vitest';
import { createAttempts } from './attempts';

const send = (body: string, target = 'a', mode: DeliveryMode = 'next-turn'): Command => ({
  op: 'send',
  target,
  body,
  mode,
});

function setup() {
  let count = 0;
  const attempts = createAttempts(() => `id-${(count += 1)}`);
  return { ...attempts, idFor: (command: Command) => attempts.start(command).id };
}

describe('trying the same thing again', () => {
  it('uses the same ID while nobody knows whether it happened', () => {
    const { idFor } = setup();
    expect([idFor(send('Hi')), idFor(send('Hi'))]).toEqual(['id-1', 'id-1']);
    expect(idFor(send('Hi', 'b'))).not.toBe('id-1');
  });

  it('is delivered as chosen now, and remembers how it was sent before', () => {
    const { start } = setup();
    const { id } = start(send('Hi', 'a', 'steer'));
    const steered = send('Hi', 'a', 'steer');
    expect(start(send('Hi'))).toMatchObject({ id, command: send('Hi'), earlier: [steered] });
    expect(start(steered)).toMatchObject({ id, command: steered, earlier: [send('Hi')] });
  });

  it('is a new action when it was settled, changed or given up', () => {
    const { idFor, settle, abandon } = setup();
    const ids = [idFor(send('Hi'))];
    settle('id-1');
    ids.push(idFor(send('Hi')), idFor(send('Hello')), idFor(send('Hi')));
    abandon('a');
    ids.push(idFor(send('Hi')));
    expect(new Set(ids).size).toBe(5);
  });

  it('is known for each new agent, whatever becomes of the others', () => {
    const { idFor, settle } = setup();
    const spawn = (body: string): Command => ({ op: 'spawn', body, role: 'lead' });
    const [first, second] = [idFor(spawn('Build it')), idFor(spawn('Test it'))];
    expect(second).not.toBe(first);
    settle(first);
    expect(idFor(spawn('Test it'))).toBe(second);
    expect(idFor(spawn('Build it'))).not.toBe(first);
  });

  it('always happens for things that are repeated on purpose', () => {
    const { idFor } = setup();
    const interrupt: Command = { op: 'interrupt', target: 'a' };
    expect([idFor(interrupt), idFor(interrupt)]).toEqual(['id-1', 'id-2']);
  });
});
