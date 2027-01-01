import { MockComb } from '@comb/testing/mock-comb';
import { MockServer } from '@comb/testing/mock-server';
import { test as base, expect } from '@playwright/test';
import { served, type Open } from '../browser';

interface Fixtures {
  comb: MockComb;
  server: MockServer;
  open: Open;
}

export const test = base.extend<Fixtures>({
  comb: async ({}, provide) => provide(new MockComb()),
  server: async ({ comb }, provide) => provide(new MockServer(comb)),
  open: async ({ page, server }, provide) => served(page, server, 'comb/bundle', provide),
});
export { expect };
