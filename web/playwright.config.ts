import { defineConfig, devices } from '@playwright/test';

/**
 * Two projects: `mock` runs the built page against a Hive in memory, and
 * `live` against `hivectl web` with a real daemon and a deterministic agent
 * provider. Both need `npm run build` first, and `live` a release build of Hive.
 */
export default defineConfig({
  outputDir: 'test-results',
  forbidOnly: Boolean(process.env.CI),
  reporter: 'list',
  use: {
    ...devices['Desktop Chrome'],
    viewport: { width: 1280, height: 820 },
    trace: 'retain-on-failure',
  },
  projects: [
    { name: 'mock', testDir: 'e2e/mock', fullyParallel: true },
    { name: 'live', testDir: 'e2e/live', workers: 1, timeout: 60_000 },
  ],
});
