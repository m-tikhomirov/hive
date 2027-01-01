/** Plain words for what agents do. */
import type { AgentEvent, LiveItem, ToolItem } from '@/api/schema';

export type Tone = 'quiet' | 'problem';

export interface Tool {
  /** What happened, for example "Ran" before a command. */
  doing: { running: string; done: string };
  /** The command or files, set in code type. */
  subject: string;
  failed: boolean;
  exitCode: number | null;
}

const COMMAND = { running: 'Running', done: 'Ran' };
const FILES = { running: 'Editing', done: 'Edited' };
const USED = { running: 'Using', done: 'Used' };

/** Hive's own tools, which agents use to work together. */
const HIVE_TOOLS: Record<string, Tool['doing']> = {
  hive_spawn: { running: 'Starting an agent', done: 'Started an agent' },
  hive_send: { running: 'Sending a message', done: 'Sent a message' },
  hive_complete: { running: 'Finishing', done: 'Finished its task' },
  hive_terminate: { running: 'Ending an agent', done: 'Ended an agent' },
  hive_agents: { running: 'Looking at the agents', done: 'Looked at the agents' },
  hive_status: { running: 'Checking an agent', done: 'Checked an agent' },
  hive_read: { running: 'Reading a conversation', done: 'Read a conversation' },
};

/** Codex calls a server's tool "hive/hive_ask", Claude "mcp__hive__hive_ask". */
const bare = (tool: string): string => tool.split(/\/|__/).at(-1) ?? '';

/** Hive's tool for questions, which have their own events. */
export const asksPerson = (tool: string | null | undefined): boolean =>
  bare(tool ?? '') === 'hive_ask';

function named(tool: string): Pick<Tool, 'doing' | 'subject'> {
  const own = HIVE_TOOLS[bare(tool)];
  return own ? { doing: own, subject: '' } : { doing: USED, subject: tool || 'a tool' };
}

export function describeTool(item: ToolItem): Tool {
  const exitCode = item.exitCode ?? null;
  const failed = item.status === 'failed' || (exitCode !== null && exitCode !== 0);
  const common = { failed, exitCode };
  switch (item.type) {
    case 'commandExecution': {
      const words = item.command ?? '';
      return { ...common, doing: COMMAND, subject: Array.isArray(words) ? words.join(' ') : words };
    }
    case 'fileChange': {
      const paths = (item.changes ?? []).flatMap(({ path }) => path ?? []);
      return { ...common, doing: FILES, subject: paths.join(', ') };
    }
    case 'mcpToolCall':
      return { ...common, ...named([item.server, item.tool].filter(Boolean).join('/')) };
    default:
      return { ...common, ...named(item.tool ?? '') };
  }
}

export function liveTool({ tool, text }: LiveItem): Tool {
  const common = { failed: false, exitCode: null };
  if (tool === 'command') return { ...common, doing: COMMAND, subject: text ?? '' };
  if (tool === 'file_change') return { ...common, doing: FILES, subject: text ?? '' };
  return { ...common, ...named(tool ?? '') };
}

const quiet = (text: string) => ({ text, tone: 'quiet' as const });
const problem = (text: string, detail?: string | null) => ({
  text: detail ? `${text} ${detail}` : text,
  tone: 'problem' as const,
});

/** Events worth a line of their own. Routine ones say nothing. */
export function noticeOf({ type, data }: AgentEvent): { text: string; tone: Tone } | null {
  switch (type) {
    case 'turn_finished':
      if (data.status === 'failed') return problem('This turn failed.');
      return data.status === 'interrupted' ? quiet('Interrupted') : null;
    case 'execution_failed':
      return problem('The agent stopped because of a problem.', data.error);
    case 'execution_stopped':
      return quiet('Stopped');
    case 'lifetime_expired':
      return quiet('Ended together with the agent that started it');
    case 'task_completed':
      return quiet('Finished its task');
    case 'steering_rejected':
      return problem("The message couldn't be delivered during this turn.");
    case 'steering_uncertain':
      return problem("Hive can't tell whether the message reached this turn.");
    case 'auth_switched':
      return quiet(`Moved from login ${data.from ?? 'unknown'} to ${data.to ?? 'unknown'}`);
    case 'model_rerouted':
      return quiet('The provider answered with a different model');
    case 'options_changed':
      return quiet('Its settings changed');
    case 'branch_failed':
      return problem("The conversation couldn't be branched.");
    default:
      return null;
  }
}
