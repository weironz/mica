// Run from the repository root. Optionally pass prebuilt wasm-bindgen bindings.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { dirname, join } from 'node:path';
import { chromium } from '@playwright/test';
import { launchBrowser } from './browser.mjs';

function buildBindings() {
  const output = execFileSync('cargo', ['build', '--locked', '-p', 'mica-client', '--target',
    'wasm32-unknown-unknown', '--example', 'extension_registry_browser', '--message-format=json-render-diagnostics'],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 16 * 1024 * 1024 });
  const artifact = output.trim().split(/\r?\n/).map(line => JSON.parse(line))
    .find(m => m.reason === 'compiler-artifact' && m.target.name === 'extension_registry_browser');
  const wasm = artifact?.filenames.find(path => path.endsWith('.wasm'));
  if (!wasm) throw new Error('Cargo did not produce extension_registry_browser.wasm');
  const directory = join(dirname(wasm), 'extension_registry_browser_bindings');
  execFileSync('wasm-bindgen', ['--target', 'web', '--out-name', 'registry', '--out-dir', directory, wasm],
    { stdio: 'inherit' });
  return directory;
}
const directory = process.argv[2] || buildBindings();
const assets = new Map([
  ['/registry.js', ['text/javascript', await readFile(join(directory, 'registry.js'))]],
  ['/registry_bg.wasm', ['application/wasm', await readFile(join(directory, 'registry_bg.wasm'))]],
  ['/', ['text/html', '<!doctype html><title>Extension registry test</title>']],
]);
const server = createServer((req, res) => {
  const asset = assets.get(req.url);
  if (!asset) { res.writeHead(404).end(); return; }
  res.writeHead(200, { 'Content-Type': asset[0] }).end(asset[1]);
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
const origin = `http://127.0.0.1:${server.address().port}`;
let browser;
try {
  browser = process.env.MICA_TEST_BROWSER_CHANNEL
    ? await chromium.launch({ channel: process.env.MICA_TEST_BROWSER_CHANNEL })
    : await launchBrowser();
  const context = await browser.newContext();
  const first = await context.newPage();
  const second = await context.newPage();
  const load = async page => {
    await page.goto(origin);
    await page.evaluate(async () => {
      const mod = await import('/registry.js');
      await mod.default();
      window.registry = mod;
    });
  };
  await Promise.all([load(first), load(second)]);
  const base = await readFile(new URL('../contracts/plugins/v1/workflow.toml', import.meta.url), 'utf8');
  const sha = bytes => createHash('sha256').update(bytes).digest('hex');
  function bundle(id) {
    const manifest = base.replace('example.reading', id)
      .replace('api_version = 1', 'api_version = 1\nmodule = "plugin.wasm"')
      + '\n[[views]]\nid = "calendar"\nplacement = "tab"\n';
    const bytes = Buffer.from('# Reading note');
    const module = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
    return {
      manifest, manifest_sha256: sha(manifest),
      resources: {
        'templates/reading-note.md': { base64: bytes.toString('base64'), sha256: sha(bytes) },
        'plugin.wasm': { base64: module.toString('base64'), sha256: sha(module) },
      },
    };
  }
  const add = (page, pkg) => page.evaluate(raw => window.registry.install(raw), JSON.stringify(pkg));
  const list = page => page.evaluate(async () => JSON.parse(await window.registry.list()));
  await Promise.all([add(first, bundle('example.first')), add(second, bundle('example.second'))]);
  assert.deepEqual((await list(first)).map(p => p.id).sort(), ['example.first', 'example.second']);
  await first.evaluate(() => window.registry.set_enabled('example.first', true));
  const bad = bundle('example.first');
  bad.resources['templates/reading-note.md'].sha256 = '0'.repeat(64);
  await assert.rejects(add(second, bad));
  await load(first);
  const installed = (await list(first)).find(p => p.id === 'example.first');
  assert.equal(installed.enabled, true);
  assert.deepEqual(installed.contributions, ['insert-reading-note']);
  await second.evaluate(() => window.registry.uninstall('example.first'));
  assert.deepEqual((await list(first)).map(p => p.id), ['example.second']);
  console.log('PASS: IndexedDB concurrent installs, checksum rollback, reload and uninstall');
} finally {
  await browser?.close();
  await new Promise(resolve => server.close(resolve));
}
