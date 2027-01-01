import { NetworkError } from '@shared/api/errors';

/** The complete lines of a streamed body; a blank one is a sign of life. */
export async function* lines(body: ReadableStream<Uint8Array>): AsyncGenerator<string> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let rest = '';
  try {
    for (;;) {
      const { done, value } = await reader.read().catch((cause: unknown) => {
        throw new NetworkError('The stream broke', { cause });
      });
      if (done) return;
      rest += decoder.decode(value, { stream: true });
      const complete = rest.split('\n');
      rest = complete.pop() ?? '';
      yield* complete;
    }
  } finally {
    // The consumer left or the stream broke; either way nothing more is read.
    reader.cancel().catch(() => undefined);
  }
}
