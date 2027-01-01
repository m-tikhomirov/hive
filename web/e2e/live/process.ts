/** The real programs behind a live test. */
import { spawn, type ChildProcess } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const START_LIMIT = 60_000;

/** Run a script of this folder while `during` runs; it prints JSON when it is ready. */
export async function launched(script: string, during: (ready: unknown) => Promise<void>) {
  const launcher = run('python3', [fileURLToPath(new URL(script, import.meta.url))]);
  await during(JSON.parse(await line(launcher, /^\{/)));
  launcher.stdin?.end();
  await ended(launcher);
}

/** Serve a page with `command` while `during` runs with the link it printed. */
export async function linked(
  [program = '', ...args]: string[],
  during: (link: string) => Promise<void>,
  cwd?: string,
) {
  const web = run(program, [...args, 'web', '--port', '0', '--no-open'], cwd);
  await during(/http:\S+/.exec(await line(web, /http:/))?.[0] ?? '');
  web.kill('SIGTERM');
  await ended(web);
}

function run(command: string, args: string[], cwd?: string): ChildProcess {
  return spawn(command, args, { cwd, stdio: ['pipe', 'pipe', 'inherit'] });
}

/** The first matching line that a process prints. */
async function line(child: ChildProcess, pattern: RegExp): Promise<string> {
  const { stdout } = child;
  if (!stdout) throw new Error('The process has no output to read');
  const timer = setTimeout(() => child.kill(), START_LIMIT);
  try {
    for await (const text of createInterface({ input: stdout }))
      if (pattern.test(text)) return text;
  } finally {
    clearTimeout(timer);
    stdout.resume();
  }
  throw new Error(`${child.spawnfile} ended before it was ready`);
}

async function ended(child: ChildProcess) {
  if (child.exitCode === null && child.signalCode === null) await once(child, 'exit');
  if (child.exitCode !== 0) throw new Error(`${child.spawnfile} did not end well`);
}
