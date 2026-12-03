import { expect } from '@playwright/test';
import { mkdir, readFile } from 'node:fs/promises';
import { resolve, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { launchBrowser } from './browser.mjs';

// Run against a Mica test instance with a workspace account.
// node e2e/extension_themes.mjs <account.json> [screenshots-directory]
const [accountPath, captureDir] = process.argv.slice(2);
const { base, email, password } = accountPath
  ? JSON.parse(await readFile(accountPath, 'utf8'))
  : {
      base: process.env.MICA_E2E_BASE,
      email: process.env.MICA_E2E_EMAIL,
      password: process.env.MICA_E2E_PASSWORD,
    };
if (!base || !email || !password)
  throw new Error('Provide a test account and Mica base URL');
if (captureDir) await mkdir(captureDir, { recursive: true });
const browser = await launchBrowser();
const ctx = await browser.newContext({
  viewport: { width: 1280, height: 850 },
  locale: 'zh-CN',
  colorScheme: 'light',
});
try {
  const page = await ctx.newPage(),
    id = (name) => page.getByTestId(name);
  const check = expect.configure({ timeout: 15000 });
  const paper = id('theme-preview-example.paper/paper'),
    contrast = id('theme-preview-example.paper/contrast');
  await page.goto(base);
  for (const [name, value] of [
    ['world-auth-email', email],
    ['world-auth-password', password],
  ]) {
    const host = id(name),
      input = host.locator('input, textarea').first();
    await host.waitFor({ timeout: 45000 });
    if (await input.count()) await input.fill(value);
    else {
      await host.click();
      await page.keyboard.press('Control+A');
      await page.keyboard.insertText(value);
    }
  }
  await id('world-auth-submit').click();
  const settings = async () => {
    await id('open-settings-btn').click();
    await id('settings-tab-appearance').click();
  };
  await settings();
  await id('settings-tab-extensions').click();
  const choose = page.waitForEvent('filechooser');
  await id('extension-import').click();
  await (
    await choose
  ).setFiles(
    fileURLToPath(
      new URL('../examples/extensions/paper.micaext', import.meta.url)
    )
  );
  await id('extension-toggle-example.paper').click();
  await expect(page.getByText('example.paper · 已启用')).toBeVisible();
  await id('settings-tab-appearance').click();
  const preview = id('settings-appearance-preview');
  const bg = () =>
    preview.evaluate((el) => getComputedStyle(el).backgroundColor);
  const initial = await bg();
  await paper.click();
  await check.poll(bg).toBe('rgb(248, 243, 231)');
  await id('theme-apply').click();
  await contrast.click();
  await check.poll(bg).toBe('rgb(255, 255, 255)');
  if (captureDir)
    await page.screenshot({
      path: join(resolve(captureDir), 'web-contrast.png'),
    });
  await id('theme-cancel').click();
  await check.poll(bg).toBe('rgb(248, 243, 231)');
  if (captureDir)
    await page.screenshot({ path: join(resolve(captureDir), 'web-paper.png') });
  await page.reload();
  await settings();
  await check.poll(bg).toBe('rgb(248, 243, 231)');
  await id('theme-default').click();
  await check.poll(bg).toBe(initial);
  await paper.click();
  await id('theme-apply').click();
  await id('settings-tab-extensions').click();
  await id('extension-remove-example.paper').click();
  await id('extension-uninstall-keep').click();
  await id('settings-tab-appearance').click();
  await check(paper).toHaveCount(0);
  await check.poll(bg).toBe(initial);
  console.log(
    'PASS Web theme settings, real import, live colors, cancel, restart, restore and uninstall'
  );
} finally {
  await browser.close();
}
