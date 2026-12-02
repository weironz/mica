import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

export async function verifyCloudPageTrash(browser, opts, headers, signInOnPage) {
  const run = Date.now();
  const wsName = `Trash regression ${run}`;
  const created = await fetch(`${opts.base}/api/workspaces`, {
    method: 'POST', headers, body: JSON.stringify({ name: wsName }),
  });
  assert(created.ok, `create trash fixture workspace: HTTP ${created.status}`);
  const { workspace } = await created.json();
  const api = `${opts.base}/api/workspaces/${workspace.id}`;
  async function fixture(name) {
    const body = `Independent cloud body for ${name}`;
    const response = await fetch(`${api}/documents/import/markdown`, {
      method: 'POST', headers, body: JSON.stringify({ name, markdown: body }),
    });
    assert(response.ok, `import trash fixture ${name}: HTTP ${response.status}`);
    const { view } = await response.json();
    return { name, body, id: view.id };
  }
  const keep = await fixture(`Keeper ${run}`);
  const remote = await fixture(`Peer-deleted ${run}`);
  const victim = await fixture(`Victim ${run}`);

  const ctx = await browser.newContext({ viewport: { width: 1280, height: 820 } });
  const page = await ctx.newPage();
  const row = name => page.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: name });
  const tabs = page.getByTestId(/^doc-tab-\d+$/);
  const breadcrumb = page.getByTestId('ed-breadcrumb-selectable');
  const title = page.getByTestId('page-title-input').locator('input');
  const body = page.getByTestId('block-text-0');
  async function openMenu(name) {
    const node = row(name);
    await node.hover();
    const id = await node.getAttribute('data-testid');
    await page.getByTestId(id.replace('sidebar-row-', 'sidebar-row-menu-')).click();
    await expect(page.getByTestId('sidebar-context-menu')).toBeVisible();
  }
  async function inCloudTrash(item) {
    const trash = await fetch(`${api}/trash`, { headers });
    assert(trash.ok, `read cloud trash: HTTP ${trash.status}`);
    return (await trash.json()).views.some(view => view.id === item.id);
  }
  async function trash(item, checkLocal) {
    await openMenu(item.name);
    const url = `${api}/views/${item.id}`;
    // Hold the actual DELETE until the local UI has finished switching.
    let release;
    const hold = new Promise(resolve => { release = resolve; });
    const intercept = async route => {
      if (route.request().method() === 'DELETE') await hold;
      await route.continue();
    };
    await page.route(url, intercept);
    const response = page.waitForResponse(res => res.url() === url && res.request().method() === 'DELETE');
    try {
      await page.getByTestId('ctx-delete').click();
      await expect(row(item.name)).toHaveCount(0);
      await checkLocal();
      assert.equal(await inCloudTrash(item), false, 'cloud mutation escaped the browser hold');
    } finally {
      release();
      await page.unroute(url, intercept);
      const deleted = await response;
      assert(deleted.ok(), `delete ${item.name}: HTTP ${deleted.status()}`);
    }
    assert(await inCloudTrash(item), `the server did not move ${item.name} to trash`);
  }
  async function shows(item) {
    await expect(breadcrumb).toContainText(item.name);
    await expect(title).toHaveValue(item.name);
    await expect(body).toHaveText(item.body);
  }
  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);
    if (!(await row(keep.name).isVisible())) {
      await page.getByTestId('workspace-switcher-btn').click();
      await page.getByTestId(/^workspace-item-\d+$/).filter({ hasText: wsName }).click();
    }
    await row(keep.name).click();
    await shows(keep);
    await expect(tabs).toHaveText([keep.name]);
    await openMenu(victim.name);
    await page.getByTestId('ctx-open-new-tab').click();
    await shows(victim);
    await expect(tabs).toHaveText([keep.name, victim.name]);

    await trash(victim, async () => {
      await expect(tabs).toHaveText([keep.name]);
      await shows(keep);
    });

    // Another signed-in session removes the open page. Keep the browser on
    // the editor to exercise reconciliation through the live workspace feed.
    await openMenu(remote.name);
    await page.getByTestId('ctx-open-new-tab').click();
    await shows(remote);
    await expect(tabs).toHaveText([keep.name, remote.name]);
    const deleted = await fetch(`${api}/views/${remote.id}`, { method: 'DELETE', headers });
    assert(deleted.ok, `peer delete: HTTP ${deleted.status}`);
    assert(await inCloudTrash(remote));
    await expect(row(remote.name)).toHaveCount(0, { timeout: 15000 });
    await expect(tabs).toHaveText([keep.name]);
    await shows(keep);

    await trash(keep, async () => {
      await expect(page.getByTestId('home-screen')).toBeVisible();
      await expect(tabs).toHaveCount(0);
      await expect(breadcrumb).toHaveCount(0);
      await expect(page.getByTestId('page-title-input')).toHaveCount(0);
      await expect(page.getByTestId('mica-rich-editor')).toHaveCount(0);
    });
  } finally {
    await ctx.close();
  }
}
