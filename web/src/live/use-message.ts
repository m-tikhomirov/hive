import type { DeliveryMode } from '@/api/commands';
import { useSyncExternalStore } from 'react';
import type { Outgoing } from './outbox';
import { useServices } from './services';
import { useDelivery } from './use-command';

export interface Message extends Outgoing {
  write: (text: string) => void;
  send: (mode: DeliveryMode) => void;
}

/** The message to one agent, which is the same in every view. */
export function useMessage(agent: string): Message {
  const { attempts, outbox } = useServices();
  const { mutateAsync } = useDelivery();
  const message = useSyncExternalStore(outbox.subscribe, () => outbox.get(agent));

  const write = (text: string) => {
    outbox.change(agent, { text, error: null });
    // Starting over is not trying the same message again.
    if (text.trim() === '') attempts.abandon(agent);
  };
  const send = async (mode: DeliveryMode) => {
    const { text, sending } = outbox.get(agent);
    if (sending || text.trim() === '') return;
    outbox.change(agent, { sending: true, error: null });
    const command = { op: 'send', target: agent, body: text.trim(), mode } as const;
    try {
      await mutateAsync(attempts.start(command));
      // Anything typed while it was being sent stays.
      const rest = outbox.get(agent).text === text ? '' : outbox.get(agent).text;
      outbox.change(agent, { text: rest, sending: false });
    } catch (cause) {
      outbox.change(agent, { sending: false, error: cause as Error });
    }
  };
  return { ...message, write, send: (mode) => void send(mode) };
}
