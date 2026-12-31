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
  // The shape of the diagram in issue 227: width to spare while its height was capped.
  '```mermaid',
  'flowchart LR',
  'subgraph up[上游数据源（写/同步）]', 'A[采购/工单/装机交付]', 'B["Agent / BMC / LLDP<br/>自动发现"]', 'C[云厂商 API / K8s API]', 'end',
  'D[("CMDB<br/>配置项 + 关系图谱<br/>(Single Source of Truth)")]',
  'subgraph down[下游消费系统（读/订阅）]', 'E["监控与告警<br/>(Prometheus SD / Alerting)"]', 'F["自动化与编排<br/>(Ansible / Terraform)"]',
  'G["安全与访问<br/>(堡垒机 / 权限审计)"]', 'H["故障定位与成本<br/>(影响面分析 / 账单分摊)"]', 'end',
  'A --> D', 'B --> D', 'C --> D', 'D --> E', 'D --> F', 'D -->|权限| G', 'D --> H',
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
  await page.getByTestId('mermaid-preview-btn').first().waitFor({ state: 'visible' });
}

async function setPageWidth(page, preset) {
  await page.getByTestId('open-settings-btn').click();
  await page.getByTestId('settings-tab-appearance').click();
  await page.getByTestId(`settings-page-width-${preset}`).click();
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('settings-tab-appearance')).toBeHidden();
}

// Issue 227: a white sheet on the grey card, and empty strips beside the diagram.
async function checkDiagramOnCard(page) {
  const viewport = page.viewportSize();
  await page.setViewportSize({ width: 1500, height: 900 });
  await setPageWidth(page, 'wide');
  const frame = page.getByTestId('mermaid-preview-btn').nth(1);
  const image = frame.locator('img');
  await expect.poll(async () => (await frame.boundingBox()).width).toBeGreaterThan(900);
  const bounds = await measureGraphic(image, frame, 'diagram on its card');
  const alpha = await image.evaluate(img => {
    const canvas = Object.assign(document.createElement('canvas'), { width: img.naturalWidth, height: img.naturalHeight });
    const context = canvas.getContext('2d');
    context.drawImage(img, 0, 0);
    return context.getImageData(1, 1, 1, 1).data[3];
  });
  const card = await frame.boundingBox();
  if (process.env.SHOT) await frame.screenshot({ path: process.env.SHOT });
  await setPageWidth(page, 'standard');
  await page.setViewportSize(viewport);
  const problems = [
    alpha !== 0 && `the diagram paints its own background (alpha ${alpha})`,
    bounds.width < card.width - 40 && `${Math.round(bounds.width)}px wide on a card of ${Math.round(card.width)}px`,
  ].filter(Boolean);
  assert.deepEqual(problems, []);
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
  await activate(page.getByTestId(trigger).first());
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
  await checkDiagramOnCard(desktop);

  const mobile = await desktop.context().browser().newContext({
    viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true,
  });
  try {
    const phone = await mobile.newPage();
    const cdp = await mobile.newCDPSession(phone);
    await signInOnPage(phone, opts.base, opts.email, opts.password);
    await openFixture(phone, title, true);
    for (const kind of ['mermaid', 'math']) {
      const preview = p => p.getByTestId(`${kind}-preview-btn`).first();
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
