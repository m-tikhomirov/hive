/** One drawing style for every icon: an 18-unit grid and a rounded stroke. */
import styles from './Icon.module.css';

const PATHS = {
  hive: 'M9 1.8 12.6 3.9V8L9 10.1 5.4 8V3.9ZM5.4 8 9 10.1V14.2L5.4 16.3 1.8 14.2V10.1ZM12.6 8l3.6 2.1v4.1l-3.6 2.1L9 14.2V10.1Z',
  chats: 'M3 4h12v8.5H8.5L5 15.5v-3H3z',
  'needs-you':
    'M2.5 10.5 4.7 4h8.6l2.2 6.5V14h-13zM2.5 10.5h3.8c.3 1.4 1.3 2.2 2.7 2.2s2.4-.8 2.7-2.2h3.8',
  machines:
    'M3.7 3.5h10.6a1.2 1.2 0 0 1 1.2 1.2v2.1a1.2 1.2 0 0 1-1.2 1.2H3.7a1.2 1.2 0 0 1-1.2-1.2V4.7a1.2 1.2 0 0 1 1.2-1.2ZM3.7 10h10.6a1.2 1.2 0 0 1 1.2 1.2v2.1a1.2 1.2 0 0 1-1.2 1.2H3.7a1.2 1.2 0 0 1-1.2-1.2V11.2A1.2 1.2 0 0 1 3.7 10ZM5.5 5.8h.01M5.5 12.3h.01',
  logins: 'M9.2 9a3.2 3.2 0 1 1-6.4 0 3.2 3.2 0 0 1 6.4 0ZM9.2 9h6.3v2.8M12.8 9v2',
  comb: 'M9 1.8 15.2 5.4V12.6L9 16.2 2.8 12.6V5.4ZM9 6.2 11.5 7.6V10.4L9 11.8 6.5 10.4V7.6ZM9 1.8V6.2M15.2 12.6 11.5 10.4M2.8 12.6 6.5 10.4',
  review: 'M4 2.8h10v12.4H4ZM6.6 9.2l1.8 1.8 3.2-3.8',
  pages: 'M5.2 2.8h8.6v10H5.2ZM5.2 2.8 3.4 4.6v10.6H12l1.8-2.4M7.8 6h3.6M7.8 8.8h3.6',
  problems: 'M9 2.8 16 14.8H2ZM9 7.2v3.4M9 12.6h.01',
  search: 'M12.3 7.8a4.5 4.5 0 1 1-9 0 4.5 4.5 0 0 1 9 0ZM11.2 11.2l3.8 3.8',
  back: 'M10.8 4.2 6 9l4.8 4.8',
  outside: 'M7.4 4H4v10h10v-3.4M10.2 3.8h4v4M14 4 8.4 9.6',
  add: 'M9 4v10M4 9h10',
  close: 'm4.5 4.5 9 9M13.5 4.5l-9 9',
  expand: 'M10.5 3.5h4v4M14.5 3.5 10 8M7.5 14.5h-4v-4M3.5 14.5 8 10',
  check: 'M4.5 9.5 7.7 12.7 13.5 6',
  more: 'M4 9h.01M9 9h.01M14 9h.01',
  stop: 'M5.5 5.5h7v7h-7z',
  theme: 'M9 2.4a6.6 6.6 0 1 0 0 13.2 6.6 6.6 0 0 0 0-13.2ZM9 2.4v13.2',
} as const;
export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return (
    <svg className={styles.icon} viewBox="0 0 18 18" width={size} height={size} aria-hidden>
      <path d={PATHS[name]} />
    </svg>
  );
}
