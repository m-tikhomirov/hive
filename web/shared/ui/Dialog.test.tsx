import { Dialog } from '@shared/ui/Dialog';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

describe('a dialog', () => {
  const open = () => {
    const onClose = vi.fn();
    render(
      <Dialog label="Rename" onClose={onClose}>
        <input aria-label="Name" />
      </Dialog>,
    );
    return { onClose, dialog: screen.getByRole('dialog'), name: screen.getByLabelText('Name') };
  };

  it('closes with a click beside it', () => {
    const { onClose, dialog } = open();
    fireEvent.pointerDown(dialog);
    fireEvent.click(dialog);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('stays when a selection that began inside ends beside it', () => {
    const { onClose, dialog, name } = open();
    fireEvent.pointerDown(name);
    fireEvent.click(dialog);
    expect(onClose).not.toHaveBeenCalled();
  });
});
