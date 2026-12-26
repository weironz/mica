import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

/**
 * Key continuity of an encrypted workspace (`e2ee_v1`), each step in browsers
 * that start with nothing but the account:
 *   1. Two rotations, then a new browser with only the newest recovery code
 *      reads text written before the first one.
 *   2. Pairing: both ends show the same code and the new browser reads the same
 *      text; a rejected pairing leaves the new browser locked.
 *   3. The account backup code alone restores the identity and unlocks; a wrong
 *      code does not, and the registered identity is not replaced meanwhile.
 *   4. A manual lock holds although the identity could open the workspace again.
 *
 * Granting keys to members is covered below the browser (the server does not
 * accept invitations to encrypted workspaces yet).
 */

async function fill(page, testId, value) {
  const field = page.getByTestId(testId).locator('input, textarea').first();
  await field.waitFor({ state: 'visible', timeout: 15000 });
  await field.click();
  await field.fill(value);
}

const text = async (page, testId, timeout = 30000) => {
  const node = page.getByTestId(testId).first();
  await expect(node).toBeVisible({ timeout });
  return (await node.innerText()).trim();
};

export async function verifyE2eeKeyContinuity(browser, opts, headers, signInOnPage) {
  const stamp = String(Date.now()).slice(-6);
  const wsName = `密钥延续-${stamp}`;
  const title = `第一页-${stamp}`;
  const body = `轮换之前写下的正文-${stamp}`;
  const contexts = [];
  const api = async (path, init = {}) => {
    const resp = await fetch(`${opts.base}${path}`, { headers, ...init });
    assert(resp.ok, `${init.method || 'GET'} ${path} failed: HTTP ${resp.status} ${await resp.clone().text()}`);
    return resp.status === 204 ? null : resp.json();
  };

  const freshBrowser = async () => {
    const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    contexts.push(ctx);
    const page = await ctx.newPage();
    await signInOnPage(page, opts.base, opts.email, opts.password);
    return page;
  };
  // Still locked, so its name is not known to this browser.
  const openLocked = async (page) => {
    if (!(await page.getByTestId('e2ee-locked-pane').isVisible().catch(() => false))) {
      await page.getByTestId('workspace-switcher-btn').click();
      await page.getByTestId(/^workspace-item-\d+$/).filter({ hasText: '🔒' }).last().click();
    }
    await expect(page.getByTestId('e2ee-locked-pane')).toBeVisible({ timeout: 15000 });
  };
  const readsOldText = async (page) => {
    await expect(page.getByTestId('e2ee-locked-pane')).toHaveCount(0, { timeout: 40000 });
    await expect(page.getByTestId('workspace-switcher-btn')).toContainText(wsName, { timeout: 15000 });
    await page.getByText(title).first().click();
    await expect(page.getByText(body).first()).toBeVisible({ timeout: 20000 });
  };
  const openSettings = async (page) => {
    if (!(await page.getByTestId('e2ee-workspace-settings-section').isVisible().catch(() => false))) {
      await page.getByTestId('open-ws-settings-btn').click();
    }
    await expect(page.getByTestId('e2ee-workspace-settings-section')).toBeVisible({ timeout: 10000 });
  };
  const press = async (page, testId) => {
    const node = page.getByTestId(testId).first();
    await node.scrollIntoViewIfNeeded();
    await node.click();
  };
  const epoch = async () => (await api(`/api/workspaces/${wsId}/e2ee/key-info`)).key_epoch;
  const identity = () => api(`/api/e2ee/users/${myId}/identity`);

  let wsId = null;
  const me = await api('/api/auth/me');
  const myId = me.user?.id || me.id;

  try {
    // Write a page under the first key.
    const alice = await freshBrowser();
    const aliceFrames = [];
    alice.on('websocket', (socket) => {
      const record = ({ payload }) => {
        try {
          const parsed = JSON.parse(String(payload));
          if (parsed && parsed.type) aliceFrames.push(parsed.type);
        } catch {}
      };
      socket.on('framereceived', record);
    });
    await alice.getByTestId('workspace-switcher-btn').click();
    await alice.getByTestId('ws-create-trigger').click();
    await fill(alice, 'ws-create-input', wsName);
    await press(alice, 'ws-create-e2ee-toggle');
    await press(alice, 'ws-create-confirm');
    await press(alice, 'e2ee-create-next');
    const firstCode = await text(alice, 'e2ee-recovery-code-display');
    await press(alice, 'e2ee-recovery-saved-checkbox');
    const [created] = await Promise.all([
      alice.waitForResponse((r) => new URL(r.url()).pathname === '/api/workspaces/e2ee'),
      press(alice, 'e2ee-create-confirm'),
    ]);
    wsId = (await created.json()).workspace.id;
    await expect(alice.getByTestId('e2ee-create-modal')).toHaveCount(0, { timeout: 15000 });
    await Promise.all([
      alice.waitForResponse(
        (r) =>
          r.request().method() === 'POST' &&
          new URL(r.url()).pathname === `/api/workspaces/${wsId}/documents`,
        { timeout: 15000 },
      ),
      alice.keyboard.press('Control+N'),
    ]);
    await Promise.all([
      alice.waitForResponse(
        (r) =>
          r.request().method() === 'PATCH' &&
          new URL(r.url()).pathname.startsWith(`/api/workspaces/${wsId}/views/`),
        { timeout: 15000 },
      ),
      fill(alice, 'page-title-input', title),
    ]);
    const row = alice.getByTestId('block-row-0');
    await (await row.isVisible().catch(() => false) ? row : alice.getByTestId('editor-bottom-append-zone')).click();
    await alice.keyboard.type(body, { delay: 15 });
    await expect(alice.getByTestId('ed-sync-status-synced')).toBeVisible({ timeout: 20000 });
    await expect
      .poll(() => aliceFrames.includes('e2ee.ack'), { timeout: 15000 })
      .toBe(true);

    // 1. Rotate twice, then start over with the newest recovery code only.
    let code = firstCode;
    for (const next of [2, 3]) {
      await openSettings(alice);
      await press(alice, 'e2ee-rotate-epoch-btn');
      await expect.poll(epoch, { timeout: 30000 }).toBe(next);
      await expect(alice.getByText(`✓ 已轮换至 Key Epoch v${next}`)).toBeVisible({ timeout: 15000 });
      const shown = await text(alice, 'e2ee-rotated-recovery-display');
      assert.notEqual(shown, code, 'a rotation comes with a new recovery code');
      code = shown;
    }
    const byCode = await freshBrowser();
    await openLocked(byCode);
    await fill(byCode, 'e2ee-unlock-recovery-input', firstCode);
    await press(byCode, 'e2ee-unlock-submit');
    await expect(byCode.getByTestId('e2ee-unlock-error')).toBeVisible({ timeout: 30000 });
    await fill(byCode, 'e2ee-unlock-recovery-input', code);
    await press(byCode, 'e2ee-unlock-submit');
    await readsOldText(byCode);
    console.log('    new browser with the newest recovery code reads text from two rotations ago');

    // 2. Pair another browser: first rejected, then approved.
    const paired = await freshBrowser();
    await openLocked(paired);
    await press(paired, 'e2ee-unlock-tab-pairing');
    for (const verdict of ['reject', 'confirm']) {
      await press(paired, 'e2ee-start-pairing-btn');
      await expect(paired.getByTestId('e2ee-pairing-waiting')).toBeVisible({ timeout: 10000 });
      if (verdict === 'reject') {
        await openSettings(byCode);
        await press(byCode, 'e2ee-settings-pairings-btn');
      } else {
        await press(byCode, 'e2ee-approval-refresh-btn');
      }
      const here = await text(byCode, 'e2ee-approve-sas-code');
      assert.equal(await text(paired, 'e2ee-pairing-sas-code'), here, 'both ends must show the same code');
      await press(byCode, `e2ee-approve-${verdict}`);
      if (verdict === 'reject') {
        await expect(paired.getByTestId('e2ee-unlock-error')).toBeVisible({ timeout: 15000 });
        await expect(paired.getByTestId('e2ee-locked-pane')).toBeVisible();
      }
    }
    await readsOldText(paired);
    await byCode.getByTestId('e2ee-approval-close').click();
    console.log('    pairing shows one code on both ends; rejected stays locked, approved reads everything');

    // 3. A backup code keeps the identity: later browsers ask for it instead of
    //    registering their own.
    await openSettings(paired);
    if ((await identity()).durable) {
      // An earlier run on this instance left an identity with a lost backup code.
      await press(paired, 'e2ee-identity-reset-btn');
      await press(paired, 'e2ee-identity-reset-confirm');
      await expect.poll(async () => (await identity()).durable, { timeout: 15000 }).toBe(false);
    }
    await press(paired, 'e2ee-identity-create-backup');
    const backup = await text(paired, 'e2ee-identity-backup-code', 40000);
    const kept = await identity();
    assert.equal(kept.durable, true);
    await expect
      .poll(
        async () =>
          (await api(`/api/workspaces/${wsId}/e2ee/my-wraps`)).wraps.some(
            (w) => w.key_epoch === 3 && w.approval_tag_b64,
          ),
        { timeout: 15000 },
      )
      .toBe(true);
    const restored = await freshBrowser();
    await openLocked(restored);
    await fill(restored, 'e2ee-identity-restore-input', code);
    await press(restored, 'e2ee-identity-restore-btn');
    await expect(restored.getByText('备份码错误或已被更换，请检查后重试')).toBeVisible({ timeout: 40000 });
    await expect(restored.getByTestId('e2ee-locked-pane')).toBeVisible();
    assert.equal((await identity()).pk_x25519_b64, kept.pk_x25519_b64, 'the identity must not be replaced');
    await fill(restored, 'e2ee-identity-restore-input', backup);
    await press(restored, 'e2ee-identity-restore-btn');
    await readsOldText(restored);
    console.log('    the account backup code alone restores the identity and unlocks');

    // 4. A manual lock holds although the identity could open the workspace again.
    await openSettings(restored);
    await press(restored, 'e2ee-settings-lock-btn');
    await expect(restored.getByTestId('e2ee-locked-pane')).toBeVisible({ timeout: 10000 });
    await restored.waitForLoadState('networkidle').catch(() => {});
    await expect(restored.getByTestId('e2ee-locked-pane')).toBeVisible();
  } finally {
    for (const ctx of contexts) await ctx.close();
  }
}
