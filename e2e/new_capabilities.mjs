import { expect } from '@playwright/test';

async function fillNshInput(page, testId, value) {
  const host = page.locator(`[data-testid="${testId}"]`);
  await host.waitFor({ state: 'visible', timeout: 15000 });
  const field = host.locator('input, textarea').first();
  if ((await field.count()) > 0) {
    await field.click();
    await field.fill(value);
  } else {
    await host.click();
    await page.keyboard.press('Control+A');
    await page.keyboard.type(value);
  }
}

/**
 * End-to-end black-box Playwright verification of Mica's new product
 * capabilities running in real Chromium WebAssembly against live Postgres +
 * mica-api-server:
 *   1. Split View (open right pane, Phase 3 WYSIWYG rich editor toggle, close).
 *   2. Page Templates gallery (apply built-in 会议纪要 template).
 *   3. Structured Database Views Phase 1 + Phase 2:
 *      Table view -> create structured record (`#任务`) -> per-folder remembered
 *      default view -> Table inline Date edit -> Kanban Board columns -> Gallery.
 *   4. Global `#Tags` sidebar panel -> Tag Aggregation view -> Knowledge Graph
 *      filtered and colored by `#tag`.
 *   5. Global Command Palette (`Ctrl+K`) -> Workspace AI Knowledge Q&A modal ->
 *      grounded citation answer with clickable source chip jumping to the page.
 */
export async function verifyNewCapabilities(browser, opts, signInOnPage) {
  const ctx = await browser.newContext({
    viewport: { width: 1280, height: 820 },
    permissions: ['clipboard-read', 'clipboard-write'],
  });
  const page = await ctx.newPage();

  try {
    await signInOnPage(page, opts.base, opts.email, opts.password);

    // 1. Split View + Phase 3 WYSIWYG rich editor toggle.
    await expect(page.getByTestId('toggle-split-pane-btn')).toBeVisible({ timeout: 15000 });
    await page.getByTestId('toggle-split-pane-btn').click();
    await expect(page.getByTestId('split-right-pane')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('split-pane-tab-strip')).toBeVisible();
    await expect(page.getByTestId('split-tab-0')).toBeVisible();

    await page.getByTestId('split-pane-rich-toggle-btn').click();
    await expect(page.getByTestId('split-ed-root')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('split-tab-close-0').click();
    await expect(page.getByTestId('split-right-pane')).toHaveCount(0, { timeout: 10000 });

    // 2. Page Templates gallery (from Account Menu) -> apply built-in `会议纪要`.
    await page.getByTestId('account-menu-btn').click();
    await expect(page.getByTestId('account-menu-templates-btn')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('account-menu-templates-btn').click();
    await expect(page.getByTestId('template-picker-modal')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('template-apply-btn').click();
    await expect(page.getByTestId('template-picker-modal')).toHaveCount(0, { timeout: 10000 });
    await expect(page.locator('.nsh-run', { hasText: '行动项（Action Items）' }).first()).toBeVisible({
      timeout: 15000,
    });

    // 3. Structured Database Views Phase 1 + Phase 2.
    await page.getByTestId('ed-breadcrumb-root').click();
    await expect(page.getByTestId('overview-mode-db-table')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('overview-mode-db-table').click();
    await expect(page.getByTestId('db-table-view')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('db-new-record-btn').click();

    // Newly created structured record seeds `#任务`, while left sidebar stays clean (no inline tags cloud).
    await expect(page.getByTestId('page-title-input')).toBeVisible({ timeout: 15000 });
    await expect(page.getByTestId('sidebar-tags-section')).toHaveCount(0);

    // Return to root overview -> remembered per-folder default view automatically opens Table!
    await page.getByTestId('ed-breadcrumb-root').click();
    await expect(page.getByTestId('db-table-view')).toBeVisible({ timeout: 10000 });

    // Inline edit Date cell (`db-row-date-0` -> `db-inline-cell-input` -> Enter).
    await page.getByTestId('db-row-date-0').click();
    await fillNshInput(page, 'db-inline-cell-input', '2026-08-15');
    await page.keyboard.press('Enter');
    await expect(page.locator('.nsh-run', { hasText: '2026-08-15' }).first()).toBeVisible({ timeout: 10000 });

    // Switch to Kanban Board & Gallery views.
    await page.getByTestId('overview-mode-db-board').click();
    await expect(page.getByTestId('db-board-view')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('db-board-col-0')).toBeVisible();
    await expect(page.getByTestId('db-board-col-1')).toBeVisible();
    await expect(page.getByTestId('db-board-col-2')).toBeVisible();

    await page.getByTestId('overview-mode-db-gallery').click();
    await expect(page.getByTestId('db-gallery-view')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('db-gallery-card-0')).toBeVisible();

    // 4. Global `#Tags` Aggregation (via Command Palette) + Knowledge Graph Tag Filter & Coloring.
    await page.keyboard.press('Control+Shift+k');
    await expect(page.getByTestId('command-palette-modal')).toBeVisible({ timeout: 10000 });
    await fillNshInput(page, 'command-palette-input', '标签');
    await expect(page.getByTestId('cmd-palette-item-cmd-tags')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('cmd-palette-item-cmd-tags').click();
    await expect(page.getByTestId('tag-aggregate-pane')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('tag-filter-chip-0')).toBeVisible();
    await page.getByTestId('tag-filter-chip-0').click();
    await expect(page.getByTestId('tag-doc-row-0')).toBeVisible();
    await page.getByTestId('tag-open-graph-btn').click();
    await expect(page.getByTestId('graph-dialog')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('graph-tag-filter-bar')).toBeVisible();
    await expect(page.getByTestId('graph-color-by-tag-toggle')).toBeVisible();
    await expect(page.getByTestId('graph-canvas')).toBeVisible();
    await page.getByTestId('graph-dialog-close').click();
    await expect(page.getByTestId('graph-dialog')).toHaveCount(0, { timeout: 10000 });

    // 5. Global Command Palette (`Ctrl+Shift+K` / `Ctrl+K`) -> Workspace AI Q&A with clickable citations.
    await page.keyboard.press('Control+Shift+k');
    await expect(page.getByTestId('command-palette-modal')).toBeVisible({ timeout: 10000 });
    await fillNshInput(page, 'command-palette-input', '问答');
    await expect(page.getByTestId('cmd-palette-item-cmd-ai-qa')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('cmd-palette-item-cmd-ai-qa').click();
    await expect(page.getByTestId('command-palette-modal')).toHaveCount(0, { timeout: 10000 });
    await expect(page.getByTestId('workspace-ai-qa-modal')).toBeVisible({ timeout: 10000 });
    await expect(page.getByTestId('ai-qa-scope-workspace')).toBeVisible();
    await expect(page.getByTestId('ai-qa-scope-folder')).toBeVisible();

    await fillNshInput(page, 'ai-qa-input', '行动项');
    await page.getByTestId('ai-qa-submit-btn').click();
    await expect(page.getByTestId('ai-qa-turn-0')).toBeVisible({ timeout: 15000 });
    await expect(page.getByTestId('ai-qa-source-0-0')).toBeVisible({ timeout: 10000 });
    await page.getByTestId('ai-qa-source-0-0').click();
    await expect(page.getByTestId('workspace-ai-qa-modal')).toHaveCount(0, { timeout: 10000 });
    await expect(page.locator('.nsh-run', { hasText: '行动项（Action Items）' }).first()).toBeVisible({
      timeout: 15000,
    });
  } finally {
    await ctx.close();
  }
}
