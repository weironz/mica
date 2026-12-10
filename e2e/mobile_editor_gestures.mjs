import assert from 'node:assert/strict';

async function scrollWithoutIme(page, cdp, drag, target, { editing = false, slowUp = false } = {}) {
  await target.evaluate((el) => el.scrollIntoView({ block: 'center' }));
  await target.tap({ trial: true });

  // Record even transient IME focus while the finger moves, including inputs
  // unmounted again before release. The actual mobile OS keyboard is outside CDP.
  const probe = await target.evaluateHandle((el, editing) => {
    const intended = el.closest('[data-testid]') ?? el;
    const state = { inputs: [], scroller: null, intended: intended.dataset.testid, down: null };
    for (let node = el.parentElement; node; node = node.parentElement) {
      if (/auto|scroll/.test(getComputedStyle(node).overflowY) && node.scrollHeight > node.clientHeight + 50) {
        state.scroller = node;
        break;
      }
    }
    if (!editing) document.activeElement?.blur();
    state.startedEditing = intended.contains(document.activeElement) &&
      document.activeElement.matches('input,textarea,[contenteditable="true"]');
    state.onDown = (e) => {
      state.down = {
        hitTarget: intended.contains(e.target),
        hit: e.target.closest('[data-testid]')?.dataset.testid,
        x: e.clientX, y: e.clientY, top: state.scroller.scrollTop,
      };
    };
    document.addEventListener('pointerdown', state.onDown, { capture: true, once: true });
    state.onFocus = (e) => {
      if (e.target.matches('input,textarea,[contenteditable="true"]')) state.inputs.push(e.target.tagName);
    };
    document.addEventListener('focusin', state.onFocus, true);
    return state;
  }, editing);
  try {
    const before = await probe.evaluate((p) => ({
      intended: p.intended, top: p.scroller?.scrollTop, editing: p.startedEditing,
      max: p.scroller ? p.scroller.scrollHeight - p.scroller.clientHeight : 0,
    }));
    assert.ok(before.max > 20, `expected a scrollable editor: ${JSON.stringify(before)}`);
    assert.equal(before.editing, editing, 'expected the requested initial cell focus');
    const box = await target.boundingBox();
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    // Centering a target can land at either scroll limit. Pick a direction
    // with room for both the content and the finger to travel.
    const towardEnd = Math.min(before.max - before.top, y - 1);
    const towardStart = Math.min(before.top, page.viewportSize().height - y - 1);
    const direction = slowUp || towardEnd >= towardStart ? 1 : -1;
    const distance = Math.min(110, direction === 1 ? towardEnd : towardStart);
    assert.ok(distance > 40, `insufficient swipe room: ${JSON.stringify({ before, x, y, distance })}`);
    await drag(cdp, x, y, x, y - direction * distance, slowUp ? 32 : 8);
    const sample = () => probe.evaluate((p) => ({
      down: p.down, top: p.scroller.scrollTop, max: p.scroller.scrollHeight - p.scroller.clientHeight,
      inputs: p.inputs, stillEditing: document.activeElement.matches('input,textarea,[contenteditable="true"]'),
    }));
    const after = await sample();
    assert.ok(after.down?.hitTarget, `swipe missed: ${JSON.stringify({ before, after })}`);
    try {
      await page.waitForFunction(({ p, direction }) => direction * (p.scroller.scrollTop - p.down.top) > 20,
        { p: probe, direction }, { timeout: 3000 });
    } catch (cause) {
      throw new Error(`swipe did not scroll: ${JSON.stringify({ before, direction, distance, after: await sample() })}`, { cause });
    }
    const result = await sample();
    assert.deepEqual(result.inputs, [], `${before.intended}: a reading swipe must never focus the IME`);
    assert.equal(result.stillEditing, false, `${before.intended}: scrolling must dismiss the cell editor`);
    console.log(`    Touch ${before.intended}: scrollTop ${result.down.top} -> ${result.top} (max ${result.max}); started editing=${editing}, no IME focus after scroll.`);
  } finally {
    await probe.evaluate((p) => {
      document.removeEventListener('pointerdown', p.onDown, true);
      document.removeEventListener('focusin', p.onFocus, true);
    });
    await probe.dispose();
  }
}

async function doubleTapCellWord(page, cell, word) {
  await cell.evaluate((el) => el.scrollIntoView({ block: 'center' }));
  await cell.tap({ trial: true });
  // Aim at the first glyph of the actual word in the rich-text surface, even
  // when the cell wraps or uses a different platform font.
  const point = await cell.evaluate((el, word) => {
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const start = node.textContent.indexOf(word);
      if (start < 0) continue;
      const range = document.createRange();
      range.setStart(node, start);
      range.setEnd(node, start + 1);
      const rect = range.getBoundingClientRect();
      return { x: rect.x + rect.width * 0.25, y: rect.y + rect.height / 2 };
    }
    throw new Error(`missing visible word: ${word}`);
  }, word);
  const field = cell.locator('input,textarea');
  await page.touchscreen.tap(point.x, point.y);
  assert.ok(await field.evaluate((el) => document.activeElement === el), 'the first tap must focus the native cell input');
  await page.touchscreen.tap(point.x, point.y);
  await cell.getByTestId('mica-table-cell-selection-rect').first().waitFor({ timeout: 3000 });
  const selection = await field.evaluate((el) => ({
    focused: document.activeElement === el, text: el.value.slice(el.selectionStart, el.selectionEnd),
  }));
  assert.deepEqual(selection, { focused: true, text: word }, 'the highlighted word must also be selected for native editing');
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
      '| Left | Right |\n| --- | --- |\n| pre Orchid end | 前 中文 后 |',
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
    await scrollWithoutIme(page, cdp, drag, cell, { slowUp: true });
    await cell.tap();
    await scrollWithoutIme(page, cdp, drag, cell, { slowUp: true, editing: true });
    await doubleTapCellWord(page, cell, 'Orchid');
    const other = table.locator('[data-testid^="table-cell-"][data-testid$="-1-1"]').first();
    await doubleTapCellWord(page, other, '中文');
    const divider = table.locator('[data-testid^="table-col-resize-"][data-testid$="-1"]').first();
    await scrollWithoutIme(page, cdp, drag, divider);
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
