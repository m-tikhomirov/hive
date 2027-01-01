import { classes } from '@shared/lib/words';
import type { ButtonHTMLAttributes, Ref } from 'react';
import styles from './Button.module.css';

type Props = ButtonHTMLAttributes<HTMLButtonElement> & {
  primary?: boolean;
  ref?: Ref<HTMLButtonElement>;
};

export function Button({ primary = false, className, ...props }: Props) {
  const look = classes(styles.button, primary && styles.primary, className);
  return <button type="button" className={look} {...props} />;
}

type IconProps = ButtonHTMLAttributes<HTMLButtonElement> & { label: string };

export function IconButton({ label, className, ...props }: IconProps) {
  const look = classes(styles.icon, className);
  return <button type="button" className={look} aria-label={label} title={label} {...props} />;
}
