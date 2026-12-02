import assert from 'node:assert/strict';
import { expect } from '@playwright/test';
import { verifyWordExport } from './word_export.mjs';

// Both fixtures are wider than a phone. The equation reproduces the reported
// two-socket, 64-core calculation including the Chinese labels at either end.
const markdown = [
  '```mermaid',
  'flowchart LR',
  'A[Application] --> B[Request validation] --> C[Workspace permissions] --> D[Document processor] --> E[Persistent storage] --> F[Web notification]',
  '```',
  '',
  '$$',
  String.raw`2\,\text{颗 CPU}\times 64\,\text{个物理核心}\times 2\,\text{（超线程）}=256\,\text{个逻辑核心}`,
  '$$',
].join('\n');

async function openFixture(page, title, narrow) {
  const row = page.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: title });
  if (narrow && !(await row.isVisible())) await page.getByTestId('toggle-sidebar-btn').tap();
  await row.click();
  await page.getByTestId('mermaid-preview-btn').waitFor({ state: 'visible' });
}

async function measureGraphic(image, frame, label) {
  // NSH mounts an <img> backed by the rendered SVG. Waiting for decode rejects
  // broken images and distinguishes the real renderer from the source fallback.
  await image.waitFor({ state: 'visible' });
  const natural = await image.evaluate(async img => {
    await img.decode();
    return [img.naturalWidth, img.naturalHeight];
  });
  assert(natural.every(n => n > 0), `${label}: undecodable graphic`);
  const bounds = await image.boundingBox();
  const container = await frame.boundingBox();
  assert(bounds && container && bounds.width > 1 && bounds.height > 1, `${label}: empty graphic`);
  const viewport = await image.page().evaluate(() => document.documentElement.clientWidth);
  assert(bounds.x >= Math.max(0, container.x) - 1 &&
    bounds.x + bounds.width <= Math.min(viewport, container.x + container.width) + 1,
    `${label}: graphic x=${bounds.x} width=${bounds.width}, frame x=${container.x} width=${container.width}, viewport=${viewport}`);
  assert(bounds.y >= container.y - 1 && bounds.y + bounds.height <= container.y + container.height + 1,
    `${label}: graphic height ${bounds.height} clipped by frame height ${container.height}`);
  return bounds;
}

async function checkLightbox(page, kind, cdp) {
  const activate = button => cdp ? button.tap() : button.click();
  const trigger = kind === 'mermaid' ? 'mermaid-preview-btn' : 'math-zoom-btn';
  await activate(page.getByTestId(trigger));
  const modal = page.getByTestId('mica-lightbox-modal');
  const image = modal.getByTestId('lightbox-graphic-image').locator('img');
  const stage = modal.getByTestId('lightbox-pan-stage');
  const initial = await measureGraphic(image, stage, `${kind} lightbox`);
  await activate(modal.getByTestId('lightbox-zoom-in'));
  await expect.poll(async () => (await image.boundingBox())?.width ?? 0).toBeGreaterThan(initial.width * 1.1);
  await activate(modal.getByTestId('lightbox-zoom-reset'));
  await expect.poll(async () => Math.abs(((await image.boundingBox())?.width ?? 0) - initial.width)).toBeLessThanOrEqual(1);
  if (cdp) {
    const box = await stage.boundingBox();
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    for (const distance of [22, 30, 40, 50]) {
      await cdp.send('Input.dispatchTouchEvent', {
        type: distance === 22 ? 'touchStart' : 'touchMove',
        touchPoints: [{ id: 1, x: x - distance, y }, { id: 2, x: x + distance, y }],
      });
    }
    await cdp.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
    await expect.poll(async () => (await image.boundingBox())?.width ?? 0).toBeGreaterThan(initial.width * 1.1);
  }
  await activate(modal.getByTestId('lightbox-close-btn'));
  await expect(modal).toBeHidden();
}

export async function verifyResponsiveGraphics(desktop, opts, headers, signInOnPage) {
  const response = await fetch(`${opts.base}/api/workspaces`, { headers });
  assert(response.ok, `list graphic test workspaces: HTTP ${response.status}`);
  const { workspaces: [workspace] } = await response.json();
  const title = `Graphic sizing ${Date.now()}`;
  const imported = await fetch(`${opts.base}/api/workspaces/${workspace.id}/documents/import/markdown`, {
    method: 'POST', headers, body: JSON.stringify({ name: title, markdown }),
  });
  assert(imported.ok, `import graphic fixtures: HTTP ${imported.status}`);
  await desktop.reload();
  await openFixture(desktop, title, false);

  const mobile = await desktop.context().browser().newContext({
    viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true,
  });
  try {
    const phone = await mobile.newPage();
    const cdp = await mobile.newCDPSession(phone);
    await signInOnPage(phone, opts.base, opts.email, opts.password);
    await openFixture(phone, title, true);
    for (const kind of ['mermaid', 'math']) {
      const preview = p => p.getByTestId(`${kind}-preview-btn`);
      const wide = await measureGraphic(preview(desktop).locator('img'), preview(desktop), `desktop ${kind}`);
      const narrow = await measureGraphic(preview(phone).locator('img'), preview(phone), `mobile ${kind}`);
      assert(wide.width > narrow.width * 1.25,
        `${kind}: wider desktop row should use more space than mobile (${wide.width} vs ${narrow.width})`);
      await checkLightbox(desktop, kind);
      await checkLightbox(phone, kind, cdp);
      console.log(`    ${kind}: desktop ${wide.width}px, mobile ${narrow.width}px; zoom, reset and pinch passed.`);
    }
    await desktop.getByTestId('math-preview-btn').click();
    await expect(desktop.getByTestId('math-latex-input')).toBeVisible();
    await verifyWordExport(phone, opts.base, headers, workspace.id);
  } finally {
    await mobile.close();
  }
}
