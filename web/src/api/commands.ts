/** What the page can ask Hive to do; the server refuses anything else. */
export type DeliveryMode = 'next-turn' | 'steer' | 'redirect';
export type Sandbox = 'read-only' | 'workspace-write' | 'full-access';
export type Answer = 'accept' | 'decline' | 'cancel';

export interface SpawnCommand {
  op: 'spawn';
  body: string;
  role?: string;
  name?: string;
  cwd?: string;
  node?: string;
  project?: string;
  auth?: string;
  model?: string;
  sandbox?: Sandbox;
}

export type Command =
  | { op: 'send'; target: string; body: string; mode: DeliveryMode }
  | { op: 'interrupt' | 'stop' | 'resume' | 'terminate'; target: string }
  | { op: 'set_name'; target: string; name: string }
  | { op: 'respond'; approval_id: string; action: Answer; content?: Record<string, unknown> }
  | SpawnCommand;
