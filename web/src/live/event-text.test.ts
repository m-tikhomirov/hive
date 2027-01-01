import { agentEvent, liveItem, type ToolItem } from '@/api/schema';
import { describe, expect, it } from 'vitest';
import { asksPerson, describeTool, liveTool, noticeOf } from './event-text';

const said = ({ doing, subject }: ReturnType<typeof describeTool>) =>
  [doing.done, subject].filter(Boolean).join(' ');

describe('a tool', () => {
  it.each<[ToolItem, string]>([
    [{ type: 'mcpToolCall', server: 'hive', tool: 'hive_spawn' }, 'Started an agent'],
    [{ type: 'dynamicToolCall', tool: 'mcp__hive__hive_send' }, 'Sent a message'],
    [{ type: 'dynamicToolCall', tool: 'mcp__notes__find' }, 'Used mcp__notes__find'],
    [{ type: 'mcpToolCall', server: 'notes', tool: 'find' }, 'Used notes/find'],
    [{ type: 'dynamicToolCall' }, 'Used a tool'],
    [{ type: 'commandExecution', command: ['ls', '-l'] }, 'Ran ls -l'],
    [{ type: 'fileChange', changes: [{ path: 'a' }, { path: 'b' }] }, 'Edited a, b'],
  ])('is named by what it does: %o', (item, words) => {
    expect(said(describeTool(item))).toBe(words);
  });

  it('has the same name while it runs', () => {
    const running = liveItem.parse({ kind: 'tool_started', tool: 'mcp__hive__hive_spawn' });
    expect(liveTool(running).doing.running).toBe('Starting an agent');
  });

  it.each(['hive/hive_ask', 'mcp__hive__hive_ask', 'hive_ask'])('may ask a person: %s', (tool) => {
    expect(asksPerson(tool)).toBe(true);
  });
});

describe('a failure', () => {
  const notice = (type: string, data: object) =>
    noticeOf(agentEvent.parse({ seq: 1, timestamp: 1, type, data }));

  it.each(['steering_rejected', 'steering_uncertain', 'branch_failed'])(
    'is told without its code: %s',
    (type) => {
      const told = notice(type, { error: 'turn_state_unknown', code: 'turn_state_unknown' });
      expect(told?.tone).toBe('problem');
      expect(told?.text).not.toContain('_');
    },
  );

  it('of a run gives the reason', () => {
    const error = { code: 'provider_failed', message: 'No credit is left.' };
    expect(notice('execution_failed', { error })?.text).toMatch(/No credit is left\.$/);
  });
});
