import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * Menus and the command palette in a short window:
 *   1. The palette lists its results, and the arrow keys keep the chosen one in view.
 *   2. A workspace's `⋯` menu opens beside its row.
 *   3. The last row of a card's menu is inside the window and works.
 *   4. On a phone, dialogs and their buttons fit the width.
 */
export async function verifyShortWindowMenus(browser, opts, headers, signInOnPage) {
  const call = async (path, method, body) => {
    const response = await fetch(`${opts.base}/api${path}`, {
      method, headers, body: body && JSON.stringify(body),
    });
    assert(response.ok, `${method} ${path}: HTTP ${response.status}`);
    return response.json();
  };
  const run = Date.now();
  const { workspace: ws } = await call('/workspaces', 'POST', { name: `Short ${run}` });
  for (let i = 0; i < 8; i += 1) {
    await call(`/workspaces/${ws.id}/documents`, 'POST', { name: `Card ${i} ${run}` });
  }

  const height = 480;
  const ctx = await browser.newContext({ viewport: { width: 1280, height } });
  const page = await ctx.newPage();
  const at = id => page.getByTestId(id);
  const inside = async (locator, box = { y: 0, height }) => {
    const b = await locator.boundingBox();
    return b !== null && b.y >= box.y - 1 && b.y + b.height <= box.y + box.height + 1;
  };
  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);
    await at('workspace-switcher-btn').click();
    const item = at(/^workspace-item-\d+$/).filter({ hasText: ws.name });
    await item.scrollIntoViewIfNeeded();
    const index = (await item.getAttribute('data-testid')).split('-').pop();
    const more = at(`ws-row-menu-${index}`);
    await more.click();
    const menu = at('ws-row-action-menu');
    await expect(menu).toBeVisible();
    const [from, to] = [await more.boundingBox(), await menu.boundingBox()];
    assert(Math.abs(to.x + to.width - from.x - from.width) <= 8, 'workspace menu is beside its row');
    assert(await inside(menu), 'workspace menu is inside the window');
    await page.keyboard.press('Escape');
    await expect(menu).toHaveCount(0);
    await item.click();
    await at('sidebar-row-0').click();

    await page.keyboard.press('Control+Shift+k');
    const list = at('command-palette-list');
    await expect(at('cmd-palette-item-cmd-new-page')).toBeVisible();
    assert((await list.boundingBox()).height > 150, 'palette results are visible');
    const last = list.getByTestId(/^cmd-palette-item-/).last();
    const inList = async () => inside(last, await list.boundingBox());
    assert(!(await inList()), 'the results are longer than the list');
    for (let i = 0; i < 25; i += 1) await page.keyboard.press('ArrowDown');
    await expect.poll(inList).toBe(true);
    await page.keyboard.press('Escape');
    await expect(at('command-palette-modal')).toHaveCount(0);

    await at('ed-breadcrumb-root').click();
    const cards = at(/^overview-card-\d+$/);
    await expect(cards).toHaveCount(8);
    await cards.last().click({ button: 'right' });
    await expect(at('overview-item-menu')).toBeVisible();
    assert(await inside(at('overview-item-menu')), 'card menu is inside the window');
    await at('ov-ctx-delete').click();
    await expect(cards).toHaveCount(7);

    const width = 390;
    await page.setViewportSize({ width, height: 844 });
    const fits = async (id) => {
      await expect(at(id)).toBeVisible();
      const b = await at(id).boundingBox();
      assert(b.x >= 0 && b.x + b.width <= width, `${id} leaves a phone's screen`);
      return b;
    };
    await page.keyboard.press('Control+Shift+k');
    await page.keyboard.type('问答');
    await at('cmd-palette-item-cmd-ai-qa').click();
    const send = await fits('ai-qa-submit-btn');
    const close = await fits('ai-qa-close-btn');
    assert(close.x + close.width <= send.x + send.width + 8, 'the close button is inside the dialog');
    await at('ai-qa-close-btn').click();
    await at('toggle-sidebar-btn').click();
    await at('sidebar-row-0').click({ button: 'right' });
    await at('ctx-rename').click();
    await fits('rename-dialog-modal');
    await page.keyboard.press('Escape');
    if (await at('rename-dialog-modal').isVisible()) await page.getByText('取消', { exact: true }).click();
    if (!(await at('ed-more').isVisible())) await at('sidebar-row-0').click();
    await at('ed-more').click();
    await at('page-menu-version-history').click();
    const [list2, preview] = [await fits('version-timeline-pane'), await fits('version-preview-pane')];
    assert(list2.width > 300 && preview.width > 300, 'the version list leaves room for the preview');
  } finally {
    await ctx.close();
    await fetch(`${opts.base}/api/workspaces/${ws.id}`, { method: 'DELETE', headers });
  }
}
