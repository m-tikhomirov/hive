import { describe } from '@shared/api/errors';
import { useWorkspace } from '@/live/hooks';
import { useServices } from '@/live/services';
import { needingYou, type Agent } from '@/live/workspace';
import { onMachine } from '@/lib/machines';
import { spaced } from '@shared/lib/words';
import { useLink } from '@/ui/link';
import { Avatar, StatusMark } from '@/ui/Mark';
import { Empty, Page, Problem } from '@shared/ui/Page';
import { Question } from '@/ui/question/Question';
import { useQuery } from '@tanstack/react-query';
import styles from './AttentionView.module.css';

export function AttentionView() {
  const { agents, known } = useWorkspace();
  const waiting = needingYou(agents);
  const summary =
    waiting.length > 0
      ? 'These agents have stopped. Everyone else keeps going.'
      : 'Nobody is waiting for you.';
  return (
    <Page title="Needs you" summary={known ? summary : 'Looking for questions.'}>
      {known && waiting.length === 0 && (
        <Empty title="All answered">
          <span>Questions and permission requests show up here.</span>
          <StatusMark status="done" size={54} />
        </Empty>
      )}
      <div className={styles.list}>
        {waiting.map((agent) => (
          <Waiting key={agent.approvalId} agent={agent} />
        ))}
      </div>
    </Page>
  );
}

function Waiting({ agent }: { agent: Agent }) {
  const { api } = useServices();
  const link = useLink();
  const approvalId = agent.approvalId ?? '';
  const { data, error, refetch } = useQuery({
    queryKey: ['approval', approvalId],
    queryFn: () => api.approval(approvalId),
    // A question never changes; it only closes, which the workspace shows.
    staleTime: Infinity,
  });
  return (
    <article className={styles.item} aria-label={`${agent.label} is asking`}>
      <p className={styles.by}>
        <Avatar agent={agent} />
        <a {...link({ view: 'chats', agent: agent.id })}>{agent.label}</a>
        <span>
          {[agent.role && spaced(agent.role), onMachine(agent.machine)].filter(Boolean).join(' ')}
        </span>
      </p>
      {data && <Question approval={data} />}
      {error && <Problem onRetry={() => void refetch()}>{describe(error)}</Problem>}
      {!data && !error && <p>Loading the question…</p>}
    </article>
  );
}
