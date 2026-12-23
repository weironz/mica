import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * Edits made next to someone else's:
 *   1. Ticking a to-do in the split pane keeps what a colleague wrote meanwhile,
 *      for a page open only there and for one also open in the main editor.
 *   2. A page created while the page list is still loading stays open and listed.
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
  await add(other.id, `Other ${run}`, 'Other body');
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
    await page.waitForTimeout(500);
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
    await page.waitForTimeout(1500);
    await expect(rows).toHaveCount(3);
    await expect(title).toHaveValue(name);
  } finally {
    await ctx.close();
    for (const { id } of [ws, other]) {
      await fetch(`${opts.base}/api/workspaces/${id}`, { method: 'DELETE', headers });
    }
  }
}
