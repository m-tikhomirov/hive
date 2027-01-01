import '@testing-library/jest-dom/vitest';
import { cleanup } from '@testing-library/react';
import { afterEach, beforeEach, vi } from 'vitest';
import { MemoryLocks } from './locks';
import { darkSystem } from './system';

/** What jsdom leaves out and the page needs. */
HTMLDialogElement.prototype.showModal = function showModal() {
  this.open = true;
  this.querySelector<HTMLElement>('[autofocus], input, textarea, button')?.focus();
};
HTMLDialogElement.prototype.close = function close() {
  this.open = false;
};
Element.prototype.scrollIntoView = () => undefined;
vi.stubGlobal(
  'ResizeObserver',
  class {
    observe = vi.fn();
    disconnect = vi.fn();
  },
);
vi.stubGlobal('matchMedia', () => darkSystem);
/** No other page is open, unless a test holds its locks. */
beforeEach(() => {
  Object.defineProperty(navigator, 'locks', { value: new MemoryLocks(), configurable: true });
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete document.documentElement.dataset.theme;
  darkSystem.matches = false;
});
