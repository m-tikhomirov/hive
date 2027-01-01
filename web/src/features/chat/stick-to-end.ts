import { useLayoutEffect, useRef, type RefObject } from 'react';

/** Closer than this to the end counts as reading the newest message. */
const NEAR = 90;

/**
 * Keep the newest entry in view while the person is reading the end, and keep
 * their place when earlier entries appear above it.
 */
export function useStickToEnd(first: string | undefined): RefObject<HTMLDivElement | null> {
  const ref = useRef<HTMLDivElement>(null);
  const before = useRef({ first, height: 0, atEnd: true });

  useLayoutEffect(() => {
    const log = ref.current;
    if (!log) return;
    const remember = () => {
      const left = log.scrollHeight - log.scrollTop - log.clientHeight;
      before.current = { ...before.current, atEnd: left < NEAR };
    };
    log.addEventListener('scroll', remember, { passive: true });
    return () => log.removeEventListener('scroll', remember);
  }, []);

  // After every render: streamed text grows without any new entry.
  useLayoutEffect(() => {
    const log = ref.current;
    if (!log) return;
    const { atEnd, height, first: previousFirst } = before.current;
    if (atEnd) log.scrollTop = log.scrollHeight;
    else if (previousFirst !== first) log.scrollTop += log.scrollHeight - height;
    before.current = { first, height: log.scrollHeight, atEnd };
  });
  return ref;
}
