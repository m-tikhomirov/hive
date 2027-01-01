import type { Conversation } from '@/live/conversation';
import { useAgent, useGo, useLive } from '@/live/hooks';
import { useServices } from '@/live/services';
import type { Agent } from '@/live/workspace';
import { onMachine } from '@/lib/machines';
import { classes, spaced } from '@shared/lib/words';
import { Button, IconButton } from '@shared/ui/Button';
import { Icon } from '@shared/ui/Icon';
import { Avatar } from '@/ui/Mark';
import { Empty, Problem } from '@shared/ui/Page';
import { AgentMenu } from './AgentMenu';
import styles from './ChatPane.module.css';
import { Composer } from './Composer';
import { InterruptButton } from './InterruptButton';
import { Log } from './Log';

interface Props {
  agentId: string;
  /** Fills the window instead of sitting beside the hive. */
  wide: boolean;
}

export function ChatPane({ agentId, wide }: Props) {
  const conversation = useLive((state) => state.conversation);
  const open = conversation?.agent === agentId ? conversation : null;
  // The workspace has the newest state, but does not list agents that ended earlier.
  const agent = useAgent(agentId) ?? open?.details ?? null;
  const label = agent?.label ?? 'this agent';
  return (
    <section
      className={classes(styles.pane, wide && styles.wide)}
      aria-label={`Conversation with ${label}`}
    >
      <Header agent={agent} paused={open?.details?.paused ?? null} agentId={agentId} wide={wide} />
      <Body conversation={open} agent={agent} label={label} />
    </section>
  );
}

interface HeaderProps extends Props {
  agent: Agent | null;
  paused: boolean | null;
}

function Header({ agent, paused, agentId, wide }: HeaderProps) {
  const go = useGo();
  const Title = wide ? 'h1' : 'h2';
  return (
    <header className={styles.header}>
      {agent && <Avatar agent={agent} size={44} />}
      <div className={styles.title}>
        <Title>{agent?.label ?? 'Opening…'}</Title>
        {agent && <p>{about(agent)}</p>}
      </div>
      {agent?.status === 'working' && <InterruptButton agentId={agentId} />}
      {agent && <AgentMenu agent={agent} paused={paused} />}
      {wide ? (
        <IconButton label="Show in the hive" onClick={() => go({ view: 'hive', agent: agentId })}>
          <Icon name="hive" />
        </IconButton>
      ) : (
        <>
          <IconButton label="Open full width" onClick={() => go({ view: 'chats', agent: agentId })}>
            <Icon name="expand" />
          </IconButton>
          <IconButton label="Close" onClick={() => go({ view: 'hive', agent: null })}>
            <Icon name="close" />
          </IconButton>
        </>
      )}
    </header>
  );
}

const LIMITS: Record<string, string> = {
  'read-only': 'read only',
  'full-access': 'full access',
};

/** "Reviewer, read only, gpt-6-luna on studio". */
function about(agent: Agent): string {
  const parts = [
    agent.role && agent.role !== agent.label ? spaced(agent.role) : null,
    LIMITS[agent.sandbox ?? ''],
    agent.oneShot ? 'one task' : null,
    [agent.model, onMachine(agent.machine)].filter(Boolean).join(' '),
  ];
  return parts.filter(Boolean).join(', ');
}

interface BodyProps {
  conversation: Conversation | null;
  agent: Agent | null;
  label: string;
}

function Body({ conversation, agent, label }: BodyProps) {
  const { live } = useServices();
  if (conversation?.phase === 'gone') {
    return (
      <Empty title="This agent no longer exists">
        <span>It was deleted, or the address is wrong.</span>
      </Empty>
    );
  }
  if (!conversation?.details) return <NotYet conversation={conversation} />;
  const { agent: id, phase, lost, problem, details } = conversation;
  const retry = phase === 'refused' ? () => live.open(id) : undefined;
  return (
    <>
      {lost && <Problem>Not up to date. Connecting again…</Problem>}
      {problem && <Problem onRetry={retry}>{problem.message}</Problem>}
      <Log conversation={conversation} label={label} working={agent?.status === 'working'} />
      <Composer key={id} agentId={id} agent={agent} steerable={details.steerable} />
    </>
  );
}

/** Nothing of the conversation has arrived. */
function NotYet({ conversation }: { conversation: Conversation | null }) {
  const { live } = useServices();
  switch (conversation?.phase) {
    case 'waiting':
      return (
        <Empty title="Too many conversations are open">
          <span>This one opens as soon as another is closed.</span>
        </Empty>
      );
    case 'refused':
      return (
        <Empty title="This conversation can't be opened">
          <span>{conversation.problem?.message}</span>
          <Button onClick={() => live.open(conversation.agent)}>Try again</Button>
        </Empty>
      );
    default:
      return <p className={styles.loading}>Opening the conversation…</p>;
  }
}
