// Run with a disposable account on the built Mica Web app:
// MICA_E2E_BASE=... MICA_E2E_EMAIL=... MICA_E2E_PASSWORD=... node e2e/extension_templates.mjs
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { launchBrowser } from './browser.mjs';

const { MICA_E2E_BASE: base, MICA_E2E_EMAIL: email, MICA_E2E_PASSWORD: password } = process.env;
if (!base || !email || !password) throw new Error('Set MICA_E2E_BASE, MICA_E2E_EMAIL and MICA_E2E_PASSWORD');
const checkViewer = process.argv.includes('--viewer');
const viewerPage = process.env.MICA_E2E_READONLY_PAGE;
if (checkViewer && !viewerPage) throw new Error('Set MICA_E2E_READONLY_PAGE to a shared note in the viewer workspace');
const manifest = await readFile(new URL('../contracts/plugins/v1/workflow.toml', import.meta.url), 'utf8');
const markdown = Buffer.from('# {{书名}}');
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const bundle = JSON.stringify({
  manifest, manifest_sha256: sha(manifest), resources: {
    'templates/reading-note.md': { base64: markdown.toString('base64'), sha256: sha(markdown) }
  }
});

const browser = await launchBrowser();
try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 820 } });
  const id = value => page.getByTestId(value);
  const input = async (key, value) => {
    const host = id(key);
    await host.waitFor();
    const node = host.locator('input,textarea').first();
    if (await node.count()) await node.fill(value);
    else { await host.click(); await page.keyboard.press('Control+a'); await page.keyboard.insertText(value); }
  };
  await page.goto(base);
  await input('world-auth-email', email);
  await input('world-auth-password', password);
  await id('world-auth-submit').click();
  if (checkViewer) await page.getByText(viewerPage,{exact:true}).first().click();
  else await id('new-page-btn').click();
  await id('open-settings-btn').click();
  await id('settings-tab-extensions').click();
  const chooser = page.waitForEvent('filechooser');
  await id('extension-import').click();
  await (await chooser).setFiles({ name: 'reading.micaext', mimeType: 'application/json', buffer: Buffer.from(bundle) });
  await id('extension-toggle-example.reading').click();
  await id('extension-permissions-example.reading').click();
  await id('extension-grant-example.reading-insert-reading-note-editor.insert').click();
  await id('extension-revoke-example.reading-insert-reading-note-editor.insert').waitFor();
  await id('settings-close-btn').click();
  if (checkViewer) {
    const synced = id('ed-sync-status-synced');
    await synced.waitFor();
    const body = id('block-row-0');
    await body.click();
    await page.keyboard.press('Control+Shift+p');
    assert.equal(await id('extension-command-panel').count(), 0);
    await id('ed-more').click();
    await id('page-menu-reading-mode').waitFor();
    assert.equal(await id('page-extension-commands').count(), 0);
    console.log('PASS read-only workspace keeps granted editing commands out of the palette and page menu');
  } else {
    const row = id('block-row-0');
    await (await row.isVisible() ? row : id('editor-bottom-append-zone')).click();
    await page.keyboard.type('Original', {delay: 15});
    await page.locator('.nsh-run', { hasText: 'Original' }).first().waitFor();
    await page.keyboard.press('Control+Shift+p');
    const paletteCommand = id('ext-palette-example.reading-insert-reading-note');
    await paletteCommand.click();
    await input('template-field-书名', 'Cancelled');
    await id('command-cancel').click();
    assert.equal(await page.locator('.nsh-run', { hasText: 'Original' }).first().isVisible(), true);
    await id('ed-slash-open').click();
    await id('ext-slash-example.reading-insert-reading-note').click();
    await input('template-field-书名', 'Reading note');
    await id('template-insert').click();
    await id('template-insert').waitFor({ state: 'hidden' });
    await page.locator('.nsh-run', { hasText: 'Reading note' }).first().waitFor();
    await page.keyboard.press('Control+z');
    await page.locator('.nsh-run', { hasText: 'Reading note' }).first().waitFor({ state: 'hidden' });
    assert.equal(await page.locator('.nsh-run', { hasText: 'Original' }).first().isVisible(), true);
    console.log('PASS Chrome settings install, workspace grant, command palette cancellation, slash insertion and undo');
  }
} finally {
  await browser.close();
}
