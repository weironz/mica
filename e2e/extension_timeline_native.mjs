import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { copyFile, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout } from 'node:timers/promises';

export async function windowsClient(executable, account, page) {
  const profile = await mkdtemp(join(tmpdir(), 'mica-timeline-sync-'));
  const localExecutable = join(profile, 'timeline-client.exe');
  try {
    await copyFile(resolve(executable), localExecutable);
  } catch (error) {
    await rm(profile, { recursive: true, force: true });
    throw error;
  }
  const child = spawn(
    localExecutable,
    [
      'extension_renderers::tests::live_timeline_receives_web_edit_and_uninstalls',
      '--exact',
      '--ignored',
      '--nocapture',
    ],
    {
      windowsHide: true,
      env: {
        ...process.env,
        MICA_DATA_DIR: profile,
        MICA_TIMELINE_ACCOUNT: resolve(account),
        MICA_TIMELINE_PAGE: page,
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    }
  );
  let output = '';
  child.stdout.on('data', (chunk) => (output += chunk));
  child.stderr.on('data', (chunk) => (output += chunk));
  const done = new Promise((resolve) => {
    child.on('error', (e) => resolve({ error: e.message }));
    child.on('close', (code) => resolve({ code }));
  });
  const check = async () => {
    const result = await done;
    if (result.code !== 0 || !output.includes('1 passed')) {
      throw Error(
        'Windows timeline client failed. ' + (result.error ?? output)
      );
    }
  };
  return {
    async waitForPreview() {
      const until = Date.now() + 90000;
      while (!existsSync(join(profile, 'windows-ready'))) {
        if (child.exitCode !== null) {
          await check();
          throw Error('Windows did not open the preview');
        }
        if (Date.now() >= until)
          throw Error('Timed out waiting for Windows timeline preview');
        await setTimeout(100);
      }
    },
    waitForUpdate: check,
    async close() {
      if (child.exitCode === null) child.kill();
      await done;
      await rm(profile, { recursive: true, force: true });
    },
  };
}
