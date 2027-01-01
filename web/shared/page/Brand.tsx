import styles from './Brand.module.css';
import { usePage } from './services';

export function Brand() {
  const { name, logo } = usePage().product;
  return (
    <div className={styles.brand}>
      <svg viewBox={logo.viewBox} width="37" height="37" aria-hidden>
        {logo.strokes.map(({ path, width }) => (
          <path key={path} d={path} strokeWidth={width} />
        ))}
      </svg>
      {name.toLowerCase()}
    </div>
  );
}
