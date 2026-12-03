import { expect } from '@playwright/test';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { launchBrowser } from './browser.mjs';
import { windowsClient } from './extension_timeline_native.mjs';

// Use a disposable workspace on the instance under test.
const accountPath = process.argv[2];
const account = accountPath ? JSON.parse(await readFile(accountPath, 'utf8')) : {
  base: process.env.MICA_E2E_BASE, email: process.env.MICA_E2E_EMAIL,
  password: process.env.MICA_E2E_PASSWORD, workspace: process.env.MICA_E2E_WORKSPACE,
};
const {base, email, password} = account;
assert(base && email && password, 'Provide a test account and Mica base URL');
const auth = await fetch(base + '/api/auth/login', {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify({ email, password }),
});
assert(auth.ok);
const { access_token } = await auth.json();
let workspace = account.workspace;
if (!workspace) {
  const workspaces = await fetch(base + '/api/workspaces', {
    headers: {Authorization: 'Bearer ' + access_token},
  });
  assert(workspaces.ok, 'workspace lookup HTTP ' + workspaces.status);
  const list = await workspaces.json();
  workspace = (Array.isArray(list) ? list : list.workspaces)?.[0]?.id;
}
assert(workspace, 'The test account needs an existing workspace');
const name = 'Timeline ' + Date.now();
// With a native Rust lib-test executable both clients edit the same CRDT page.
const nativeExecutable = process.argv[3];
const sample = nativeExecutable
  ? '```mica-example-timeline-events\n2030-01-01 | 春季书会\n```'
  : await readFile(
      new URL('../examples/extensions/timeline-preview.md', import.meta.url),
      'utf8'
    );
const result = await fetch(
  base + '/api/workspaces/' + workspace + '/documents/import/markdown',
  {
    method: 'POST',
    headers: {
      Authorization: 'Bearer ' + access_token,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({ name, markdown: sample }),
  }
);
assert(result.ok, 'timeline fixture import HTTP ' + result.status);
const { view } = await result.json();
let browser, native;
try {
  if (nativeExecutable)
    native = await windowsClient(nativeExecutable, process.argv[2], name);
  browser = await launchBrowser();
  const context = await browser.newContext({
    locale: 'zh-CN',
    viewport: { width: 1280, height: 850 },
  });
  const page = await context.newPage(),
    id = (s) => page.getByTestId(s);
  const check = expect.configure({ timeout: 12000 });
  await page.goto(base);
  await id('world-auth-email').locator('input').fill(email);
  await id('world-auth-password').locator('input').fill(password);
  await id('world-auth-submit').click();
  await page
    .getByTestId(/^sidebar-row-\d+$/)
    .filter({ hasText: name })
    .click();
  await check(id('code-block-editor')).toBeVisible();
  await id('open-settings-btn').click();
  await id('settings-tab-extensions').click();
  const picker = page.waitForEvent('filechooser');
  await id('extension-import').click();
  await (
    await picker
  ).setFiles(
    fileURLToPath(
      new URL('../examples/extensions/timeline.micaext', import.meta.url)
    )
  );
  await id('extension-toggle-example.timeline').click();
  await check(page.getByText('example.timeline · 已启用')).toBeVisible();
  await id('settings-close-btn').click();
  // v1 runs guests on Windows. A Web collaborator edits the original fence
  // even with the same package installed and enabled on this device.
  const cell = id('extension-renderer-cell'),
    code = id('code-block-editor');
  await check(cell).toHaveCount(0);
  const original = native ? '2030-01-01 | 春季书会' : '2026-12-04 | 确定书目';
  const suffix = native ? '确认' : '修订';
  await check(code).toContainText(original);
  await native?.waitForPreview();
  await code.click();
  await page.keyboard.press('End');
  await page.keyboard.insertText(suffix);
  await check(code).toContainText(suffix);
  await native?.waitForUpdate();
  await id('open-settings-btn').click();
  await id('settings-tab-extensions').click();
  await id('extension-remove-example.timeline').click();
  await id('extension-uninstall-keep').click();
  await id('settings-close-btn').click();
  await check(cell).toHaveCount(0);
  await check(code).toContainText(suffix);
  if (native)
    console.log(
      'PASS Windows rendered the live Web edit and preserved it after uninstall'
    );
  console.log(
    'PASS Web timeline source editing with enabled package and after uninstall'
  );
} finally {
  await native?.close();
  await browser?.close();
  const cleanup = await fetch(
    base + '/api/workspaces/' + workspace + '/views/' + view.id,
    { method: 'DELETE', headers: { Authorization: 'Bearer ' + access_token } }
  );
  assert(cleanup.ok, 'timeline test page cleanup HTTP ' + cleanup.status);
}
