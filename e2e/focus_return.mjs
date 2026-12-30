import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * CAP-01-14: whatever was opened over the page, typing goes on where it stopped once it is
 * closed. The browser takes the focus off the field itself, so only a real one shows this.
 */
export async function verifyFocusReturn(browser, opts, headers, signInOnPage) {
  const call = async (path, body) => {
    const response = await fetch(`${opts.base}/api${path}`, {
      method: 'POST', headers, body: JSON.stringify(body),
    });
    assert(response.ok, `${path}: HTTP ${response.status}`);
    return response.json();
  };
  const { workspace: ws } = await call('/workspaces', { name: `Focus ${Date.now()}` });
  for (const name of ['Focus A', 'Focus B']) {
    await call(`/workspaces/${ws.id}/documents/import/markdown`, {
      name, markdown: `body of ${name}\n\n| a | b |\n| - | - |\n| cell | d |\n\n![pic](${opts.base}/favicon.svg)`,
    });
  }
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await ctx.newPage();
  const at = id => page.getByTestId(id);
  const key = keys => page.keyboard.press(keys);
  const focused = () => page.evaluate(() => {
    const field = document.activeElement?.closest('input, textarea');
    return field?.closest('[data-testid]')?.dataset.testid ?? null;
  });
  const sink = 'mica-editor-ime-sink';
  const open = name => at(/^sidebar-row-\d+$/).filter({ hasText: name }).click();
  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);
    await at('workspace-switcher-btn').click();
    await at(/^workspace-item-\d+$/).filter({ hasText: ws.name }).click();
    await open('Focus A');

    let text = 'body of Focus A';
    const body = async () => {
      await at('block-text-0').getByText(text).click();
      await key('End');
      await expect.poll(focused).toBe(sink);
    };
    /** Opens something with `show`, closes it with `hide`: the next key is still text. */
    const comesBack = async (what, show, shown, hide = () => key('Escape')) => {
      await body();
      await show();
      if (shown) await expect(shown, what).toBeVisible();
      await hide();
      if (shown) await expect(shown, what).toHaveCount(0);
      await expect.poll(focused, { message: `focus after ${what}` }).toBe(sink);
      await page.keyboard.type('x');
      text += 'x';
      await expect(at('block-text-0').getByText(text, { exact: true }), what).toBeVisible();
    };
    const nothing = async () => {};
    await comesBack('command palette', () => key('Control+k'), at('command-palette-modal'));
    await comesBack('search', () => key('Control+Shift+f'), at('search-modal-backdrop'));
    await comesBack('settings', () => key('Control+,'), at('settings-modal-backdrop'));
    await comesBack('page menu', () => at('ed-more').click(), at('page-menu-version-history'));
    await comesBack('version history', async () => {
      await at('ed-more').click();
      await at('page-menu-version-history').click();
      await expect(at('page-menu-version-history')).toHaveCount(0);
    });
    await comesBack('favorite', () => at('ed-star').click(), null, nothing);
    await comesBack('right panel', () => at('toggle-right-panel-btn').click(), null,
      () => at('toggle-right-panel-btn').click());

    // The title and a table cell are gone back to as well, with the caret where it was.
    await at('page-title-input').click();
    await key('Control+Shift+f');
    await key('Escape');
    await expect.poll(focused).toBe('page-title-input');
    await page.getByText('cell', { exact: true }).click();
    await expect.poll(focused).toMatch(/^table-cell-input-/);
    await page.waitForTimeout(500); // the click's own caret settles
    await key('ArrowRight');
    const caret = () => page.evaluate(() => document.activeElement.selectionStart);
    const before = await caret();
    await key('Control+Shift+f');
    await expect.poll(focused).toBe('search-query-input');
    await key('Escape');
    await expect.poll(focused).toMatch(/^table-cell-input-/);
    assert.equal(await caret(), before, 'the caret of the cell stays where it was');
    await page.keyboard.type('1');
    await expect(page.getByText(`${'cell'.slice(0, before)}1${'cell'.slice(before)}`, { exact: true }).first()).toBeVisible();

    // A field the menu itself opens keeps the focus, and hands it back when it closes.
    await body();
    await at('image-card').click({ button: 'right' });
    await at('img-menu-caption').click();
    await expect(at('image-caption-input')).toBeVisible();
    await page.waitForTimeout(300);
    assert.equal(await focused(), 'image-caption-input', 'the menu leaves the caption field alone');
    await key('Enter');
    await expect(at('image-caption-input')).toHaveCount(0);
    await expect.poll(focused).toBe(sink);

    // Leaving on purpose stays left: a click in the page margin, another page.
    for (const y of [200, 600]) { // beside a block, and below them all
      await body();
      await page.mouse.click(320, y);
      await expect.poll(focused).toBe(null);
      await at('ed-star').click();
      await page.waitForTimeout(300);
      assert.equal(await focused(), null, `a click in the margin (y=${y}) ends the writing`);
    }
    await body();
    await open('Focus B');
    await expect(at('block-text-0').getByText('body of Focus B')).toBeVisible();
    await key('Control+Shift+f');
    await key('Escape');
    await page.waitForTimeout(300);
    assert.equal(await focused(), null, 'another page has no caret yet');
  } finally {
    await ctx.close();
  }
}
