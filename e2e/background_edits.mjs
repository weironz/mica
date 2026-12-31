import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * Edits made next to someone else's:
 *   1. Ticking a to-do in the split pane keeps what a colleague wrote meanwhile,
 *      for a page open only there and for one also open in the main editor.
 *   2. A page created while the page list is still loading stays open and listed.
 *   3. A database table shows the properties of pages this browser never opened,
 *      both as they are on the server and right after an edit in the table.
 *   4. A page created elsewhere before the sidebar's live connection is up is listed.
 *   5. A page can be moved to another workspace from a short window.
 */
export async function verifyBackgroundEdits(browser, opts, headers, signInOnPage) {
  const run = Date.now();
  const call = async (path, method = 'GET', body) => {
    const response = await fetch(`${opts.base}/api${path}`, {
      method, headers, body: body && JSON.stringify(body),
    });
    assert(response.ok, `${method} ${path}: HTTP ${response.status}`);
    return response.json();
  };
  const workspace = async name =>
    (await call('/workspaces', 'POST', { name: `${name} ${run}` })).workspace;
  const ws = await workspace('Edits');
  const other = await workspace('Elsewhere');
  const add = async (wsId, name, markdown) =>
    (await call(`/workspaces/${wsId}/documents/import/markdown`, 'POST', { name, markdown })).view;
  const main = await add(ws.id, `Main ${run}`, 'Main body');
  const side = await add(ws.id, `Side ${run}`, 'Intro\n\n- [ ] ship\n- [ ] rest');
  const tasks = await add(other.id, `Other ${run}`, '---\nstatus: 进行中\ndate: 2026-08-01\n---\n\nOther body');
  await add(other.id, `Plain ${run}`, 'No properties');
  const doc = `/workspaces/${ws.id}/documents/${side.object_id}/markdown`;
  const markdown = async () => (await call(doc)).markdown.trim();
  const colleague = text => call(doc, 'PATCH', { mode: 'append', markdown: text });

  const ctx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  const page = await ctx.newPage();
  const row = name => page.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: name });
  const title = page.getByTestId('page-title-input').locator('input, textarea').first();
  const switchTo = async name => {
    await page.getByTestId('workspace-switcher-btn').click();
    await page.getByTestId(/^workspace-item-\d+$/).filter({ hasText: name }).click();
  };
  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);
    await switchTo(ws.name);

    // Open the page once so this browser holds a copy, then leave it.
    await row(side.name).click();
    await expect(page.getByTestId('block-text-0')).toHaveText('Intro');
    await row(main.name).click();
    await expect(page.getByTestId('block-text-0')).toHaveText('Main body');
    await row(side.name).hover();
    const id = await row(side.name).getAttribute('data-testid');
    await page.getByTestId(id.replace('sidebar-row-', 'sidebar-row-menu-')).click();
    await page.getByTestId('ctx-open-split-pane').click();
    const todos = page.getByTestId(/^split-todo-toggle-\d+$/);
    await expect(todos).toHaveCount(2);

    await colleague('From a colleague');
    await todos.nth(0).click();
    await expect.poll(markdown).toBe('Intro\n\n- [x] ship\n- [ ] rest\n\nFrom a colleague');

    // The same page in both panes: the main editor must stay in sync.
    await row(side.name).click();
    await expect(page.getByTestId('block-text-3')).toHaveText('From a colleague');
    await expect(todos.nth(1)).toBeVisible({ timeout: 10000 });
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    await todos.nth(1).click();
    await expect.poll(markdown).toBe('Intro\n\n- [x] ship\n- [x] rest\n\nFrom a colleague');
    await colleague('And another');
    await expect(page.getByTestId('block-text-4')).toHaveText('And another');
    await page.getByTestId('split-pane-close-btn').click();

    // Come back to a workspace whose fresh list is held until a page exists.
    await switchTo(other.name);
    await expect(row(`Other ${run}`)).toBeVisible();
    const url = `${opts.base}/api/workspaces/${ws.id}/views`;
    let release;
    const hold = new Promise(resolve => { release = resolve; });
    let first = true;
    await page.route(url, async route => {
      if (!first) return route.continue();
      first = false;
      const outdated = await route.fetch();
      await hold;
      await route.fulfill({ response: outdated });
    });
    await switchTo(ws.name);
    await expect(row(main.name)).toBeVisible();
    const rows = page.getByTestId(/^sidebar-row-\d+$/);
    await expect(rows).toHaveCount(2);
    await page.getByTestId('new-page-btn').click();
    await expect(rows).toHaveCount(3);
    const name = await title.inputValue();
    const answered = page.waitForResponse(response => response.url() === url);
    release();
    await answered;
    await page.waitForLoadState('networkidle').catch(() => {});
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    await expect(rows).toHaveCount(3);
    await expect(title).toHaveValue(name);

    // The list is read, a page is created elsewhere, and only then the connection opens.
    const late = await ctx.newPage();
    let connect;
    const listed = new Promise(resolve => { connect = resolve; });
    await late.routeWebSocket(/\/ws\/workspaces\/[^/]+\/views/, async socket => {
      await listed;
      socket.connectToServer();
    });
    await late.goto(`${opts.base}/page/${main.id}`);
    await expect(late.getByTestId('block-text-0')).toHaveText('Main body');
    await late.waitForLoadState('networkidle');
    const missed = await add(ws.id, `Missed ${run}`, 'Missed body');
    connect();
    await expect(late.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: missed.name })).toBeVisible();
    await late.close();

    // Only the plain page is opened here; the one with properties never is.
    await switchTo(other.name);
    await row(`Plain ${run}`).click();
    await expect(page.getByTestId('block-text-0')).toHaveText('No properties');
    await page.getByTestId('ed-breadcrumb-root').click();
    await page.getByTestId('overview-mode-db-table').click();
    await expect(page.getByTestId('db-row-status-0')).toContainText('进行中');
    await expect(page.getByTestId('db-row-date-0')).toContainText('2026-08-01');
    await page.getByTestId('db-row-date-0').click();
    const cell = page.getByTestId('db-inline-cell-input').locator('input').first();
    await cell.fill('2026-08-15');
    await cell.press('Enter');
    await expect(page.getByTestId('db-row-date-0')).toContainText('2026-08-15');
    await expect(page.getByTestId('db-row-status-0')).toContainText('进行中');
    const saved = `/workspaces/${other.id}/documents/${tasks.object_id}/markdown`;
    await expect.poll(async () => (await call(saved)).markdown).toContain('2026-08-15');
    assert((await call(saved)).markdown.includes('Other body'));

    // Moving a page to another workspace works in a window too short for the whole dialog.
    await page.setViewportSize({ width: 1280, height: 620 });
    await row(`Plain ${run}`).click({ button: 'right' });
    await page.getByTestId('ctx-transfer-move').click();
    await page.getByTestId(`transfer-dest-ws-${ws.id}`).click();
    await expect(page.getByTestId('destination-tree-picker')).toBeVisible();
    await page.getByTestId('transfer-confirm-btn').click();
    await expect(page.getByTestId('transfer-dialog-panel')).toHaveCount(0);
    await expect(row(`Plain ${run}`)).toHaveCount(0);
    const names = async id => (await call(`/workspaces/${id}/views`)).views.map(v => v.name);
    assert((await names(ws.id)).includes(`Plain ${run}`));
    assert(!(await names(other.id)).includes(`Plain ${run}`));
  } finally {
    await ctx.close();
    for (const { id } of [ws, other]) {
      await fetch(`${opts.base}/api/workspaces/${id}`, { method: 'DELETE', headers });
    }
  }
}
