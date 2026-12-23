import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * Keys that a browser's text field keeps to itself still reach the app:
 *   1. The split pane's rich editor moves, selects, deletes, formats and undoes from the keyboard.
 *   2. Up / Down choose a search result.
 *   3. Escape closes the template library and drops an unsaved table cell.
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
  for (const name of ['Keys A', 'Keys B', 'Keys C']) {
    await call(`/workspaces/${ws.id}/documents/import/markdown`, 'POST', {
      name, markdown: 'first line\n\nabcdef ghi\n\nthird line',
    });
  }

  const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await ctx.newPage();
  const at = id => page.getByTestId(id);
  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);
    await at('workspace-switcher-btn').click();
    await at(/^workspace-item-\d+$/).filter({ hasText: ws.name }).click();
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
    await at('toggle-split-pane-btn').click();
    await expect(pane).toHaveCount(0);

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
  } finally {
    await ctx.close();
    await fetch(`${opts.base}/api/workspaces/${ws.id}`, { method: 'DELETE', headers });
  }
}
