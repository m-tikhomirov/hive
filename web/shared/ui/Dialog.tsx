import { classes } from '@shared/lib/words';
import { useLayoutEffect, useRef, type MouseEvent, type ReactNode, type Ref } from 'react';
import { Button } from './Button';
import styles from './Dialog.module.css';
import { Problem } from './Page';

interface Props {
  label: string;
  onClose: () => void;
  /** Near the top, for a list that changes height. */
  high?: boolean;
  children: ReactNode;
}

/** A modal that exists while it is open. */
export function Dialog({ label, onClose, high = false, children }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  // Before the element goes away, so that focus returns to where it was.
  useLayoutEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  // Only the backdrop is outside the dialog's content. Selecting text may end there.
  const pressedOutside = useRef(false);
  const onClick = (event: MouseEvent) => {
    if (pressedOutside.current && event.target === dialog.current) onClose();
  };
  return (
    <dialog
      ref={dialog}
      aria-label={label}
      className={classes(styles.dialog, high && styles.high)}
      onPointerDown={(event) => {
        pressedOutside.current = event.target === dialog.current;
      }}
      onClick={onClick}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
    >
      <div>{children}</div>
    </dialog>
  );
}

interface ActionProps {
  title: string;
  /** What the main button says. */
  action: string;
  disabled: boolean;
  /** Whether nobody can take it back. Then the keyboard starts at the way out. */
  dangerous?: boolean;
  onAction: () => void;
  onClose: () => void;
  /** Why the last try failed. */
  problem?: string | null;
  ref?: Ref<HTMLFormElement>;
  children: ReactNode;
}

/** A modal with a title, and one action to take or leave. */
export function ActionDialog(props: ActionProps) {
  const { title, action, disabled, dangerous, onAction, onClose, problem, ref, children } = props;
  const wayOut = useRef<HTMLButtonElement>(null);
  // After the dialog has opened, which moves the focus to its first button.
  useLayoutEffect(() => {
    if (dangerous) wayOut.current?.focus();
  }, [dangerous]);
  return (
    <Dialog label={title} onClose={onClose}>
      <form
        ref={ref}
        className={styles.action}
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          onAction();
        }}
      >
        <h2>{title}</h2>
        {children}
        {problem && <Problem>{problem}</Problem>}
        <div className={styles.buttons}>
          <Button primary type="submit" disabled={disabled}>
            {action}
          </Button>
          <Button ref={wayOut} onClick={onClose}>
            Cancel
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
