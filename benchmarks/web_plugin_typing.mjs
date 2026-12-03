// Compare local text input in two already-built Mica Web bundles against one
// disposable --corpus-file. The test keeps both pages open in one Chromium.
// Serve both bundles with benchmarks/serve_web_proxy.mjs and the same test API.
// Set MICA_E2E_EMAIL and MICA_E2E_PASSWORD to the workspace that owns the corpus.
// Run: node benchmarks/web_plugin_typing.mjs BASE_URL CANDIDATE_URL CORPUS_FILE [offline|freeze]
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { launchBrowser } from '../e2e/browser.mjs';

const [baseline, candidate, file, isolation = 'offline'] =
  process.argv.slice(2);
assert(['offline', 'freeze'].includes(isolation));
const { MICA_E2E_EMAIL: email, MICA_E2E_PASSWORD: password } = process.env;
assert(baseline && candidate && file && email && password);
const { largeDoc } = JSON.parse(await readFile(file, 'utf8'));
const browser = await launchBrowser();

async function prepare(origin) {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 820 },
  });
  const transport = { frozen: false, attemptedHttp: 0, outgoingFrames: 0 };
  const sockets = new Set();
  await context.route('**/api/**', (route) => {
    if (!transport.frozen) return route.continue();
    transport.attemptedHttp++;
    return route.abort('internetdisconnected');
  });
  await context.routeWebSocket('**/*', (client) => {
    if (transport.frozen && isolation === 'offline') return client.close();
    const server = client.connectToServer();
    sockets.add({ client, server });
    client.onMessage((message) => {
      if (transport.frozen) transport.outgoingFrames++;
      else server.send(message);
    });
    server.onMessage((message) => {
      if (!transport.frozen) client.send(message);
    });
  });
  const page = await context.newPage();
  await page.addInitScript(() => {
    const trace = (window.__micaTyping = {
      active: false,
      keyMs: [],
      registryOpens: 0,
      registryTransactions: 0,
      wasmInstantiations: 0,
    });
    const open = IDBFactory.prototype.open;
    IDBFactory.prototype.open = function (name, ...args) {
      if (trace.active && name === 'mica_extensions_v1') trace.registryOpens++;
      return open.call(this, name, ...args);
    };
    const transaction = IDBDatabase.prototype.transaction;
    IDBDatabase.prototype.transaction = function (...args) {
      if (trace.active && this.name === 'mica_extensions_v1')
        trace.registryTransactions++;
      return transaction.apply(this, args);
    };
    for (const method of ['instantiate', 'instantiateStreaming']) {
      const original = WebAssembly[method];
      WebAssembly[method] = function (...args) {
        if (trace.active) trace.wasmInstantiations++;
        return original.apply(this, args);
      };
    }
    addEventListener(
      'keydown',
      () => {
        if (!trace.active) return;
        const started = performance.now();
        requestAnimationFrame(() =>
          requestAnimationFrame(() =>
            trace.keyMs.push(performance.now() - started)
          )
        );
      },
      true
    );
  });
  await page.goto(origin);
  await page.getByTestId('world-auth-email').locator('input').fill(email);
  await page.getByTestId('world-auth-password').locator('input').fill(password);
  await page.getByTestId('world-auth-submit').click();
  await page
    .getByTestId(/^sidebar-row-\d+$/)
    .filter({ hasText: largeDoc.name })
    .click();
  await page.getByTestId('ed-sync-status-synced').waitFor({ timeout: 60000 });
  const row = page.getByTestId('block-row-1');
  await row.waitFor();
  assert.equal(await page.getByTestId('extension-renderer-cell').count(), 0);
  return {
    page,
    row,
    transport,
    sockets,
    context,
    original: await row.textContent(),
  };
}

async function batch(client, count) {
  const { page, row } = client;
  await page.bringToFront();
  await row.click();
  await page.waitForTimeout(200);
  const start = await page.evaluate(() => {
    window.__micaTyping.active = true;
    return window.__micaTyping.keyMs.length;
  });
  for (let i = 0; i < count; i++) {
    await page.keyboard.press('q');
    await page.waitForTimeout(55);
  }
  await page.waitForFunction(
    (end) => window.__micaTyping.keyMs.length >= end,
    start + count
  );
  return page.evaluate((start) => {
    const trace = window.__micaTyping;
    trace.active = false;
    return trace.keyMs.slice(start);
  }, start);
}

try {
  const clients = {
    baseline: await prepare(baseline),
    candidate: await prepare(candidate),
  };
  assert.equal(clients.baseline.original, clients.candidate.original);
  for (const client of Object.values(clients)) client.transport.frozen = true;
  if (isolation === 'offline') {
    for (const { context, sockets, page } of Object.values(clients)) {
      await context.setOffline(true);
      for (const pair of sockets) {
        await pair.client.close({
          code: 1001,
          reason: 'offline input benchmark',
        });
        await pair.server.close({
          code: 1001,
          reason: 'offline input benchmark',
        });
      }
      await page
        .getByTestId('ed-sync-status-offline')
        .waitFor({ timeout: 60000 });
    }
  }
  const observations = [];
  for (let pair = 0; pair < 4; pair++) {
    const order =
      pair % 2 ? ['candidate', 'baseline'] : ['baseline', 'candidate'];
    for (const version of order) {
      const started = new Date().toISOString();
      const milliseconds = await batch(clients[version], 40);
      assert.equal(milliseconds.length, 40);
      observations.push({
        pair: pair + 1,
        version,
        started,
        finished: new Date().toISOString(),
        milliseconds,
      });
    }
  }
  const activity = {};
  const occurrences = (s) => (s.match(/q/g) || []).length;
  for (const [version, { page, row, original, transport }] of Object.entries(
    clients
  )) {
    assert.equal(
      occurrences(await row.textContent()) - occurrences(original),
      160
    );
    const { registryOpens, registryTransactions, wasmInstantiations } =
      await page.evaluate(() => window.__micaTyping);
    activity[version] = {
      registryOpens,
      registryTransactions,
      wasmInstantiations,
      attemptedHttp: transport.attemptedHttp,
      outgoingFrames: transport.outgoingFrames,
    };
  }
  console.log(
    JSON.stringify(
      { isolation, browser: browser.version(), activity, observations },
      null,
      2
    )
  );
} finally {
  await browser.close();
}
