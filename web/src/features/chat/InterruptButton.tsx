import { useCommand } from '@/live/use-command';
import { IconButton } from '@shared/ui/Button';
import { Icon } from '@shared/ui/Icon';
import { ErrorLine } from '@shared/ui/Page';
import styles from './ChatPane.module.css';

export function InterruptButton({ agentId }: { agentId: string }) {
  const { run, running, error } = useCommand();
  return (
    <>
      <IconButton
        label="Interrupt this turn"
        disabled={running}
        onClick={() => run({ op: 'interrupt', target: agentId })}
      >
        <Icon name="stop" />
      </IconButton>
      {error && (
        <div className={styles.failure}>
          <ErrorLine error={error} />
        </div>
      )}
    </>
  );
}
