import type { Command } from '@comb/api/commands';
import { unconfirmed } from '@shared/api/errors';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useCallback } from 'react';
import { KNOWLEDGE } from './knowledge';
import { useServices } from './services';

const REPEATS = 3;

export interface CommandState {
  /**
   * `onDone` runs once it has happened and the page shows what came of it, unless the
   * component that asked for it is gone by then: the person went on to something else.
   */
  run: (command: Command, onDone?: () => void) => void;
  running: boolean;
  error: Error | null;
  /** Forget a shown error. */
  reset: () => void;
}

/** Run one action at a time, and repeat it while its answer gets lost. */
export function useCommand(): CommandState {
  const { api, newId } = useServices();
  const queries = useQueryClient();
  const { mutate, isPending, error, reset } = useMutation({
    mutationFn: ({ id, command }: { id: string; command: Command }) => api.command(id, command),
    retry: (count, cause) => unconfirmed(cause) && count < REPEATS,
    // The usual failure is that somebody else was faster, so what the page says is old.
    // Otherwise that needs no refresh: once it changes, it has a new hash.
    onSettled: (_, failure) =>
      queries.invalidateQueries({
        predicate: ({ queryKey: [root, part] }) =>
          root === KNOWLEDGE && (failure !== null || part !== 'page'),
      }),
  });
  const run = useCallback<CommandState['run']>(
    (command, onDone) => {
      if (!isPending) mutate({ id: newId(), command }, { onSuccess: () => onDone?.() });
    },
    [isPending, mutate, newId],
  );
  return { run, running: isPending, error, reset };
}
