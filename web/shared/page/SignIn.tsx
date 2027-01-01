import { describe, signedOut } from '@shared/api/errors';
import { Button } from '@shared/ui/Button';
import { TextField } from '@shared/ui/Field';
import { useMutation } from '@tanstack/react-query';
import { useLayoutEffect, useState } from 'react';
import type { Access, Reason } from './access';
import { Brand } from './Brand';
import { usePage } from './services';
import { keyIn, type SignIn as Exchange } from './session';
import styles from './SignIn.module.css';

const REASONS: Record<Reason, (name: string) => string> = {
  new: (name) => `This page needs the link that ${name} printed in your terminal.`,
  ended: (name) => `${name} was started again, so this page needs its new link.`,
  'link-expired': (name) =>
    `That link no longer works. Use the one ${name} printed in your terminal.`,
};

const WRONG = 'This link does not work here.';

interface Props extends Pick<Access<unknown>, 'start' | 'renew'> {
  reason: Reason;
  signIn: Exchange;
}

export function SignIn({ reason, signIn: exchange, start, renew }: Props) {
  const { product } = usePage();
  // What another page of this browser was given works here too.
  useLayoutEffect(() => {
    renew();
    window.addEventListener('storage', renew);
    return () => window.removeEventListener('storage', renew);
  }, [renew]);
  const [link, setLink] = useState('');
  const signIn = useMutation({ mutationFn: exchange, onSuccess: start });
  const [refused, setRefused] = useState(false);
  const submit = () => {
    const key = keyIn(link, window.location.port);
    setRefused(key === null);
    if (key === null) signIn.reset();
    else signIn.mutate(key);
  };
  const failed = signIn.error && !signedOut(signIn.error) ? describe(signIn.error) : WRONG;
  return (
    <main className={styles.page}>
      <form
        className={styles.card}
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        <Brand />
        <h1>{product.welcome}</h1>
        <p>{REASONS[reason](product.name)}</p>
        <p>
          To get one, run <code>{product.command}</code>.
        </p>
        <TextField
          label="Link"
          autoComplete="off"
          spellCheck={false}
          placeholder={product.link}
          value={link}
          error={refused || signIn.error ? failed : undefined}
          onChange={(event) => setLink(event.target.value)}
        />
        <Button primary type="submit" disabled={signIn.isPending || link.trim() === ''}>
          Open
        </Button>
      </form>
    </main>
  );
}
