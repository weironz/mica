// Every browser script of the release gate, in order. CI's container job and
// `just ci web` both run this file, so neither can check less than the other.
//   node e2e/suite.mjs --base URL --email E --password P [--registry DIR] [--only NAME]
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { launchBrowser } from './browser.mjs';

const { values: o } = parseArgs({ options: {
  base: { type: 'string' }, email: { type: 'string' }, password: { type: 'string' },
  registry: { type: 'string' }, only: { type: 'string' },
} });
assert(o.base && o.email && o.password, 'Set --base, --email and --password');
const here = dirname(fileURLToPath(import.meta.url));
const account = ['--email', o.email, '--password', o.password];

const scripts = [
  ['cdp_eval_test'],
  ['web_e2e', '--base', o.base, ...account, '--register'],
  ['bad_timing'],
  ['bad_timing_encrypted'],
  ['upload_length_e2e', '--api', o.base, '--site', o.base, ...account],
  ['extension_registry', ...(o.registry ? [o.registry] : [])],
  ['extension_themes'],
  ['extension_templates'],
  ['extension_timeline'],
].filter(([name]) => !o.only || o.only.split(',').includes(name));
assert(scripts.length, `no script named ${o.only}`);

// Browsers differ in what they report: 131 flagged a policy violation that 140 let pass.
const pinned = JSON.parse(readFileSync(join(here, 'node_modules/playwright-core/browsers.json')))
  .browsers.find(b => b.name === 'chromium').browserVersion;
const browser = await launchBrowser();
const version = browser.version();
await browser.close();
if (version !== pinned) {
  const text = `the browser is ${version}, CI runs ${pinned}. Install it with: cd e2e && npx playwright install chromium`
    + ' (mirror: PLAYWRIGHT_DOWNLOAD_HOST=https://cdn.npmmirror.com/binaries/playwright)';
  if (process.env.MICA_E2E_ANY_BROWSER !== '1') {
    console.error(`REFUSED: ${text}\nMICA_E2E_ANY_BROWSER=1 runs it anyway; that does not replace the gate.`);
    process.exit(1);
  }
  console.warn(`WARNING: ${text}`);
}

for (const [name, ...args] of scripts) {
  const started = Date.now();
  const { status } = spawnSync(process.execPath, [join(here, `${name}.mjs`), ...args], {
    stdio: 'inherit',
    env: { ...process.env, MICA_E2E_BASE: o.base, MICA_E2E_EMAIL: o.email, MICA_E2E_PASSWORD: o.password },
  });
  if (status !== 0) {
    console.error(`FAIL: e2e/${name}.mjs`);
    process.exit(1);
  }
  console.log(`-- ${name}: ${Math.round((Date.now() - started) / 1000)}s`);
}
console.log(`PASS: ${scripts.length} browser scripts on Chromium ${version}`);
