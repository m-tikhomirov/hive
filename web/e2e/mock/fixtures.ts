import { MockHive } from '@/testing/mock-hive';
import { MockServer } from '@/testing/mock-server';
import { test as base, expect } from '@playwright/test';
import { served, type Open } from './browser';

interface Fixtures {
  hive: MockHive;
  server: MockServer;
  open: Open;
}

export const test = base.extend<Fixtures>({
  hive: async ({}, provide) => provide(new MockHive()),
  server: async ({ hive }, provide) => provide(new MockServer(hive)),
  open: async ({ page, server }, provide) => served(page, server, 'bundle', provide),
});
export { expect };
