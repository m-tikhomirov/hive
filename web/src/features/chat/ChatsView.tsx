import { useWorkspace } from '@/live/hooks';
import { Empty, Page } from '@shared/ui/Page';
import { Roster } from '@/ui/Roster';
import { ChatPane } from './ChatPane';
import styles from './ChatsView.module.css';

export function ChatsView({ agent }: { agent: string | null }) {
  const { agents, known } = useWorkspace();
  if (agent !== null) return <ChatPane agentId={agent} wide />;
  return (
    <Page title="Chats" summary="Read along with an agent, or tell it something.">
      {known && agents.length === 0 && (
        <Empty title="No agents yet">
          <span>Start one from the hive.</span>
        </Empty>
      )}
      <div className={styles.list}>
        <Roster view="chats" />
      </div>
    </Page>
  );
}
