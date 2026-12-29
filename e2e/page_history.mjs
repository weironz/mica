import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * Finding a page again, and its older versions:
 *   1. Switching back to a workspace unfolds the folder of the page it opens (#225).
 *   2. "Recently edited" in the search dialog follows edits made here (#222).
 *   3. A checkpoint of a cloud page holds the last keystrokes, survives a reload,
 *      can be copied whole and restored (#223).
 */
export async function verifyPageHistory(browser, opts, headers, signInOnPage) {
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
  const ws = await workspace('History');
  const other = await workspace('Away');
  await call(`/workspaces/${other.id}/documents`, 'POST', { name: 'Elsewhere' });
  const folder = (await call(`/workspaces/${ws.id}/folders`, 'POST', { name: 'Folder' })).view;
  const deep = (await call(`/workspaces/${ws.id}/documents`, 'POST', {
    name: 'Deep', parent_view_id: folder.id,
  })).view;
  await call(`/workspaces/${ws.id}/documents/${deep.object_id}/markdown`, 'PATCH', {
    mode: 'append', markdown: 'First\n\nSecond',
  });
  const markdown = async () =>
    (await call(`/workspaces/${ws.id}/documents/${deep.object_id}/markdown`)).markdown.trim();
  // Newer than Deep, and more than the dialog lists.
  for (let i = 0; i < 7; i++) {
    await call(`/workspaces/${ws.id}/documents`, 'POST', { name: `Page ${i}` });
  }

  const ctx = await browser.newContext({
    viewport: { width: 1280, height: 820 }, permissions: ['clipboard-read', 'clipboard-write'],
  });
  const page = await ctx.newPage();
  const row = name => page.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: name });
  const body = page.getByTestId('block-text-0').first();
  const switchTo = async name => {
    await page.getByTestId('workspace-switcher-btn').click();
    await page.getByTestId(/^workspace-item-\d+$/).filter({ hasText: name }).click();
  };
  const versions = page.getByTestId(/^version-row-/);
  const openHistory = async () => {
    await page.getByTestId('ed-more').click();
    await page.getByText('版本历史').last().click();
    await expect(versions.first()).toBeVisible();
  };
  const type = async text => {
    await body.click();
    await page.keyboard.press('End');
    await page.keyboard.type(text, { delay: 30 });
  };
  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);
    await switchTo(ws.name);
    // Leave with the folder's page open, whichever page the first visit picked.
    await expect(row('Folder')).toBeVisible();
    if (!(await row('Deep').isVisible())) await row('Folder').click();
    await row('Deep').click();
    await expect(body).toHaveText('First');
    await switchTo(other.name);
    await expect(row('Elsewhere')).toBeVisible();
    await switchTo(ws.name);
    await expect(row('Deep')).toBeVisible();
    await expect(body).toHaveText('First');

    await type(' kept');
    await page.getByTestId('open-search-btn').click();
    await expect(page.getByTestId('search-recent-0')).toContainText('Deep');
    await page.keyboard.press('Escape');

    await openHistory();
    await page.getByTestId('version-save-checkpoint-btn').click();
    await page.keyboard.type('before', { delay: 30 });
    await page.getByTestId('version-checkpoint-confirm').click();
    await expect(versions.filter({ hasText: 'before' })).toBeVisible();
    await page.getByTestId('version-history-close-btn').click();
    await expect(page.getByTestId('version-history-close-btn')).toHaveCount(0);
    await type(' dropped');
    await expect(body).toHaveText('First kept dropped');
    await expect.poll(markdown).toBe('First kept dropped\n\nSecond');

    await page.reload();
    await expect(body).toHaveText('First kept dropped', { timeout: 25000 });
    await openHistory();
    await versions.filter({ hasText: 'before' }).click();
    const copy = page.getByTestId('version-copy-btn');
    await expect(copy).toBeEnabled();
    await copy.click();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText()))
      .toBe('First kept\n\nSecond');
    await page.getByTestId('version-restore-btn').click();
    await page.getByTestId('version-restore-confirm').click();
    await expect(body).toHaveText('First kept');
  } finally {
    await ctx.close();
  }
}
