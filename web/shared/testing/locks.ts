/** `navigator.locks` in memory; tests hold locks in it as other pages would. */
type Hold = () => Promise<unknown> | undefined;

export class MemoryLocks {
  readonly #queues = new Map<string, Hold[]>();

  readonly request = async (
    name: string,
    { signal }: { signal: AbortSignal },
    hold: Hold,
  ): Promise<void> => {
    const queue = this.#queues.get(name) ?? [];
    this.#queues.set(name, queue);
    await new Promise<void>((resolve, reject) => {
      const run = async () => {
        await hold();
        queue.shift();
        void queue[0]?.();
        resolve();
      };
      signal.addEventListener('abort', () => {
        const place = queue.indexOf(run);
        // The first one has the lock already.
        if (place <= 0) return;
        queue.splice(place, 1);
        reject(new DOMException('Not wanted any more', 'AbortError'));
      });
      queue.push(run);
      if (queue.length === 1) queueMicrotask(() => void run());
    });
  };

  /** Take a lock as another page, until the returned function is called. */
  hold(name: string): () => void {
    const { promise, resolve } = Promise.withResolvers<undefined>();
    void this.request(name, new AbortController(), () => promise);
    return () => resolve(undefined);
  }
}

/** The locks that the app under test sees. */
export const sharedLocks = (): MemoryLocks => navigator.locks as unknown as MemoryLocks;
