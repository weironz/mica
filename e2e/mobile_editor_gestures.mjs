import assert from 'node:assert/strict';

async function scrollWithoutIme(page, cdp, drag, target) {
  await target.evaluate((el) => el.scrollIntoView({ block: 'center' }));
  await target.tap({ trial: true });

  // Record even transient IME focus while the finger moves, including inputs
  // unmounted again before release. The actual mobile OS keyboard is outside CDP.
  const probe = await target.evaluateHandle((el) => {
    const state = { inputs: [], scroller: null, hitTarget: false };
    const intended = el.closest('[data-testid]') ?? el;
    state.onDown = (e) => { state.hitTarget = intended.contains(e.target); };
    document.addEventListener('pointerdown', state.onDown, { capture: true, once: true });
    for (let node = el.parentElement; node; node = node.parentElement) {
      if (/auto|scroll/.test(getComputedStyle(node).overflowY) && node.scrollHeight > node.clientHeight + 50) {
        state.scroller = node;
        break;
      }
    }
    document.activeElement?.blur();
    state.onFocus = (e) => {
      if (e.target.matches('input,textarea,[contenteditable="true"]')) state.inputs.push(e.target.tagName);
    };
    document.addEventListener('focusin', state.onFocus, true);
    return state;
  });
  try {
    const start = await probe.evaluate((p) => p.scroller?.scrollTop);
    assert.equal(typeof start, 'number', 'expected a scrollable editor around the touch target');
    const box = await target.boundingBox();
    await drag(cdp, box.x + box.width / 2, box.y + box.height / 2, box.x + box.width / 2, box.y + box.height / 2 - 110);
    await page.waitForFunction(({ p, start }) => p.scroller.scrollTop > start + 20, { p: probe, start });
    assert.ok(await probe.evaluate((p) => p.hitTarget), 'the touch must start on the intended editor surface');
    assert.deepEqual(await probe.evaluate((p) => p.inputs), [], 'a reading swipe must never focus the IME');
  } finally {
    await probe.evaluate((p) => {
      document.removeEventListener('pointerdown', p.onDown, true);
      document.removeEventListener('focusin', p.onFocus, true);
    });
    await probe.dispose();
  }
}

export async function mobileEditorGestures(page, cdp, drag) {
  const failures = [];
  const onError = (err) => failures.push(String(err));
  const onConsole = (msg) => {
    if (/nsh panicked|owner was disposed/i.test(msg.text())) failures.push(msg.text());
  };
  page.on('pageerror', onError);
  page.on('console', onConsole);
  try {
    const text = [
      'Mobile gesture fixture',
      '| Left | Right |\n| --- | --- |\n| Swipe cell | Value |',
      ...Array.from({ length: 24 }, (_, i) => i === 12 ? '---' : `Scroll paragraph ${i}`),
    ].join('\n\n');
    await page.getByTestId('editor-bottom-append-zone').click();
    await page.evaluate((markdown) => navigator.clipboard.writeText(markdown), text);
    await page.keyboard.press('Control+v');
    const table = page.getByTestId('node-view-table').last();
    const cell = table.locator('[data-testid^="table-cell-"][data-testid$="-1-0"]').first();
    await cell.waitFor();
    await scrollWithoutIme(page, cdp, drag, page.getByText('Scroll paragraph 4', { exact: true }));
    await scrollWithoutIme(page, cdp, drag, page.getByTestId('node-view-divider').last());
    await scrollWithoutIme(page, cdp, drag, cell);

    await table.locator('[data-testid^="table-cell-"][data-testid$="-1-1"]').first().tap();
    await page.waitForFunction(() => document.activeElement?.closest('[data-testid^="table-cell-input-"]'));
    const divider = table.locator('[data-testid^="table-col-resize-"][data-testid$="-1"]').first();
    for (const delta of [35, -20]) {
      await divider.evaluate((el) => el.scrollIntoView({ block: 'center' }));
      const before = (await cell.boundingBox()).width;
      const handle = await divider.boundingBox();
      const x = handle.x + handle.width / 2;
      const y = handle.y + handle.height / 2;
      await drag(cdp, x, y, x + delta, y);
      await page.waitForFunction(({ id, before, delta }) => {
        const width = document.querySelector(`[data-testid="${id}"]`)?.getBoundingClientRect().width;
        return (width - before) * Math.sign(delta) > 8;
      }, { id: await cell.getAttribute('data-testid'), before, delta });
      assert.deepEqual(failures, [], 'releasing a touch divider must leave a live table');
    }
    console.log('    Mobile touch: prose, divider and cell swipes scrolled without IME focus; a tap focused the cell and both column resizes persisted.');
  } finally {
    page.off('pageerror', onError);
    page.off('console', onConsole);
  }
}
