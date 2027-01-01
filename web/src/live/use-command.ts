import type { Api } from '@/api/client';
import type { Command } from '@/api/commands';
import type { CommandReply } from '@/api/schema';
import { ApiError, refused, unconfirmed } from '@shared/api/errors';
import { useMutation } from '@tanstack/react-query';
import { useCallback } from 'react';
import type { Attempt } from './attempts';
import { useServices } from './services';

const REPEATS = 3;

/**
 * Hive does what was asked last, unless it already knows this ID as something that was
 * sent before. Then that has happened, and repeating it brings the answer.
 */
async function send(api: Api, { id, command, earlier }: Attempt): Promise<CommandReply> {
  const [before, ...rest] = earlier;
  try {
    return await api.command(id, command);
  } catch (cause) {
    const known = cause instanceof ApiError && cause.code === 'request_conflict';
    if (!known || !before) throw cause;
    return send(api, { id, command: before, earlier: rest });
  }
}

/** Carry out a command, and repeat it while its answer gets lost. */
export function useDelivery() {
  const { api, attempts } = useServices();
  return useMutation({
    mutationFn: (attempt: Attempt) => send(api, attempt),
    retry: (count, cause) => unconfirmed(cause) && count < REPEATS,
    onSuccess: (_, { id }) => attempts.settle(id),
    // Only a refusal says that it has not happened, also not when it was sent before.
    onError: (cause, { id }) => {
      if (refused(cause)) attempts.settle(id);
    },
  });
}

export interface CommandState {
  /**
   * `onDone` runs once it has happened, unless the component that asked for it is
   * gone by then: the person went on to something else.
   */
  run: (command: Command, onDone?: (reply: CommandReply) => void) => void;
  running: boolean;
  error: Error | null;
  /** Forget a shown error. */
  reset: () => void;
}

/** One action at a time. */
export function useCommand(): CommandState {
  const { attempts } = useServices();
  const { mutate, isPending, error, reset } = useDelivery();
  const run = useCallback<CommandState['run']>(
    (command, onDone) => {
      if (isPending) return;
      mutate(attempts.start(command), { onSuccess: (reply) => onDone?.(reply) });
    },
    [attempts, isPending, mutate],
  );
  return { run, running: isPending, error, reset };
}
