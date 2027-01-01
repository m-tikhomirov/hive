/**
 * A small Hive in memory. Tests talk to it through the same requests as to the
 * real one, and play the agents' part by calling its methods.
 */
import type { Command, SpawnCommand } from '@/api/commands';

type Data = Record<string, unknown>;
interface Event {
  seq: number;
  timestamp: number;
  type: string;
  data: Data;
}
interface Agent {
  row: Data & { id: string; state: string; approval_id: string | null };
  events: Event[];
  turn: string | null;
  /** What the running turn has streamed. */
  live: Data[];
  waiting: string[];
  /** Stopped by somebody, rather than by Hive. */
  paused: boolean;
}
type Send = (frame: Data) => void;

export interface NewAgent {
  name?: string;
  role?: string;
  parent?: string;
  node?: string;
  task?: string;
  row?: Data;
}

const PAGE = 40;
/** Noon, so that no test depends on the day it runs. */
export const NOW = Date.UTC(2026, 5, 15, 12) / 1000;

export class MockHive {
  /** Every command that was carried out, in order. */
  readonly commands: Command[] = [];
  connection = 'live';
  nodes: Data[] | null = null;
  steerable = true;
  /** Set to refuse every conversation that is opened from now on. */
  refusal: Data | null = null;
  choices: Data = {
    roles: [{ name: 'implementor' }, { name: 'reviewer' }],
    profiles: [{ name: 'main', provider: 'codex' }],
    groups: [],
  };
  logins: Data = {
    profiles: [{ name: 'main', provider: 'codex' }],
    groups: [],
    usage: [],
  };

  readonly #agents = new Map<string, Agent>();
  readonly #approvals = new Map<string, Data>();
  readonly #viewers = new Set<{ agent: string | null; send: Send }>();
  readonly #replies = new Map<string, { asked: string; reply: Data }>();
  #count = 0;

  /** An agent that has finished its first turn; `task` is what it was told. */
  add(agent: NewAgent = {}): string {
    const { id, message } = this.#create(agent);
    this.start(id, message);
    this.finish(id);
    return id;
  }

  #create({ name, role = 'implementor', parent, node, task = 'Look around', row }: NewAgent) {
    const id = `agent-${this.#next()}`;
    const message = `message-${this.#next()}`;
    const agent: Agent = {
      row: {
        id,
        name: name ?? null,
        role,
        parent_id: parent ?? null,
        state: 'idle',
        approval_id: null,
        auth: 'main',
        model: 'gpt-5.6-terra',
        sandbox: 'workspace-write',
        ended_at: null,
        ...(node && { node }),
        ...row,
      },
      events: [],
      turn: null,
      live: [],
      waiting: [],
      paused: false,
    };
    this.#agents.set(id, agent);
    const spawned = { parent_id: parent ?? null, body: task, initial_message_id: message };
    this.#event(agent, 'spawned', spawned);
    this.#tree();
    return { id, message };
  }

  /** The agent starts working on a message. */
  start(id: string, message?: string) {
    const agent = this.#agent(id);
    agent.turn = `turn-${this.#next()}`;
    this.#change(agent, { state: 'running' });
    this.#event(agent, 'turn_started', { turn_id: agent.turn, message_id: message });
  }

  /** A message from somebody else than the person at this page. */
  receive(id: string, sender: unknown, body: string) {
    const message = { id: `message-${this.#next()}`, sender, body, mode: 'next-turn' };
    this.#event(this.#agent(id), 'message_accepted', message);
  }

  /** Part of an answer, before it is complete. Those of other machines arrive whole. */
  stream(id: string, text: string, { kind = 'text', item = '' } = {}) {
    const agent = this.#agent(id);
    const { turn, live } = agent;
    if (this.#remote(agent)) return;
    const part = { kind, turn_id: turn, item_id: item || `message-${turn}`, text };
    live.push(part);
    this.#show(id, { type: 'live', agent: id, items: [part] });
  }

  ran(id: string, command: string, { output = '', exitCode = 0 } = {}) {
    const agent = this.#agent(id);
    const item = { type: 'commandExecution', command, aggregatedOutput: output, exitCode };
    this.#event(agent, 'tool_completed', { turn_id: agent.turn, item });
  }

  /** A complete message, after which the turn goes on. */
  say(id: string, text: string, item?: string) {
    const agent = this.#agent(id);
    const common = { turn_id: agent.turn, item_id: item ?? `message-${agent.turn}` };
    this.#event(agent, 'assistant_message', { ...common, text });
  }

  /** The complete answer, which also ends the turn. */
  reply(id: string, text: string) {
    this.say(id, text);
    this.finish(id);
  }

  finish(id: string, status = 'completed') {
    const agent = this.#agent(id);
    this.#event(agent, 'turn_finished', { turn_id: agent.turn, status });
    agent.turn = null;
    agent.live = [];
    this.#change(agent, { state: 'idle' });
    const next = agent.waiting.shift();
    if (next) this.start(id, next);
  }

  /** Its provider stops working. The agent stays until somebody resumes or ends it. */
  fail(id: string, message: string) {
    const agent = this.#agent(id);
    const error = { code: 'provider_failed', message };
    this.#event(agent, 'execution_failed', { error, turn_id: agent.turn });
    agent.turn = null;
    agent.live = [];
    this.#change(agent, { state: 'failed', task_outcome: 'open' });
  }

  ask(id: string, question: Data) {
    const agent = this.#agent(id);
    const approval = {
      id: `approval-${this.#next()}`,
      agent_id: id,
      state: 'pending',
      ...question,
    };
    this.#approvals.set(approval.id, approval);
    const { title = null } = question;
    this.#event(agent, 'approval_requested', { approval_id: approval.id, title });
    this.#change(agent, { approval_id: approval.id });
    this.#show(id, { type: 'approval', agent: id, approval });
    return approval.id;
  }

  /** The agent leaves the tree, as it does once it has ended. */
  end(id: string, outcome = 'completed') {
    const agent = this.#agent(id);
    this.#change(agent, { state: 'stopped', ended_at: NOW, task_outcome: outcome });
  }

  /** Hive stops following a conversation that is open. */
  drop(id: string, error: Data) {
    this.#show(id, { type: 'refused', agent: id, error });
  }

  /** Change how the daemon's connection looks to the page. */
  setConnection(connection: string) {
    this.connection = connection;
    this.#tree();
  }

  setNodes(nodes: Data[]) {
    this.nodes = nodes;
    this.#tree();
  }

  /** Follow the workspace and one conversation until the returned function is called. */
  watch(agent: string | null, send: Send): () => void {
    const viewer = { agent, send };
    this.#viewers.add(viewer);
    send(this.#workspace());
    if (agent !== null) this.#open(agent, send);
    return () => this.#viewers.delete(viewer);
  }

  get viewers(): number {
    return this.#viewers.size;
  }

  history(id: string, before: number): Data | null {
    const agent = this.#agents.get(id);
    if (!agent) return null;
    const earlier = agent.events.filter(({ seq }) => seq < before);
    const events = earlier.slice(-PAGE);
    const older = earlier.length > PAGE ? events[0]?.seq : null;
    return { events: { events: this.#told(agent, events), older, history_expired: false } };
  }

  approval(id: string): Data | undefined {
    return this.#approvals.get(id);
  }

  /**
   * Carry out a command once; a repeat with the same ID gets the same reply, and anything
   * else with that ID is a conflict.
   */
  run(id: string, command: Command): Data | 'conflict' | null {
    const asked = JSON.stringify(command);
    const known = this.#replies.get(id);
    if (known) return known.asked === asked ? known.reply : 'conflict';
    const reply = this.#act(command);
    if (!reply) return null;
    this.commands.push(command);
    this.#replies.set(id, { asked, reply });
    return reply;
  }

  #act(command: Command): Data | null {
    if (command.op === 'spawn') return this.#spawn(command);
    if (command.op === 'respond') return this.#respond(command);
    const agent = this.#agents.get(command.target);
    if (!agent) return null;
    switch (command.op) {
      case 'send':
        this.#accept(agent, command.body, command.mode);
        break;
      case 'set_name':
        this.#change(agent, { name: command.name });
        break;
      case 'interrupt':
        this.finish(agent.row.id, 'interrupted');
        break;
      case 'terminate':
        this.end(agent.row.id, 'terminated');
        break;
      case 'stop':
      case 'resume':
        this.#pause(agent, command.op === 'stop');
    }
    return { agent_id: agent.row.id };
  }

  #pause(agent: Agent, paused: boolean) {
    agent.paused = paused;
    this.#change(agent, { state: paused ? 'stopped' : 'idle' });
  }

  #spawn({ body, name, role, node }: SpawnCommand): Data {
    const { id, message } = this.#create({
      task: body,
      ...(name && { name }),
      ...(role && { role }),
      ...(node && { node }),
    });
    this.start(id, message);
    return { agent_id: id };
  }

  #respond({ approval_id: id, action, content }: Extract<Command, { op: 'respond' }>): Data | null {
    const approval = this.#approvals.get(id);
    const agent = this.#agents.get(String(approval?.agent_id));
    if (approval?.state !== 'pending' || !agent) return null;
    approval.state = 'answered';
    this.#event(agent, 'approval_closed', { approval_id: id, action });
    const body = `Approval ${id}: ${action}\n${JSON.stringify(content)}`;
    this.#event(agent, 'message_accepted', { approval_id: id, sender: 'human', body });
    this.#change(agent, { approval_id: null });
    this.#show(agent.row.id, { type: 'approval', agent: agent.row.id, approval: null });
    return { agent_id: agent.row.id };
  }

  #accept(agent: Agent, body: string, mode: string) {
    const id = `message-${this.#next()}`;
    const waits = agent.turn !== null && mode !== 'steer';
    if (waits) agent.waiting.push(id);
    this.#event(agent, 'message_accepted', { id, sender: 'human', body, mode });
    if (agent.turn === null) this.start(agent.row.id, id);
    else if (!waits) this.#event(agent, 'steering_submitted', { message_id: id });
  }

  #event(agent: Agent, type: string, data: Data) {
    const seq = this.#next();
    agent.events.push({ seq, timestamp: NOW - 600 + seq, type, data });
    this.#refresh(agent, agent.events.slice(-1));
  }

  #change(agent: Agent, row: Data) {
    Object.assign(agent.row, row);
    this.#refresh(agent, []);
    this.#tree();
  }

  #refresh(agent: Agent, events: Event[]) {
    const attach = this.#attach(agent, { events });
    this.#show(agent.row.id, { type: 'refresh', agent: agent.row.id, attach });
  }

  #attach(agent: Agent, page: { events: Event[] }): Data {
    const events = { ...page, events: this.#told(agent, page.events) };
    const remote = this.#remote(agent);
    const own = remote ? { remote } : { paused: agent.paused };
    const row = { ...agent.row, ...own, steering_supported: this.steerable };
    return { agent: row, events, queued: agent.waiting.length };
  }

  #remote({ row }: Agent): boolean {
    const node = this.nodes?.find(({ alias }) => alias === row.node);
    return node !== undefined && !node.local;
  }

  /** Another machine says what happened, and what its agents answered, but no more. */
  #told(agent: Agent, events: Event[]): Event[] {
    if (!this.#remote(agent)) return events;
    const shared: Record<string, string> = { assistant_message: 'text', turn_finished: 'status' };
    return events.map((event) => {
      const field = shared[event.type];
      return { ...event, data: field ? { [field]: event.data[field] } : {} };
    });
  }

  #open(id: string, send: Send) {
    const agent = this.#agents.get(id);
    if (!agent || this.refusal) {
      const error = this.refusal ?? { code: 'unknown_agent', message: 'No such agent.' };
      send({ type: 'refused', agent: id, error });
      return;
    }
    // Unlike history, a snapshot does not say whether there is more.
    const newest = { events: agent.events.slice(-PAGE), history_expired: false };
    send({ type: 'snapshot', agent: id, attach: this.#attach(agent, newest) });
    if (agent.live.length > 0) send({ type: 'live', agent: id, items: agent.live });
    const approval = this.#approvals.get(agent.row.approval_id ?? '');
    if (approval) send({ type: 'approval', agent: id, approval });
  }

  #workspace(): Data {
    const listed = [...this.#agents.values()].filter(({ row }) => row.ended_at === null);
    const agents = listed.map((agent) => ({ ...agent.row, remote: this.#remote(agent) }));
    const tree = { agents, nodes: this.nodes };
    return { type: 'workspace', connection: this.connection, tree, error: null };
  }

  #tree() {
    for (const { send } of this.#viewers) send(this.#workspace());
  }

  #show(agent: string, frame: Data) {
    for (const viewer of this.#viewers) if (viewer.agent === agent) viewer.send(frame);
  }

  #agent(id: string): Agent {
    const agent = this.#agents.get(id);
    if (!agent) throw new Error(`The test uses an agent that does not exist: ${id}`);
    return agent;
  }

  readonly #next = () => (this.#count += 1);
}
