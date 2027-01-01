import type { Page } from '@comb/api/schema';
import { useCommand } from '@comb/live/use-command';
import { describe, outdated } from '@shared/api/errors';
import { ActionDialog } from '@shared/ui/Dialog';
import { Menu } from '@shared/ui/Menu';
import { useState } from 'react';
import { sameWords } from './same-words';

interface Props {
  page: Page;
  /** More actions, before the one that removes the page. */
  items?: { label: string; onPick: () => void }[];
  onRemoved: (outcome: string) => void;
}

export function PageMenu({ page, items = [], onRemoved }: Props) {
  const [removing, setRemoving] = useState(false);
  return (
    <>
      <Menu
        label="More"
        items={[...items, { label: 'Remove…', onPick: () => setRemoving(true) }]}
      />
      {removing && <Removal page={page} onClose={() => setRemoving(false)} onRemoved={onRemoved} />}
    </>
  );
}

const CHANGED = 'This changed while you were reading. Look at it again before you remove it.';
const SAVED = 'This page was saved again meanwhile, but its text is the same. Try again.';

function Removal({ page, onClose, onRemoved }: Props & { onClose: () => void }) {
  // What it was about stays what it is about, whatever the page says by now.
  const [read] = useState(page);
  const { slug, title } = read;
  const { run, running, error } = useCommand();
  const changed = !sameWords(read, page) && !running;
  const problem = outdated(error) ? SAVED : error && describe(error);
  const remove = () =>
    run({ op: 'remove', slug, hash: page.hash }, () => {
      onClose();
      onRemoved(`Removed: ${title}`);
    });
  return (
    <ActionDialog
      title="Remove this page?"
      action="Remove"
      dangerous
      disabled={running || changed}
      onAction={remove}
      onClose={onClose}
      problem={changed ? CHANGED : problem}
    >
      <p>“{title}” goes away together with its evidence. Comb can’t bring it back.</p>
    </ActionDialog>
  );
}
