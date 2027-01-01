/**
 * What `hivectl web` sends. Most of it is the daemon's own reply, so these
 * decoders name only the fields the page uses and let others pass.
 */
import { failure as errorReply } from '@shared/api/transport';
import { z } from 'zod';

const text = z.string().nullish().default(null);
const time = z.number().nullish().default(null);
const count = z
  .number()
  .nullish()
  .transform((value) => value ?? 0);
const flag = z
  .boolean()
  .nullish()
  .transform((value) => value ?? false);

export const agentRow = z.object({
  id: z.string(),
  name: text,
  role: text,
  parent_id: text,
  state: text,
  task_outcome: text,
  waiting_reason: text,
  approval_id: text,
  auth: text,
  model: text,
  sandbox: text,
  one_shot: flag,
  ended_at: time,
  queued: count,
  node: text,
  remote: flag,
  online: z.boolean().nullish().default(null),
});
export type AgentRow = z.infer<typeof agentRow>;

const nodeRow = z.object({
  alias: z.string(),
  local: flag,
  online: flag,
  observed_at: time,
  projects: z
    .record(z.string(), z.object({ roles: z.array(z.string()).nullish() }))
    .nullish()
    .default(null),
  combs: z
    .array(z.object({ name: text }))
    .nullish()
    .default(null),
});
export type NodeRow = z.infer<typeof nodeRow>;

export const treeReply = z.object({
  agents: z.array(agentRow),
  nodes: z.array(nodeRow).nullish().default(null),
  truncated: flag,
});
export type TreeReply = z.infer<typeof treeReply>;

const artifact = z.object({ id: z.string() });
/** Provider tools differ, so an unexpected shape only loses its description. */
const toolItem = z
  .object({
    id: text,
    type: text,
    status: text,
    exitCode: z.number().nullish(),
    aggregatedOutput: text,
    server: text,
    tool: text,
    command: z.union([z.string(), z.array(z.string())]).nullish(),
    changes: z.array(z.object({ path: text })).nullish(),
  })
  .partial();
export type ToolItem = z.infer<typeof toolItem>;

const eventData = z
  .object({
    parent_id: text,
    id: text,
    message_id: text,
    initial_message_id: text,
    body: text,
    sender: z.union([
      z.string(),
      z.object({ agent: z.string() }).transform(({ agent }) => agent),
      z.object({ id: z.string() }).transform(({ id }) => id),
    ]),
    turn_id: text,
    status: text,
    approval_id: text,
    title: text,
    action: text,
    item_id: text,
    text: text,
    aggregation: text,
    /** Why a run failed. Other events only name a code here. */
    error: z
      .object({ message: z.string() })
      .transform(({ message }) => message)
      .nullish()
      .catch(null),
    from: text,
    to: text,
    item: toolItem.catch({}),
    artifact,
  })
  .partial();
export const agentEvent = z.object({
  seq: z.number(),
  timestamp: z.number(),
  type: z.string(),
  data: eventData.catch({}),
});
export type AgentEvent = z.infer<typeof agentEvent>;

export const eventPage = z.object({
  events: z.array(agentEvent),
  /** Where the page before this one ends, or null at the start. Only history says it. */
  older: z.number().nullish().default(null),
  history_expired: flag,
});
export type EventPage = z.infer<typeof eventPage>;

export const attachReply = z.object({
  agent: agentRow.extend({
    steering_supported: flag,
    /** Whether somebody stopped it. Other machines do not say. */
    paused: z.boolean().nullish().default(null),
  }),
  events: eventPage,
  queued: count,
});
export type AttachReply = z.infer<typeof attachReply>;

export const liveItem = z.object({
  kind: z.string(),
  turn_id: text,
  item_id: text,
  text: text,
  tool: text,
  status: text,
});
export type LiveItem = z.infer<typeof liveItem>;

const choices = z.array(z.string());
const labeled = z.array(z.object({ const: z.string(), title: z.string() }));
export const formField = z.object({
  type: z.enum(['string', 'number', 'integer', 'boolean', 'array']),
  title: text,
  description: text,
  default: z.unknown().optional(),
  enum: choices.optional(),
  oneOf: labeled.optional(),
  items: z.object({ enum: choices.optional(), anyOf: labeled.optional() }).optional(),
  format: text,
  minLength: z.number().optional(),
  maxLength: z.number().optional(),
  minimum: z.number().optional(),
  maximum: z.number().optional(),
  minItems: z.number().optional(),
  maxItems: z.number().optional(),
});
export type FormFieldSchema = z.infer<typeof formField>;
export const formSchema = z.object({
  properties: z.record(z.string(), formField),
  required: z.array(z.string()).nullish().default([]),
});
export type FormSchema = z.infer<typeof formSchema>;

export const approval = z.object({
  id: z.string(),
  title: text,
  message: text,
  destructive: flag,
  schema: formSchema.nullish().default(null),
});
export type Approval = z.infer<typeof approval>;
export const approvalReply = z.object({ approval });

const failure = errorReply('Hive');
export type Failure = z.infer<typeof failure>;

const connection = z.enum(['connecting', 'live', 'waiting', 'lost', 'refused']);
export type DaemonConnection = z.infer<typeof connection>;

const named = { agent: z.string() };
/** One line of the event stream. */
export const frame = z.discriminatedUnion('type', [
  z.object({
    type: z.literal('workspace'),
    connection,
    tree: treeReply.nullable(),
    error: failure.nullable(),
  }),
  z.object({ type: z.literal('snapshot'), ...named, attach: attachReply }),
  z.object({ type: z.literal('refresh'), ...named, attach: attachReply }),
  z.object({ type: z.literal('live'), ...named, items: z.array(liveItem) }),
  z.object({ type: z.literal('resync'), ...named }),
  z.object({ type: z.literal('approval'), ...named, approval: approval.nullable() }),
  z.object({ type: z.literal('waiting'), ...named, waiting: z.boolean() }),
  z.object({ type: z.literal('lost'), ...named }),
  z.object({ type: z.literal('purged'), ...named }),
  z.object({ type: z.literal('problem'), ...named, error: failure }),
  z.object({ type: z.literal('refused'), ...named, error: failure }),
]);
export type Frame = z.infer<typeof frame>;
export type ConversationFrame = Exclude<Frame, { type: 'workspace' }>;

export const session = z.object({ version: z.string(), directory: z.string() });
export type Session = z.infer<typeof session>;

const login = z.object({ name: z.string(), provider: text });
export const spawnChoices = z.object({
  roles: z.array(login),
  profiles: z.array(login),
  groups: z.array(login),
});
export type SpawnChoices = z.infer<typeof spawnChoices>;

/** Repairing a login starts a new record; agents may still use an older one. */
const availability = z.object({ state: text, until: time, reason: text, updated_at: z.number() });
const member = z.object({ profile: z.string() });
export const loginsReply = z.object({
  profiles: z.array(login.extend({ availability: z.array(availability).nullish().default([]) })),
  groups: z.array(
    z.object({
      name: z.string(),
      provider: text,
      mode: text,
      members: z.array(member),
      paid_tail: z
        .array(member)
        .nullish()
        .transform((value) => value ?? []),
    }),
  ),
  usage: z.array(
    z.object({
      auth: text,
      observed_at: time,
      windows: z
        .array(
          z.object({
            name: text,
            used_percent: z.number(),
            minutes: z.number().nullish().default(null),
            resets_at: time,
          }),
        )
        .nullish()
        .default([]),
    }),
  ),
});
export type LoginsReply = z.infer<typeof loginsReply>;

export const historyReply = z.object({ events: eventPage });
export const commandReply = z.object({ agent_id: text });
export type CommandReply = z.infer<typeof commandReply>;
