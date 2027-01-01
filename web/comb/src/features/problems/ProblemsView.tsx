import type { Problems } from '@comb/api/schema';
import { useDirectory } from '@comb/live/directory';
import { KNOWLEDGE } from '@comb/live/knowledge';
import { useServices } from '@comb/live/services';
import { Cell } from '@comb/ui/Cell';
import { PageLink } from '@comb/ui/Prose';
import { describe } from '@shared/api/errors';
import { Button } from '@shared/ui/Button';
import { Empty, Page, Problem } from '@shared/ui/Page';
import { useQuery } from '@tanstack/react-query';
import { grouped, isComplete, isSound, summaryOf, type Finding, type Group } from './kinds';
import styles from './ProblemsView.module.css';

export function ProblemsView() {
  const { api } = useServices();
  const { data, error, isFetching, refetch } = useQuery({
    queryKey: [KNOWLEDGE, 'problems'],
    queryFn: api.problems,
  });
  const waiting = error ? 'This check did not work.' : 'Checking every page';
  return (
    <Page title="Problems" summary={data && !error ? summaryOf(data) : waiting}>
      <div className={styles.body}>
        <Button className={styles.again} disabled={isFetching} onClick={() => void refetch()}>
          {isFetching ? 'Checking…' : 'Check again'}
        </Button>
        {error && <Problem onRetry={() => void refetch()}>{describe(error)}</Problem>}
        {data && <Report problems={data} />}
        {data && !error && isSound(data) && (
          <Empty title="All sound">
            <Cell capped size={54} />
          </Empty>
        )}
      </div>
    </Page>
  );
}

function Report({ problems }: { problems: Problems }) {
  return (
    <>
      {problems.embedding_worker_error !== null && (
        <Problem>
          Searching by meaning has stopped, because the embedding model does not answer. Words still
          find pages.
        </Problem>
      )}
      {grouped(problems).map((group) => (
        <Findings key={group.kind} group={group} />
      ))}
      {!isComplete(problems) && <p>There are more problems than Comb lists at once.</p>}
    </>
  );
}

function Findings({ group }: { group: Group }) {
  const { title, advice, detail, findings } = group;
  return (
    <section className={styles.group} aria-label={title}>
      <h2>
        {title} <span>{findings.length}</span>
      </h2>
      <p>{advice}</p>
      <ul>
        {findings.map((finding, at) => (
          <li key={at}>
            <Name slug={finding.slug} />
            {detail === 'page' && (
              <span>
                {' '}
                links to <code>{finding.detail}</code>
              </span>
            )}
            {detail === 'text' && <Quote finding={finding} />}
          </li>
        ))}
      </ul>
    </section>
  );
}

/** Not everything with a problem is a page: Comb's own files have a name here too. */
function Name({ slug }: { slug: string }) {
  return useDirectory().has(slug) ? <PageLink slug={slug} /> : <code>{slug}</code>;
}

/** What it is about, without the notation that is of no help here. */
function Quote({ finding: { detail } }: { finding: Finding }) {
  const words = detail
    .replace(/\[\[(?:[^\]|]*\|)?([^\]]*)\]\]/g, '$1')
    .replace(/[*`]/g, '')
    .replace(/\s*\|[\s|-]*/g, ' · ')
    .replace(/^[\s·]+|[\s·]+$/g, '');
  return <q>{words}</q>;
}
