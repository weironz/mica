// Writing in an encrypted workspace while the network behaves badly (see bad_timing.mjs).
//   MICA_E2E_BASE=... MICA_E2E_EMAIL=... MICA_E2E_PASSWORD=... node e2e/bad_timing_encrypted.mjs [NETWORK] [CASE]
//
// The server cannot read these pages. What it has is what a second browser shows, which
// starts with nothing but the account and the recovery code.
import assert from 'node:assert/strict';
import { badNetwork, disturbance, NETWORKS } from './bad_network.mjs';
import { launchBrowser } from './browser.mjs';

const { MICA_E2E_BASE: base, MICA_E2E_EMAIL: email, MICA_E2E_PASSWORD: password } = process.env;
if (!base || !email || !password) throw new Error('Set MICA_E2E_BASE, MICA_E2E_EMAIL and MICA_E2E_PASSWORD');
const [onlyNetwork, onlyCase] = process.argv.slice(2);
const sleep = ms => new Promise(done => setTimeout(done, ms));

const eventually = async (read, expected, what, timeout = 15000) => {
  const end = Date.now() + timeout;
  let got;
  do {
    got = await Promise.resolve().then(read).catch(error => `error: ${error.message.split('\n')[0]}`);
    if (JSON.stringify(got) === JSON.stringify(expected)) return;
    await sleep(150);
  } while (Date.now() < end);
  assert.fail(`${what}\n      expected ${JSON.stringify(expected)}\n      got      ${JSON.stringify(got)}`);
};

const plainName = network => `Plain ${Object.keys(NETWORKS).indexOf(network)}`;
let signedIn = Promise.resolve();

/** One browser signed in to the account, and what the cases do in it. */
async function open(browser) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, locale: 'zh-CN' });
  context.setDefaultTimeout(15000);
  const network = await badNetwork(context);
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const at = id => page.getByTestId(id);
  const row = title => at(/^sidebar-row-\d+$/).filter({ hasText: title });
  const fill = async (id, text) => {
    await at(id).waitFor();
    const field = at(id).locator('input, textarea').first();
    await ((await field.count()) ? field : at(id)).fill(text);
  };
  const self = {
    context, network, page, errors, at, row, fill,
    title: at('page-title-input').locator('input, textarea').first(),
    lines: () => at(/^block-text-\d+$/).evaluateAll(blocks => blocks
      .map(b => [b.getBoundingClientRect().y, b.innerText.replace(/[\n\u200b]/g, '')])
      .sort((a, b) => a[0] - b[0]).map(b => b[1])),
    synced: () => at('ed-sync-status-synced').waitFor({ timeout: 25000 }),
    async switchTo(name) {
      await at('workspace-switcher-btn').click();
      await at(/^workspace-item-\d+$/).filter({ hasText: name }).last().click();
    },
    async unlock(code) {
      await fill('e2ee-unlock-recovery-input', code);
      await at('e2ee-unlock-submit').click();
      await at('e2ee-locked-pane').waitFor({ state: 'detached', timeout: 40000 });
    },
    /** Click at the end of the only line, which reads `text`, and type. */
    async write(text, more) {
      await at('block-text-0').filter({ hasText: text }).click();
      await page.keyboard.press('End');
      await page.keyboard.type(more, { delay: 30 });
    },
  };
  // One at a time: the server refuses sign-ins beyond half its cores at once.
  await (signedIn = signedIn.then(async () => {
    await page.goto(`${base}/`);
    await fill('world-auth-email', email);
    await fill('world-auth-password', password);
    await at('world-auth-submit').click();
    await at('workspace-switcher-btn').waitFor({ timeout: 25000 });
  }));
  return self;
}

async function verifyNetwork(browser, headers, name) {
  const fault = NETWORKS[name];
  const failures = [];
  const workspace = `S${Object.keys(NETWORKS).indexOf(name)}-${Date.now() % 1e6}`;
  const writer = await open(browser);
  const { context, network, page, errors, at, row } = writer;

  await at('workspace-switcher-btn').click();
  await at('ws-create-trigger').click();
  await writer.fill('ws-create-input', workspace);
  await at('ws-create-e2ee-toggle').click();
  await at('ws-create-confirm').click();
  await at('e2ee-create-next').click();
  await at('e2ee-recovery-code-display').waitFor({ timeout: 40000 });
  const code = (await at('e2ee-recovery-code-display').innerText()).trim();
  await at('e2ee-recovery-saved-checkbox').click();
  const [created] = await Promise.all([
    page.waitForResponse(r => new URL(r.url()).pathname === '/api/workspaces/e2ee'),
    at('e2ee-create-confirm').click(),
  ]);
  const { workspace: { id } } = await created.json();
  await at('e2ee-create-modal').waitFor({ state: 'detached' });

  /** A synced page that reads `text`. */
  const add = async (title, text) => {
    const shown = page.url();
    await at('new-page-btn').click();
    await eventually(() => page.url() !== shown, true, 'the new page opens');
    await writer.synced();
    await writer.title.fill(title);
    await page.keyboard.press('Enter');
    await page.keyboard.type(text);
    await row(title).waitFor();
    await eventually(writer.lines, [text], `${title} is written`);
    await writer.synced();
  };
  await add('Home', 'body');
  const home = page.url();

  const reader = await open(browser);
  await reader.page.goto(home);
  await reader.at('e2ee-locked-pane').waitFor({ timeout: 25000 });
  await reader.unlock(code);
  await eventually(() => reader.at('workspace-switcher-btn').innerText().then(t => t.includes(workspace)), true, 'the reader is there');
  const onServer = async (title, expected) => {
    await reader.row(title).click({ timeout: 25000 });
    await eventually(reader.lines, expected, `${title} on the server`, 25000);
  };

  const check = async (what, body) => {
    if (onlyCase && !what.includes(onlyCase)) return;
    const bad = disturbance(context, network, fault);
    try {
      await body(bad);
      assert.deepEqual([...errors, ...reader.errors], [], 'page errors');
      console.log(`  ok   encrypted, ${name}: ${what}`);
    } catch (error) {
      failures.push(`${name}: ${what}`);
      console.log(`  FAIL encrypted, ${name}: ${what}\n      ${error.message.split('\n').slice(0, 8).join('\n      ')}`);
      if (process.env.MICA_E2E_SHOTS) await page.screenshot({ path: `${process.env.MICA_E2E_SHOTS}/encrypted-${name}-${what}.png`.replaceAll(' ', '_') });
      errors.length = reader.errors.length = 0;
    }
    await bad.stop();
    // Start the next one from a synced page.
    if (await at('e2ee-locked-pane').isVisible()) await writer.unlock(code);
    if (!(await row('Home').isVisible())) await writer.switchTo(workspace);
    await row('Home').click();
    await eventually(writer.lines, ['body'], 'start page', 25000);
    await writer.synced();
  };

  await check('write and go on writing once it settled', async ({ disturb, opened, settle }) => {
    await add('Kept open', 'intro');
    await row('Home').click();
    await writer.synced();
    await disturb();
    await row('Kept open').click();
    await at('block-text-0').filter({ hasText: 'intro' }).waitFor();
    await opened();
    await writer.write('intro', 'XY');
    await settle();
    // No click: the caret has to be where it was.
    await page.keyboard.type('Z');
    await onServer('Kept open', ['introXYZ']);
    await eventually(writer.lines, ['introXYZ'], 'on the screen');
  });

  await check('write in two pages by turns', async ({ disturb, opened, settle }) => {
    await add('Turn A', 'aaa');
    await add('Turn B', 'bbb');
    await row('Home').click();
    await writer.synced();
    await disturb();
    await opened();
    for (const [title, text, more] of [['Turn A', 'aaa', '1'], ['Turn B', 'bbb', '2'], ['Turn A', 'aaa1', '3'], ['Turn B', 'bbb2', '4']]) {
      await row(title).click();
      await writer.write(text, more);
    }
    await row('Home').click();
    await settle();
    // Without opening them again: they have to go out on their own.
    await onServer('Turn A', ['aaa13']);
    await onServer('Turn B', ['bbb24']);
  });

  await check('write, then leave for another workspace', async ({ disturb, opened, settle }) => {
    await add('Leaving', 'intro');
    await row('Home').click();
    await writer.synced();
    await disturb();
    await row('Leaving').click();
    await at('block-text-0').filter({ hasText: 'intro' }).waitFor();
    await opened();
    await writer.write('intro', 'XY');
    await writer.switchTo(plainName(name));
    await row('Elsewhere').waitFor({ timeout: 25000 }).catch(error => { if (!fault.offline) throw error; });
    await settle();
    await onServer('Leaving', ['introXY']);
  });

  await check('write, then lock at once', async ({ disturb, opened, settle }) => {
    await add('Locked', 'intro');
    await row('Home').click();
    await writer.synced();
    await disturb();
    await row('Locked').click();
    await at('block-text-0').filter({ hasText: 'intro' }).waitFor();
    await opened();
    await writer.write('intro', 'XY');
    await at('open-ws-settings-btn').click();
    await at('e2ee-settings-lock-btn').click();
    await at('e2ee-locked-pane').waitFor();
    await settle();
    await writer.unlock(code);
    await row('Locked').click();
    await eventually(writer.lines, ['introXY'], 'on the screen', 25000);
    await onServer('Locked', ['introXY']);
  });

  await check('write, then reload at once', async ({ disturb, opened, settle }) => {
    await add('Reloaded', 'intro');
    await row('Home').click();
    await writer.synced();
    await disturb();
    await row('Reloaded').click();
    await at('block-text-0').filter({ hasText: 'intro' }).waitFor();
    await opened();
    await writer.write('intro', 'XY');
    // Without a network there is nothing to reload from: it comes back first.
    if (fault.offline) await settle();
    await page.reload();
    await at('e2ee-locked-pane').waitFor({ timeout: 25000 });
    await settle();
    await writer.unlock(code);
    await row('Reloaded').click();
    await eventually(writer.lines, ['introXY'], 'on the screen', 25000);
    await onServer('Reloaded', ['introXY']);
  });

  await check('write where someone else writes', async ({ disturb, opened, settle }) => {
    await add('Shared', 'intro');
    await onServer('Shared', ['intro']);
    await reader.synced();
    await row('Home').click();
    await writer.synced();
    await disturb();
    await row('Shared').click();
    await at('block-text-0').filter({ hasText: 'intro' }).waitFor();
    await opened();
    await reader.at('block-text-0').click();
    await reader.page.keyboard.press('End');
    await reader.page.keyboard.press('Enter');
    await reader.page.keyboard.type('theirs', { delay: 30 });
    await writer.write('intro', 'XY');
    await settle();
    await onServer('Shared', ['introXY', 'theirs']);
    await eventually(writer.lines, ['introXY', 'theirs'], 'on the screen');
  });

  await context.close();
  await reader.context.close();
  await fetch(`${base}/api/workspaces/${id}`, { method: 'DELETE', headers });
  return failures;
}

const login = await fetch(`${base}/api/auth/login`, {
  method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ email, password }),
});
assert(login.ok, `sign in: HTTP ${login.status}`);
const headers = { 'content-type': 'application/json', authorization: `Bearer ${(await login.json()).access_token}` };
const names = Object.keys(NETWORKS).filter(n => (onlyNetwork ? n === onlyNetwork : n !== 'good'));
const plain = [];
for (const name of names) {
  const post = async (path, body) => {
    const response = await fetch(`${base}/api${path}`, { method: 'POST', headers, body: JSON.stringify(body) });
    assert(response.ok, `POST ${path}: HTTP ${response.status}`);
    return response.json();
  };
  const { workspace } = await post('/workspaces', { name: plainName(name) });
  await post(`/workspaces/${workspace.id}/documents/import/markdown`, { name: 'Elsewhere', markdown: 'elsewhere' });
  plain.push(workspace.id);
}
const browser = await launchBrowser();
try {
  const failures = (await Promise.all(names.map(n => verifyNetwork(browser, headers, n)))).flat();
  if (failures.length) {
    console.error(`FAIL: ${failures.length} case(s)\n  ${failures.join('\n  ')}`);
    process.exitCode = 1;
  } else console.log(`PASS: encrypted pages on ${names.length} bad networks`);
} finally {
  await browser.close();
  for (const id of plain) await fetch(`${base}/api/workspaces/${id}`, { method: 'DELETE', headers });
}
