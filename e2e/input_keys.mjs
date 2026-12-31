import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * Keys that a browser's text field keeps to itself still reach the app:
 *   1. The split pane's rich editor moves, selects, deletes, formats and undoes from the keyboard.
 *   2. A paste into the split pane keeps its blocks, and a pasted image lands on the pane's page
 *      even when the main editor moves to another page while it uploads.
 *      Cut and pasted in the main editor, it is still the same stored file.
 *   3. Up / Down choose a search result.
 *   4. Escape closes the template library and drops an unsaved table cell.
 *   5. Lines within a block are still lines after cut and paste.
 *   6. "New folder" opens a collapsed page list, and says so when it fails.
 *   7. Home / End, alone or with Shift, reach the ends of the line in a table cell, and a cell
 *      clicked while the page is still syncing keeps the focus.
 *   8. What is typed while a page is still syncing stays, and reaches the server,
 *      also when the browser tab goes away before the page synced.
 *      A crash, which tells the page nothing, loses no more than the last moment.
 *   9. The source boxes of a formula and a Mermaid diagram take more than one key.
 */
export async function verifyInputKeys(browser, opts, headers, signInOnPage) {
  const call = async (path, method, body) => {
    const response = await fetch(`${opts.base}/api${path}`, {
      method, headers, body: body && JSON.stringify(body),
    });
    assert(response.ok, `${method} ${path}: HTTP ${response.status}`);
    return response.json();
  };
  const run = Date.now();
  const { workspace: ws } = await call('/workspaces', 'POST', { name: `Keys ${run}` });
  let keysA;
  for (const name of ['Keys A', 'Keys B', 'Keys C']) {
    const { view } = await call(`/workspaces/${ws.id}/documents/import/markdown`, 'POST', {
      name, markdown: 'first line\n\nabcdef ghi\n\nthird line',
    });
    keysA ??= view.object_id;
  }

  const ctx = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    permissions: ['clipboard-read', 'clipboard-write'],
  });
  const page = await ctx.newPage();
  const at = id => page.getByTestId(id);
  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);
    await at('workspace-switcher-btn').click();
    await at(/^workspace-item-\d+$/).filter({ hasText: ws.name }).click();
    await verifyTypingBeforeSync(page, ws, call);
    await verifySourceEditors(page, ws, call);
    await verifyTableCellLineKeys(page, ws, call);
    await at(/^sidebar-row-\d+$/).filter({ hasText: 'Keys A' }).click();
    await at('toggle-split-pane-btn').click();
    await at('split-pane-rich-toggle-btn').click();
    await expect(at('split-ed-ime-sink')).toHaveCount(1);

    // The rows are virtualized: read them in the order they are drawn, not in DOM order.
    const pane = at('split-ed-root');
    const lines = () => pane.getByTestId(/^block-text-\d+$/).evaluateAll(rows => rows
      .map(row => [row.getBoundingClientRect().y, row.innerText.replace(/[\n\u200b]/g, '')])
      .sort((a, b) => a[0] - b[0]).map(row => row[1]));
    const start = ['first line', 'abcdef ghi', 'third line'];
    const press = async (keys, expected) => {
      await expect.poll(lines).toEqual(start);
      const box = await pane.getByText('abcdef ghi').boundingBox();
      await page.waitForTimeout(600); // not a double click with the previous one
      await page.mouse.click(box.x + 1, box.y + box.height / 2);
      await expect(at('split-ed-ime-sink').locator('input').or(at('split-ed-ime-sink')).last()).toBeFocused();
      for (const key of keys) await page.keyboard.press(key);
      await expect.poll(lines, keys.join(' ')).toEqual(expected);
      for (let i = 0; i < 8 && (await lines()).join() !== start.join(); i += 1) {
        await at('split-ed-undo').click();
      }
    };
    const second = text => [start[0], text, start[2]];
    await press(['ArrowRight', 'ArrowRight', 'ArrowLeft', '#'], second('a#bcdef ghi'));
    await press(['End', '#'], second('abcdef ghi#'));
    await press(['End', 'Home', '#'], second('#abcdef ghi'));
    await press(['ArrowDown', '#'], [start[0], start[1], '#third line']);
    await press(['ArrowUp', '#'], ['#first line', start[1], start[2]]);
    await press(['Delete'], second('bcdef ghi'));
    await press(['Shift+End', '#'], second('#'));
    await press(['Delete', 'Control+z', '#'], second('#abcdef ghi'));
    await press(['Delete', 'Control+z', 'Control+y'], second('bcdef ghi'));
    await press(['Control+a', '#'], ['#']);
    await press(['Shift+End', 'Control+b'], start);
    const weight = await pane.getByText('abcdef ghi').evaluate(el => getComputedStyle(el).fontWeight);
    assert(Number(weight) >= 600, `Ctrl+B in the split pane: weight ${weight}`);

    const paste = async items => {
      await page.evaluate(async entries => {
        const data = Object.fromEntries(await Promise.all(Object.entries(entries).map(
          async ([type, url]) => [type, await (await fetch(url)).blob()])));
        await navigator.clipboard.write([new ClipboardItem(data)]);
      }, items);
      await page.keyboard.press('Control+v');
    };
    const text = (type, value) => `data:${type},${encodeURIComponent(value)}`;
    await page.keyboard.press('Control+a');
    await paste({
      'text/plain': text('text/plain', 'one two three'),
      'text/html': text('text/html', '<h2>one</h2><p>two <b>bold</b></p><ul><li>three</li></ul>'),
    });
    await expect.poll(lines).toEqual(['one', 'two bold', 'three']);

    let release;
    const held = new Promise(resolve => { release = resolve; });
    let uploads = 0;
    await page.route('**/files/complete', async route => {
      uploads += 1;
      await held;
      await route.continue();
    });
    const png = await page.evaluate(() => {
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 8;
      return canvas.toDataURL('image/png');
    });
    await paste({ 'image/png': png });
    await expect.poll(() => uploads).toBeGreaterThan(0);
    await at(/^sidebar-row-\d+$/).filter({ hasText: 'Keys B' }).click();
    await expect(at('split-left-pane').getByText('abcdef ghi')).toBeVisible();
    release();
    await expect(pane.getByTestId('image-card')).toBeVisible();
    await expect(at('split-left-pane').getByTestId('image-card')).toHaveCount(0);
    await expect.poll(lines).toEqual(expect.arrayContaining(['one', 'two bold', 'three']));
    // The page keeps the file id: a bare file name shows nothing after a reload,
    // and unreferenced files are deleted.
    const images = async () => {
      const { snapshot } = await call(`/workspaces/${ws.id}/documents/${keysA}/bootstrap`);
      return snapshot.payload.blocks.filter(b => b.type === 'image').map(b => b.data.file_id);
    };
    await expect.poll(images, { timeout: 10000 }).toEqual([expect.any(String)]);
    const [fileId] = await images();

    await at('toggle-split-pane-btn').click();
    await expect(pane).toHaveCount(0);

    // Cut and pasted, the image is still the same file.
    await at(/^sidebar-row-\d+$/).filter({ hasText: 'Keys A' }).click();
    await expect(at('image-card')).toBeVisible();
    await at('split-left-pane').or(at('ed-root')).first().getByText('two bold').click();
    await page.keyboard.press('Control+a');
    await page.keyboard.press('Control+a');
    await page.keyboard.press('Control+x');
    await expect.poll(images, { timeout: 10000 }).toEqual([]);
    await page.keyboard.press('Control+v');
    await expect.poll(images, { timeout: 10000 }).toEqual([fileId]);

    await at('open-search-btn').click();
    await page.keyboard.type('Keys');
    const hit = n => at(`search-hit-${n}`);
    await expect(hit(2)).toBeVisible();
    const chosen = () => Promise.all([0, 1, 2].map(n =>
      hit(n).evaluate(el => getComputedStyle(el).backgroundColor))).then(colors =>
      colors.findIndex(color => colors.filter(other => other === color).length === 1));
    await expect.poll(chosen).toBe(0);
    await page.keyboard.press('ArrowDown');
    await expect.poll(chosen).toBe(1);
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('ArrowUp');
    await expect.poll(chosen).toBe(2);
    await page.keyboard.press('Escape');
    await expect(at('search-query-input')).toHaveCount(0);

    await page.keyboard.press('Control+Shift+k');
    await at('cmd-palette-item-cmd-templates').click();
    await at('template-search-input').click();
    await page.keyboard.press('Escape');
    await expect(at('template-picker-modal')).toHaveCount(0);

    await at('ed-breadcrumb-root').click();
    await at('overview-mode-db-table').click();
    const date = at('db-row-date-0');
    const before = await date.innerText();
    await date.click();
    await expect(at('db-inline-cell-input')).toBeVisible();
    await page.keyboard.type('2026-01-02');
    await page.keyboard.press('Escape');
    await expect(at('db-inline-cell-input')).toHaveCount(0);
    await expect(date).toHaveText(before);

    const lined = '1. question\\\n   -> one\\\n   -> two\n2. next';
    const { view: linesPage } = await call(`/workspaces/${ws.id}/documents/import/markdown`, 'POST', {
      name: 'Lines', markdown: lined,
    });
    const saved = async () => (await call(
      `/workspaces/${ws.id}/documents/${linesPage.object_id}/markdown`, 'GET')).markdown.trim();
    assert.equal(await saved(), lined);
    await at(/^sidebar-row-\d+$/).filter({ hasText: 'Lines' }).click();
    await page.getByText('question').click();
    await page.keyboard.press('Control+a');
    await page.keyboard.press('Control+a');
    await page.keyboard.press('Control+x');
    await expect.poll(saved, { timeout: 10000 }).not.toContain('question');
    await page.keyboard.press('Control+v');
    await expect.poll(saved, { timeout: 10000 }).toBe(lined);

    const folders = at(/^sidebar-row-\d+$/).filter({ has: page.locator('input') });
    await at('toggle-pages-section').click();
    await expect(at('sidebar-row-0')).toHaveCount(0);
    await at('new-folder-btn').click();
    await expect(folders).toHaveCount(1);
    await page.keyboard.press('Escape');
    await expect(folders).toHaveCount(0);
    await page.route(/\/folders$/, route => route.fulfill({ status: 403, body: '{}' }));
    await at('new-folder-btn').click();
    await expect(at('app-toast')).toHaveText('新建文件夹失败：没有编辑权限');

    // Last: it kills the page.
    await verifyTypingBeforeCrash(page, ws, call);
  } finally {
    await ctx.close();
    await fetch(`${opts.base}/api/workspaces/${ws.id}`, { method: 'DELETE', headers });
  }
}

/** The cell's text field is one pixel wide, so on its own it takes every character for a line. */
async function verifyTableCellLineKeys(page, ws, call) {
  const at = id => page.getByTestId(id);
  const { view } = await call(`/workspaces/${ws.id}/documents/import/markdown`, 'POST', {
    name: 'Line edges', markdown: '| a | b |\n| --- | --- |\n| abcdefgh | one<br>two<br>three |',
  });
  const row = at(/^sidebar-row-\d+$/).filter({ hasText: 'Line edges' });
  await expect(row).toBeVisible();
  const field = col => at(`table-cell-input-0-1-${col}`).locator('textarea')
    .or(at(`table-cell-input-0-1-${col}`)).last();
  const selection = col => field(col).evaluate(el => [el.selectionStart, el.selectionEnd]);
  const press = async (col, ...steps) => {
    for (const [key, expected] of steps) {
      await page.keyboard.press(key);
      await expect.poll(() => selection(col), `cell ${col}: ${key}`).toEqual(expected);
    }
  };

  // Click between "abcd" and "efgh" as soon as the page shows. The synced document replaces the
  // cached one shortly after that; on a slow machine the click comes first, and the cell must
  // keep the focus and the caret.
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: 6 });
  await row.click();
  const middle = await (await page.waitForFunction(() => {
    const el = document.querySelector('[data-testid="table-cell-0-1-0"]');
    if (!el) return null;
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const start = walker.currentNode.data.indexOf('abcdefgh');
      if (start < 0) continue;
      const range = document.createRange();
      range.setStart(walker.currentNode, start + 4);
      range.setEnd(walker.currentNode, start + 5);
      const box = range.getBoundingClientRect();
      return box.width > 0 && { x: box.left + 1, y: box.top + box.height / 2 };
    }
    return null;
  }, null, { polling: 10 })).jsonValue();
  await page.mouse.click(middle.x, middle.y);
  await page.waitForTimeout(1500);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: 1 });
  await expect(field(0)).toBeFocused();
  assert.deepEqual(await selection(0), [4, 4]);
  await press(0,
    ['End', [8, 8]], ['End', [8, 8]], ['Home', [0, 0]], ['ArrowRight', [1, 1]],
    ['Shift+End', [1, 8]], ['Shift+Home', [0, 1]], ['Shift+ArrowRight', [1, 1]],
    ['End', [8, 8]], ['Shift+ArrowLeft', [7, 8]], ['Shift+Home', [0, 8]],
    ['Shift+ArrowRight', [1, 8]], ['Shift+ArrowLeft', [0, 8]], ['ArrowRight', [8, 8]]);
  // Without a pause for the app to catch up between the keys.
  for (const key of ['Home', 'ArrowRight', 'ArrowRight', 'Shift+End']) await page.keyboard.press(key);
  await expect.poll(() => selection(0)).toEqual([2, 8]);

  await page.keyboard.press('Tab');
  await expect(field(1)).toBeFocused();
  await press(1,
    ['Control+End', [13, 13]], ['Home', [8, 8]], ['ArrowLeft', [7, 7]], ['Home', [4, 4]],
    ['Shift+End', [4, 7]], ['End', [7, 7]]);
  // Shift+Enter still breaks the line, and the new line has ends of its own.
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('new');
  await press(1, ['Home', [8, 8]], ['End', [11, 11]]);
  const saved = async () => (await call(
    `/workspaces/${ws.id}/documents/${view.object_id}/markdown`, 'GET')).markdown;
  await expect.poll(saved, { timeout: 10000 }).toContain('| abcdefgh | one<br>two<br>new<br>three |');
}

/** The synced document replaces the cached one shortly after a page opens, typing or not. */
async function verifyTypingBeforeSync(page, ws, call) {
  const at = id => page.getByTestId(id);
  const row = name => at(/^sidebar-row-\d+$/).filter({ hasText: name });
  const cdp = await page.context().newCDPSession(page);
  const cases = [
    ['Early prose', 'block-text-0', 'intro'], ['Early cell', 'table-cell-1-1-0', 'abcd'],
    ['Early leave', 'block-text-0', 'intro'], ['Early close', 'block-text-0', 'intro'],
  ];
  const markdown = 'intro\n\n| a | b |\n| --- | --- |\n| abcd | two |';
  for (const [name, target, text] of cases) {
    const { view } = await call(`/workspaces/${ws.id}/documents/import/markdown`, 'POST', { name, markdown });
    await expect(row(name)).toBeVisible();
    const stays = !['Early leave', 'Early close'].includes(name);
    await cdp.send('Emulation.setCPUThrottlingRate', { rate: 6 });
    await row(name).click();
    const point = await (await page.waitForFunction(([id, text]) => {
      const box = document.querySelector(`[data-testid="${id}"]`);
      const rect = box?.getBoundingClientRect();
      return rect?.width > 0 && box.innerText.includes(text) && { x: rect.x + 30, y: rect.y + rect.height / 2 };
    }, [target, text], { polling: 10 })).jsonValue();
    await page.mouse.click(point.x, point.y);
    await page.keyboard.type('XY');
    if (name === 'Early leave') await row('Keys A').click();
    if (name === 'Early close') await page.reload();
    await page.waitForTimeout(1500);
    await cdp.send('Emulation.setCPUThrottlingRate', { rate: 1 });
    if (stays) await page.keyboard.type('Z');
    const typed = stays ? 'XYZ' : 'XY';
    if (name === 'Early close') await expect(row('Keys A')).toBeVisible({ timeout: 30000 });
    await expect.poll(async () => {
      const saved = (await call(`/workspaces/${ws.id}/documents/${view.object_id}/markdown`, 'GET')).markdown;
      return saved.includes(typed) && saved.replace(typed, '').trim() === markdown ? 'saved' : saved;
    }, { message: name, timeout: 10000 }).toBe('saved');
  }
  await cdp.detach();
}

async function verifySourceEditors(page, ws, call) {
  const at = id => page.getByTestId(id);
  const markdown = '$$\na\n$$\n\n```mermaid\ngraph LR\n```';
  const { view } = await call(`/workspaces/${ws.id}/documents/import/markdown`, 'POST', { name: 'Sources', markdown });
  await at(/^sidebar-row-\d+$/).filter({ hasText: 'Sources' }).click();
  await at('math-preview-btn').click();
  await at('math-latex-input').click();
  await page.keyboard.press('End');
  await page.keyboard.type('+b+c', { delay: 40 });
  await at('node-view-mermaid').hover();
  await at('mermaid-toggle-edit').click();
  await at('mermaid-source-editor').click();
  await page.keyboard.press('Control+End');
  await page.keyboard.type('; A --> B', { delay: 40 });
  await expect(at('math-latex-input')).toBeVisible();
  await expect.poll(async () =>
    (await call(`/workspaces/${ws.id}/documents/${view.object_id}/markdown`, 'GET')).markdown.trim(),
  { message: 'source editors', timeout: 10000 }).toBe(markdown.replace('\na\n', '\na+b+c\n').replace('LR', 'LR; A --> B'));
}

/** The last key is typed, then the tab's process is killed at once: no pause, no
 * `pagehide`. `next` is another tab, opened before or after; it sends the text. */
async function verifyTypingBeforeCrash(page, ws, call) {
  const context = page.context();
  const url = page.url();
  const open = async (tab, name, text = 'intro') => {
    await tab.goto(url);
    await tab.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: name }).click();
    await expect(tab.getByText(text, { exact: true }).first()).toBeVisible();
    await tab.getByTestId('block-text-0').click();
    await tab.keyboard.press('End');
  };
  const crash = async tab => {
    const crashed = tab.waitForEvent('crash');
    // Not `Page.crash`: that dumps core, and the process lives on, with its locks, until the
    // system's crash collector has read it all.
    (await context.newCDPSession(tab)).send('Page.navigate', { url: 'chrome://kill' }).catch(() => {});
    await crashed;
  };
  const create = async name => {
    const { view } = await call(`/workspaces/${ws.id}/documents/import/markdown`, 'POST', { name, markdown: 'intro' });
    const saved = async () => (await call(`/workspaces/${ws.id}/documents/${view.object_id}/markdown`, 'GET')).markdown.trim();
    return saved;
  };
  const nothingLeft = tab => expect.poll(() => tab.evaluate(() => new Promise(done => {
    const opening = indexedDB.open('mica_typing_v1');
    opening.onsuccess = () => {
      const all = opening.result.transaction('entries').objectStore('entries').getAllKeys();
      all.onsuccess = () => { opening.result.close(); done(all.result); };
    };
  })), { message: 'sent edits are dropped', timeout: 10000 }).toEqual([]);

  // A page still syncing. The tab that is open already takes over.
  const syncing = await create('Crash syncing');
  const synced = await create('Crash synced');
  const next = await context.newPage();
  await next.goto(url);
  await expect(next.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: 'Crash synced' })).toBeVisible();
  let tab = await context.newPage();
  await tab.routeWebSocket(/\/documents\//, () => {});
  await open(tab, 'Crash syncing');
  await tab.keyboard.type(' kept', { delay: 5 });
  await crash(tab);
  expect(await syncing()).toBe('intro');
  await expect.poll(syncing, { message: 'typed on a syncing page before a crash', timeout: 10000 }).toBe('intro kept');

  // A synced page whose connection just dropped. Nobody opens it again.
  tab = await context.newPage();
  let cut = false;
  let based = false;
  const route = page => page.routeWebSocket(/\/documents\//, socket => {
    based = false;
    const server = socket.connectToServer();
    socket.onMessage(message => { if (!cut) server.send(message); });
    server.onMessage(message => { socket.send(message); if (/"sync\.(base|updates)"/.test(String(message))) based = true; });
  });
  const base = async () => {
    await expect.poll(() => based).toBe(true);
    await tab.waitForTimeout(500);
  };
  await route(tab);
  await open(tab, 'Crash synced');
  await base();
  cut = true;
  await tab.keyboard.type(' kept', { delay: 5 });
  await crash(tab);
  expect(await synced()).toBe('intro');
  await expect.poll(synced, { message: 'typed on a synced page before a crash', timeout: 10000 }).toBe('intro kept');
  await next.waitForTimeout(1000);
  expect([await syncing(), await synced()]).toEqual(['intro kept', 'intro kept']);
  await nothingLeft(next);

  // The same with no other tab: the next one shows it.
  await next.close();
  tab = await context.newPage();
  cut = false;
  await route(tab);
  await open(tab, 'Crash synced', 'intro kept');
  await base();
  cut = true;
  await tab.keyboard.type(' twice', { delay: 5 });
  await crash(tab);
  const last = await context.newPage();
  await last.goto(url);
  await expect.poll(synced, { message: 'typed before the only tab crashed', timeout: 15000 }).toBe('intro kept twice');
  await nothingLeft(last);
}
