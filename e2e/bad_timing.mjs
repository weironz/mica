// The main things people do, each done while the network behaves badly. On a fast test
// machine these moments last a few milliseconds and a run almost never meets them.
//   MICA_E2E_BASE=... MICA_E2E_EMAIL=... MICA_E2E_PASSWORD=... node e2e/bad_timing.mjs [NETWORK] [CASE]
//
// A case passes when, after the network recovers, the server and the screen both hold
// exactly what was done. Every case runs even if another one failed.
import assert from 'node:assert/strict';
import { launchBrowser } from './browser.mjs';

const { MICA_E2E_BASE: base, MICA_E2E_EMAIL: email, MICA_E2E_PASSWORD: password } = process.env;
if (!base || !email || !password) throw new Error('Set MICA_E2E_BASE, MICA_E2E_EMAIL and MICA_E2E_PASSWORD');
const [onlyNetwork, onlyCase] = process.argv.slice(2);
const sleep = ms => new Promise(done => setTimeout(done, ms));

const NETWORKS = {
  // The control: what fails here is not about timing.
  good: {},
  // Live connections open late: pages show their cached or REST copy first.
  'late sync': { socketDelay: 1500 },
  // Replies are what the server had when asked, and arrive late and out of order.
  'old replies': { replyDelays: [1400, 200], socketDelay: 300 },
  // Connections go silent for a moment, lose what was sent meanwhile, and close.
  'lost connections': { cutEvery: 900 },
  // Someone else changes the same page and the same workspace at the same time.
  'busy colleague': { socketDelay: 700, colleague: true },
  // No network at all from just after the page opened until everything is done.
  offline: { offline: true, only: /^(write|tick|undo|keep typing|compose|paste)/ },
};

/** Puts a browser context behind a network that `fault` describes; `null` is a good one. */
async function badNetwork(context) {
  const network = { fault: null, cut: async () => {} };
  const sockets = new Set();
  let replies = 0;
  await context.route('**/api/**', async route => {
    const delays = network.fault?.replyDelays;
    try {
      if (!delays) return await route.continue();
      const response = await route.fetch();
      await sleep(delays[replies++ % delays.length]);
      await route.fulfill({ response });
    } catch { /* the page went away */ }
  });
  await context.routeWebSocket(/\/ws\/workspaces\//, async socket => {
    if (network.fault?.socketDelay) await sleep(network.fault.socketDelay);
    const server = socket.connectToServer();
    const link = { silent: false };
    sockets.add(link);
    socket.onMessage(message => { if (!link.silent) server.send(message); });
    server.onMessage(message => { if (!link.silent) socket.send(message); });
    link.close = () => {
      sockets.delete(link);
      return Promise.allSettled([server.close(), socket.close({ code: 1012 })]);
    };
  });
  network.cut = async () => {
    const now = [...sockets];
    for (const link of now) link.silent = true;
    await sleep(250);
    await Promise.all(now.map(link => link.close()));
  };
  return network;
}

/** Typing in one block: some keys right after the page shows, the rest once it settled. */
const typing = (markdown, expected, target, more = {}) => ({ markdown, expected, target, ...more });
const EDITS = {
  paragraph: typing('intro', 'introXYZ', 'block-text-0'),
  heading: typing('# Head', '# HeadXYZ', 'block-text-0'),
  'list item': typing('- item', '- itemXYZ', 'block-text-0'),
  quote: typing('> said', '> saidXYZ\n>', 'block-text-0'),
  'code block': typing('```rust\nfn\n```', '```rust\nfnXYZ\n```', 'code-block-editor'),
  'table cell': typing('| a | b |\n| --- | --- |\n| one | two |', '| a | b |\n| --- | --- |\n| oneXYZ | two |', 'table-cell-0-1-0'),
  formula: typing('$$\na\n$$', '$$\naXYZ\n$$', 'math-latex-input', { open: ['math-preview-btn'] }),
  diagram: typing('```mermaid\ngraph LR\n```', '```mermaid\ngraph LRXYZ\n```', 'mermaid-source-editor', { hover: ['node-view-mermaid'], open: ['mermaid-toggle-edit'] }),
  'new paragraph': typing('intro', 'intro\n\nXYZ', 'block-text-0', { first: ['Enter'] }),
  'bold text': typing('intro', '**intro**XYZ', 'block-text-0', { first: ['Shift+Home', 'Control+b', 'End', 'Control+b'] }),
};

let signedIn = Promise.resolve();

async function verifyNetwork(browser, headers, name) {
  const run = Date.now();
  const failures = [];
  const call = async (path, method = 'GET', body) => {
    const response = await fetch(`${base}/api${path}`, { method, headers, body: body && JSON.stringify(body) });
    assert(response.ok, `${method} ${path}: HTTP ${response.status}`);
    return response.status === 204 ? null : response.json();
  };
  const workspace = async title => (await call('/workspaces', 'POST', { name: title })).workspace;
  const ws = await workspace(`Main ${name} ${run}`);
  const other = await workspace(`Other ${name} ${run}`);
  const add = async (title, markdown = 'body', to = ws) =>
    (await call(`/workspaces/${to.id}/documents/import/markdown`, 'POST', { name: title, markdown })).view;
  const markdown = async view =>
    (await call(`/workspaces/${ws.id}/documents/${view.object_id}/markdown`)).markdown.trim();
  const views = async () => (await call(`/workspaces/${ws.id}/views`)).views;
  const named = async title => (await views()).find(view => view.name === title);
  await add('Home');
  await add('Elsewhere', 'elsewhere', other);

  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, locale: 'zh-CN',
    permissions: ['clipboard-read', 'clipboard-write'] });
  context.setDefaultTimeout(12000);
  const network = await badNetwork(context);
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  if (process.env.MICA_E2E_TRACE) {
    const short = url => url.replace(base, '').replaceAll(/([0-9a-f]{6})[0-9a-f-]{30}/g, '$1');
    page.on('request', r => r.url().includes('/api/') && console.log(`${Date.now() % 1e6} > ${r.method()} ${short(r.url())} ${r.postData()?.slice(0, 300) ?? ''}`));
    page.on('websocket', w => console.log(`${Date.now() % 1e6} ws ${short(w.url())}`));
  }
  const at = id => page.getByTestId(id);
  const row = title => at(/^sidebar-row-\d+$/).filter({ hasText: title });
  const title = at('page-title-input').locator('input, textarea').first();
  const lines = () => at(/^block-text-\d+$/).evaluateAll(blocks => blocks
    .map(b => [b.getBoundingClientRect().y, b.innerText.replace(/[\n\u200b]/g, '')])
    .sort((a, b) => a[0] - b[0]).map(b => b[1]));
  const eventually = async (read, expected, what, timeout = 12000) => {
    const end = Date.now() + timeout;
    let got;
    do {
      got = await Promise.resolve().then(read).catch(error => `error: ${error.message.split('\n')[0]}`);
      if (JSON.stringify(got) === JSON.stringify(expected)) return;
      await sleep(150);
    } while (Date.now() < end);
    assert.fail(`${what}\n      expected ${JSON.stringify(expected)}\n      got      ${JSON.stringify(got)}`);
  };
  const switchTo = async target => {
    await at('workspace-switcher-btn').click();
    await at(/^workspace-item-\d+$/).filter({ hasText: target.name }).last().click();
  };
  const menu = async (target, item) => {
    // In one step: the row may move when the list changes.
    await row(target).click({ button: 'right' });
    await at(item).click();
  };
  const input = async (host, text) => {
    await host.waitFor();
    const field = host.locator('input, textarea').first();
    await ((await field.count()) ? field : host).fill(text);
  };

  // One at a time: the server refuses sign-ins beyond half its cores at once.
  await (signedIn = signedIn.then(async () => {
    await page.goto(`${base}/`);
    await input(at('world-auth-email'), email);
    await input(at('world-auth-password'), password);
    await at('world-auth-submit').click();
    // Not for a synced page: this may open a workspace that has none yet.
    await at('workspace-switcher-btn').waitFor({ timeout: 25000 });
  }));
  await page.goto(`${base}/page/${(await named('Home')).id}`);
  await row('Home').waitFor({ timeout: 25000 });

  const colleagueLine = 'From a colleague';
  const check = async (what, body) => {
    const fault = NETWORKS[name];
    if ((onlyCase && !what.includes(onlyCase)) || (fault.only && !fault.only.test(what))) return;
    let running = true;
    let cutting;
    try {
      // Start from a page that is synced, on a good network.
      network.fault = null;
      if (!(await row('Home').isVisible())) await page.goto(`${base}/page/${(await named('Home')).id}`);
      await row('Home').click({ timeout: 25000 });
      await eventually(lines, ['body'], 'start page', 25000);
      await at('ed-sync-status-synced').waitFor({ timeout: 25000 });
      await body({
        // From here on the network is bad.
        async disturb() {
          network.fault = fault;
          if (fault.cutEvery) {
            cutting = (async () => {
              for (let i = 0; i < 4 && running; i += 1) { await network.cut(); await sleep(fault.cutEvery); }
            })();
          }
        },
        // The page is on the screen: whatever comes next happens without a network.
        async opened() {
          if (fault.offline) await context.setOffline(true);
        },
        async settle() {
          await cutting;
          await sleep(2200);
          if (fault.offline) await context.setOffline(false);
          network.fault = null;
        },
      });
      assert.deepEqual(errors, [], 'page errors');
      console.log(`  ok   ${name}: ${what}`);
    } catch (error) {
      failures.push(`${name}: ${what}`);
      console.log(`  FAIL ${name}: ${what}\n      ${error.message.split('\n').slice(0, 8).join('\n      ')}`);
      if (process.env.MICA_E2E_SHOTS) await page.screenshot({ path: `${process.env.MICA_E2E_SHOTS}/${name}-${what}.png`.replaceAll(' ', '_') });
      errors.length = 0;
      running = false;
      await cutting;
      await context.setOffline(false);
      network.fault = null;
      await page.goto('about:blank');
      await page.goto(`${base}/`);
      await row('Home').waitFor({ timeout: 25000 }).catch(() => switchTo(ws));
    }
  };
  const colleague = NETWORKS[name].colleague;

  // ── Writing ───────────────────────────────────────────────────────────────
  for (const [kind, edit] of Object.entries(EDITS)) {
    await check(`write in a ${kind}`, async ({ disturb, opened, settle }) => {
      const view = await add(`Edit ${kind}`, edit.markdown);
      await row(view.name).waitFor({ timeout: 25000 });
      await disturb();
      await row(view.name).click();
      for (const id of edit.hover ?? []) await at(id).hover();
      for (const id of edit.open ?? []) await at(id).click();
      await at(edit.target).click();
      await opened();
      await page.keyboard.press('End');
      for (const key of edit.first ?? []) await page.keyboard.press(key);
      await page.keyboard.type('XY', { delay: 30 });
      if (colleague) {
        await call(`/workspaces/${ws.id}/documents/${view.object_id}/markdown`, 'PATCH', { mode: 'append', markdown: colleagueLine });
      }
      await settle();
      // No click: the caret has to be where it was.
      await page.keyboard.type('Z');
      const expected = colleague ? `${edit.expected}\n\n${colleagueLine}` : edit.expected;
      await eventually(() => markdown(view), expected, 'on the server');
      const shown = await lines();
      await page.reload();
      await eventually(lines, shown, 'after a reload', 20000);
    });
  }

  await check('tick a to-do', async ({ disturb, opened, settle }) => {
    const view = await add('Ticks', '- [ ] first\n- [ ] second');
    await row('Ticks').waitFor({ timeout: 25000 });
    await disturb();
    await row('Ticks').click();
    await at('todo-checkbox-0').waitFor();
    await opened();
    await at('todo-checkbox-0').click();
    await settle();
    await at('todo-checkbox-1').click();
    await eventually(() => markdown(view), '- [x] first\n- [x] second', 'on the server');
  });

  await check('undo what was typed', async ({ disturb, opened, settle }) => {
    const view = await add('Undo', 'intro');
    await row('Undo').waitFor({ timeout: 25000 });
    await disturb();
    await row('Undo').click();
    await at('block-text-0').click();
    await opened();
    await page.keyboard.press('End');
    await page.keyboard.type('XY', { delay: 30 });
    await settle();
    for (let i = 0; i < 4; i += 1) await page.keyboard.press('Control+z');
    await eventually(lines, ['intro'], 'on the screen');
    await eventually(() => markdown(view), 'intro', 'on the server');
  });

  await check('write in two pages offline and go on to a third', async ({ disturb, opened, settle }) => {
    const [a, b] = [await add('Left A', 'aaa'), await add('Left B', 'bbb')];
    await row('Left B').waitFor({ timeout: 25000 });
    // Read them once, so that they open without a network.
    for (const [name, text] of [['Left A', 'aaa'], ['Left B', 'bbb']]) {
      await row(name).click();
      await at('block-text-0').filter({ hasText: text }).waitFor();
      await at('ed-sync-status-synced').waitFor();
    }
    await disturb();
    await opened();
    for (const [name, text] of [['Left A', 'aaa'], ['Left B', 'bbb']]) {
      await row(name).click();
      await at('block-text-0').filter({ hasText: text }).click();
      await page.keyboard.press('End');
      await page.keyboard.type('!');
    }
    await row('Home').click();
    await settle();
    await eventually(async () => [await markdown(a), await markdown(b)], ['aaa!', 'bbb!'], 'on the server', 25000);
  });

  await check('write in two pages by turns', async ({ disturb, opened, settle }) => {
    const [a, b] = [await add('Turn A', 'aaa'), await add('Turn B', 'bbb')];
    await row('Turn B').waitFor({ timeout: 25000 });
    await disturb();
    for (const [target, text, key] of [['Turn A', 'aaa', '1'], ['Turn B', 'bbb', '2'], ['Turn A', 'aaa1', '3'], ['Turn B', 'bbb2', '4']]) {
      await row(target).click();
      await page.getByTestId('block-text-0').filter({ hasText: text }).click();
      await page.keyboard.press('End');
      await page.keyboard.type(key);
      if (process.env.MICA_E2E_TRACE) console.log(`${Date.now() % 1e6} typed ${key}`);
    }
    await settle();
    await eventually(async () => [await markdown(a), await markdown(b)], ['aaa13', 'bbb24'], 'on the server');
    await eventually(lines, ['bbb24'], 'on the screen');
  });

  await check('write, then leave for another workspace and come back', async ({ disturb, opened, settle }) => {
    const view = await add('Leaving', 'intro');
    await row('Leaving').waitFor({ timeout: 25000 });
    await disturb();
    await row('Leaving').click();
    await at('block-text-0').filter({ hasText: 'intro' }).click();
    await page.keyboard.press('End');
    await page.keyboard.type('XY', { delay: 30 });
    await switchTo(other);
    await row('Elsewhere').waitFor();
    await switchTo(ws);
    await row('Leaving').waitFor();
    await settle();
    await eventually(() => markdown(view), 'introXY', 'on the server');
    await row('Leaving').click();
    await eventually(lines, ['introXY'], 'on the screen');
  });

  await check('write, then reload at once', async ({ disturb, opened, settle }) => {
    const view = await add('Reloaded', 'intro');
    await row('Reloaded').waitFor({ timeout: 25000 });
    await disturb();
    await row('Reloaded').click();
    await at('block-text-0').filter({ hasText: 'intro' }).click();
    await page.keyboard.press('End');
    await page.keyboard.type('XY', { delay: 30 });
    await page.reload();
    await settle();
    await eventually(lines, ['introXY'], 'on the screen', 20000);
    await eventually(() => markdown(view), 'introXY', 'on the server', 20000);
  });

  await check('keep typing while it syncs', async ({ disturb, opened, settle }) => {
    const view = await add('Long', 'intro\n\nlast');
    await row('Long').waitFor({ timeout: 25000 });
    await disturb();
    await row('Long').click();
    await at('block-text-0').filter({ hasText: 'intro' }).click();
    await opened();
    await page.keyboard.press('End');
    const text = ' the quick brown fox jumps over the lazy dog 0123456789';
    await page.keyboard.type(text, { delay: 60 });
    await page.keyboard.press('Enter');
    await page.keyboard.type('and on', { delay: 60 });
    await settle();
    await eventually(lines, [`intro${text}`, 'and on', 'last'], 'on the screen');
    await eventually(() => markdown(view), `intro${text}\n\nand on\n\nlast`, 'on the server');
  });

  await check('compose with an input method while it syncs', async ({ disturb, opened, settle }) => {
    const view = await add('Composed', '你好');
    await row('Composed').waitFor({ timeout: 25000 });
    const cdp = await context.newCDPSession(page);
    const compose = text => cdp.send('Input.imeSetComposition', { text, selectionStart: text.length, selectionEnd: text.length });
    await disturb();
    await row('Composed').click();
    await at('block-text-0').filter({ hasText: '你好' }).click();
    await opened();
    await page.keyboard.press('End');
    for (const [steps, word] of [[['s', 'sh', 'shi', 'shij', 'shijie'], '世界'], [['z', 'za', 'zai', 'zaij', 'zaijian'], '再见']]) {
      for (const step of steps) { await compose(step); await sleep(220); }
      await cdp.send('Input.insertText', { text: word });
    }
    await settle();
    await cdp.detach();
    await eventually(lines, ['你好世界再见'], 'on the screen');
    await eventually(() => markdown(view), '你好世界再见', 'on the server');
  });

  await check('paste several blocks', async ({ disturb, opened, settle }) => {
    const view = await add('Pasted', 'intro');
    await row('Pasted').waitFor({ timeout: 25000 });
    await page.evaluate(() => navigator.clipboard.writeText('# One\n\n- two\n- three'));
    await disturb();
    await row('Pasted').click();
    await at('block-text-0').filter({ hasText: 'intro' }).click();
    await opened();
    await page.keyboard.press('End');
    await page.keyboard.press('Enter');
    await page.keyboard.press('Control+v');
    await eventually(lines, ['intro', 'One', 'two', 'three'], 'pasted');
    await settle();
    await eventually(lines, ['intro', 'One', 'two', 'three'], 'on the screen');
    await eventually(() => markdown(view), 'intro\n\n# One\n\n- two\n- three', 'on the server');
  });

  await check('write in two tabs of one browser', async ({ disturb, opened, settle }) => {
    const view = await add('Tabs', 'left\n\nright');
    await row('Tabs').waitFor({ timeout: 25000 });
    await disturb();
    const second = await context.newPage();
    await second.goto(`${base}/page/${view.id}`);
    await row('Tabs').click();
    await second.getByTestId('block-text-1').filter({ hasText: 'right' }).click({ timeout: 25000 });
    await at('block-text-0').filter({ hasText: 'left' }).click();
    await opened();
    for (const key of ['1', '2', '3']) {
      await page.keyboard.press('End');
      await page.keyboard.type(key);
      await second.keyboard.press('End');
      await second.keyboard.type(key);
      await sleep(300);
    }
    await settle();
    await eventually(() => markdown(view), 'left123\n\nright123', 'on the server');
    // Without the other tab's caret, which shows a name.
    await second.close();
    await eventually(lines, ['left123', 'right123'], 'in the first tab');
  });

  // ── Pages ─────────────────────────────────────────────────────────────────
  await check('create a page, name it and write', async ({ disturb, opened, settle }) => {
    await disturb();
    await at('new-page-btn').click();
    await title.waitFor();
    await eventually(() => title.inputValue().then(v => v !== 'Home'), true, 'the new page opens');
    await title.fill('Fresh page');
    await page.keyboard.press('Enter');
    await page.keyboard.type('first words', { delay: 20 });
    if (colleague) await add('Theirs');
    await settle();
    await eventually(async () => (await views()).filter(v => v.name === 'Fresh page').length, 1, 'its name on the server');
    await eventually(async () => markdown(await named('Fresh page')), 'first words', 'its text on the server');
    await eventually(() => row('Fresh page').count(), 1, 'in the sidebar');
    await eventually(() => title.inputValue(), 'Fresh page', 'its name on the screen');
    await eventually(lines, ['first words'], 'its text on the screen');
  });

  await check('rename the open page', async ({ disturb, opened, settle }) => {
    const view = await add('Old name');
    await row('Old name').waitFor({ timeout: 25000 });
    await disturb();
    await row('Old name').click();
    await eventually(() => title.inputValue(), 'Old name', 'the page opens');
    await title.click();
    await page.keyboard.press('End');
    await page.keyboard.type(' XY', { delay: 30 });
    if (colleague) await add('Also theirs');
    await settle();
    await eventually(async () => (await views()).find(v => v.id === view.id)?.name, 'Old name XY', 'on the server');
    await eventually(() => title.inputValue(), 'Old name XY', 'in the title');
    await eventually(() => row('Old name XY').count(), 1, 'in the sidebar');
  });

  await check('delete one page and create another', async ({ disturb, opened, settle }) => {
    const view = await add('Doomed');
    await row('Doomed').waitFor({ timeout: 25000 });
    const before = (await views()).length;
    await disturb();
    await menu('Doomed', 'ctx-delete');
    await at('new-page-btn').click();
    await settle();
    await eventually(() => row('Doomed').count(), 0, 'gone from the sidebar');
    await eventually(async () => (await views()).some(v => v.id === view.id), false, 'gone from the server');
    await eventually(async () => (await views()).length, before, 'pages on the server');
  });

  await check('duplicate a page just written', async ({ disturb, settle }) => {
    await add('Origin', 'intro');
    await row('Origin').waitFor({ timeout: 25000 });
    await disturb();
    await row('Origin').click();
    await at('block-text-0').filter({ hasText: 'intro' }).click();
    await page.keyboard.press('End');
    await page.keyboard.type('XY', { delay: 30 });
    await menu('Origin', 'ctx-duplicate');
    await settle();
    await eventually(async () => {
      const copies = (await views()).filter(v => v.name.includes('Origin'));
      return Promise.all(copies.map(markdown));
    }, ['introXY', 'introXY'], 'both on the server');
  });

  await check('create a folder while a page is being duplicated', async ({ disturb, settle }) => {
    await add('Twin', 'intro');
    await row('Twin').waitFor({ timeout: 25000 });
    const known = new Set((await views()).map(v => v.id));
    // The list that comes with the copy is read before the folder exists and arrives after.
    let copied = false;
    let release;
    const folderMade = new Promise(done => { release = done; });
    await page.route('**/clone', async route => { await route.continue(); copied = true; });
    await page.route('**/views', async route => {
      if (!copied || route.request().method() !== 'GET') return route.fallback();
      copied = false;
      const response = await route.fetch();
      await folderMade;
      await route.fulfill({ response });
    });
    await disturb();
    const asked = page.waitForRequest(r => r.method() === 'POST' && r.url().endsWith('/clone'));
    const listed = asked.then(() => page.waitForRequest(r => r.method() === 'GET' && r.url().endsWith('/views')));
    await menu('Twin', 'ctx-duplicate');
    await listed;
    await sleep(300);
    await at('new-folder-btn').click();
    await at(/^sidebar-row-\d+$/).locator('input').waitFor();
    await page.keyboard.type('Shelf', { delay: 30 });
    await page.keyboard.press('Enter');
    await row('Shelf').waitFor();
    release();
    for (let i = 0; i < 15; i += 1) {
      await sleep(100);
      assert.equal(await row('Shelf').count(), 1, 'the folder stays in the sidebar');
    }
    await page.unrouteAll({ behavior: 'ignoreErrors' });
    await settle();
    await eventually(async () => (await views()).filter(v => !known.has(v.id)).length, 2, 'both on the server');
    await eventually(() => row('Twin').count(), 2, 'the copy is in the sidebar');
  });

  await check('create a folder and a page in it', async ({ disturb, opened, settle }) => {
    const folders = async () => (await views()).filter(v => v.object_type === 'folder');
    const before = (await folders()).length;
    const known = new Set((await views()).map(v => v.id));
    await disturb();
    await at('new-folder-btn').click();
    await at(/^sidebar-row-\d+$/).locator('input').waitFor();
    await page.keyboard.type('Drawer', { delay: 30 });
    await page.keyboard.press('Enter');
    await row('Drawer').waitFor();
    await menu('Drawer', 'ctx-new-child-page');
    await settle();
    await eventually(async () => (await folders()).length, before + 1, 'folders on the server');
    const folder = await named('Drawer');
    await eventually(async () => (await views()).filter(v => !known.has(v.id) && v.id !== folder.id)
      .map(v => [v.name, v.parent_view_id === folder.id]), [['新页面', true]], 'pages in the folder on the server');
  });

  await check('star a page', async ({ disturb, opened, settle }) => {
    await add('Starred');
    await row('Starred').waitFor({ timeout: 25000 });
    await disturb();
    await row('Starred').click();
    await eventually(() => title.inputValue(), 'Starred', 'the page opens');
    await at('ed-star').click();
    await settle();
    await eventually(() => at(/^favorite-page-\d+$/).filter({ hasText: 'Starred' }).count(), 1, 'among the favorites');
    await page.reload();
    await eventually(() => at(/^favorite-page-\d+$/).filter({ hasText: 'Starred' }).count(), 1, 'after a reload', 20000);
  });

  await check('the edited page is the most recent', async ({ disturb, opened, settle }) => {
    await add('Recent', 'intro');
    for (let i = 0; i < 6; i += 1) await add(`Newer ${i}`);
    await row('Newer 5').waitFor({ timeout: 25000 });
    await disturb();
    await row('Recent').first().click();
    await at('block-text-0').filter({ hasText: 'intro' }).click();
    await page.keyboard.type('X');
    await settle();
    await at('open-search-btn').click();
    await eventually(() => at('search-recent-0').innerText().then(t => t.includes('Recent')), true, 'first in the search dialog');
    await page.keyboard.press('Escape');
  });

  // ── Everything together ───────────────────────────────────────────────────
  await check('the sidebar lists what the server has', async ({ disturb, opened, settle }) => {
    await disturb();
    await add('Made elsewhere');
    const doomed = await named('Newer 0');
    if (doomed) await call(`/workspaces/${ws.id}/views/${doomed.id}`, 'DELETE');
    const renamed = await named('Newer 1');
    if (renamed) await call(`/workspaces/${ws.id}/views/${renamed.id}`, 'PATCH', { name: 'Renamed elsewhere' });
    await settle();
    await eventually(() => row('Made elsewhere').count(), 1, 'a page made elsewhere');
    if (doomed) await eventually(() => row('Newer 0').count(), 0, 'a page deleted elsewhere');
    if (renamed) await eventually(() => row('Renamed elsewhere').count(), 1, 'a page renamed elsewhere');
  });

  await context.close();
  for (const w of [ws, other]) await call(`/workspaces/${w.id}`, 'DELETE').catch(() => {});
  return failures;
}

const login = await fetch(`${base}/api/auth/login`, {
  method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ email, password }),
});
assert(login.ok, `sign in: HTTP ${login.status}`);
const headers = { 'content-type': 'application/json', authorization: `Bearer ${(await login.json()).access_token}` };
const browser = await launchBrowser();
try {
  // `good` is for comparison: name it to see whether a failure needs a bad network.
  const names = Object.keys(NETWORKS).filter(n => (onlyNetwork ? n === onlyNetwork : n !== 'good'));
  // They mostly wait, so together they do not run the machine out of breath.
  const failures = (await Promise.all(names.map(n => verifyNetwork(browser, headers, n)))).flat();
  if (failures.length) {
    console.error(`FAIL: ${failures.length} case(s)\n  ${failures.join('\n  ')}`);
    process.exitCode = 1;
  } else console.log(`PASS: ${names.length} bad networks`);
} finally {
  await browser.close();
}
