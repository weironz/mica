import assert from 'node:assert/strict';
import { expect } from '@playwright/test';

// Pick a real caret boundary in the rendered glyphs. Mica body text uses
// positioned spans, while the editable page name is a native input.
async function caretPoint(host, value, offset) {
  return host.evaluate((el, { value, offset }) => {
    const input = el.matches('input, textarea') ? el : el.querySelector('input, textarea');
    if (input) {
      if (input.value !== value) throw new Error('unexpected title in fixture');
      const style = getComputedStyle(input);
      const canvas = document.createElement('canvas').getContext('2d');
      canvas.font = [style.fontStyle, style.fontWeight, style.fontSize, style.fontFamily].join(' ');
      const rect = input.getBoundingClientRect();
      return {
        x: rect.x + input.clientLeft + parseFloat(style.paddingLeft) +
          canvas.measureText(value.slice(0, offset)).width - input.scrollLeft,
        y: rect.y + rect.height / 2,
      };
    }
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      if (walker.currentNode.textContent !== value) continue;
      const range = document.createRange();
      range.setStart(walker.currentNode, offset);
      range.collapse(true);
      const rect = range.getBoundingClientRect();
      return { x: rect.x, y: rect.y + rect.height / 2 };
    }
    throw new Error(`text not rendered: ${value}`);
  }, { value, offset });
}

async function dragAndCopy(page, start, end, marker, highlightRange) {
  await page.getByTestId('block-text-4').click();
  const titleHighlight = async () => {
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const box = await page.getByTestId('page-title-selection').evaluateAll(nodes => nodes[0]?.getBoundingClientRect().width ?? 0);
    return box > 0 && await page.getByTestId('page-title-selection').isVisible();
  };
  await page.evaluate(value => navigator.clipboard.writeText(value), marker);
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(end.x, end.y, { steps: 18 });
  const whileDragging = await titleHighlight();
  await page.mouse.up();
  // Moving again crosses the selection after the physical button was released.
  await page.mouse.move(start.x, start.y, { steps: 6 });
  const afterRelease = await titleHighlight();
  const formattingToolbar = await page.getByTestId('editor-bubble-menu').isVisible();
  const highlight = afterRelease ? await page.getByTestId('page-title-selection').boundingBox() : null;
  // The overlay's ends must align with actual glyphs in the native title
  // input, including selections starting near the end of a longer title.
  let edgeError = null;
  if (highlightRange && highlight) {
    const delta = [highlight.x - highlightRange[0], highlight.x + highlight.width - highlightRange[1]];
    if (delta.some(px => Math.abs(px) > 2)) edgeError = delta;
  }
  await page.keyboard.press('Control+C');
  try {
    await page.waitForFunction(value => navigator.clipboard.readText().then(s => s !== value),
      marker, { timeout: 3000 });
  } catch (e) {
    if (e.name !== 'TimeoutError') throw e;
  }
  const text = await page.evaluate(() => navigator.clipboard.readText());
  // The existing Web clipboard adapter emits Markdown prefixes for complete
  // heading blocks. Both representations carry the same selected characters.
  const lines = text.replaceAll('\r\n', '\n').split(/\n\n?/).map(line => line.replace(/^#{1,2} /, ''));
  return { whileDragging, afterRelease, formattingToolbar, edgeError, text: lines };
}

export async function verifyPageTitleDrag(page, base, headers) {
  const listed = await fetch(`${base}/api/workspaces`, { headers });
  assert(listed.ok, `list drag fixture workspaces: HTTP ${listed.status}`);
  const { workspaces: [workspace] } = await listed.json();
  const suffix = `KeepTitle ${Date.now()}`;
  const title = `X${suffix}`;
  const body = ['First paragraph', 'HeadingOne', 'HeadingTwo', 'BodyStop', 'Untouched paragraph'];
  const markdown = [body[0], `# ${body[1]}`, `## ${body[2]}`, body[3], body[4]].join('\n\n');
  const imported = await fetch(`${base}/api/workspaces/${workspace.id}/documents/import/markdown`, {
    method: 'POST', headers, body: JSON.stringify({ name: title, markdown }),
  });
  assert(imported.ok, `import page-title drag fixture: HTTP ${imported.status}`);
  await page.reload();
  await page.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: title }).click();
  await expect(page.getByTestId('block-text-3')).toHaveText(body[3]);

  for (const mode of ['editing', 'reading']) {
    if (mode === 'reading') {
      await page.getByTestId('ed-more').click();
      await page.getByTestId('page-menu-reading-mode').click();
      await expect(page.getByTestId('exit-reading-mode')).toBeVisible();
    }
    const lateOffset = title.length - 5;
    const [titlePoint, lateTitlePoint, titleEnd, firstHeading, secondHeading, tail] = await Promise.all([
      caretPoint(page.getByTestId('page-title-input'), title, title.indexOf(suffix)),
      caretPoint(page.getByTestId('page-title-input'), title, lateOffset),
      caretPoint(page.getByTestId('page-title-input'), title, title.length),
      caretPoint(page.getByTestId('block-text-1'), body[1], 0),
      caretPoint(page.getByTestId('block-text-2'), body[2], body[2].length),
      caretPoint(page.getByTestId('block-text-3'), body[3], body[3].length),
    ]);
    // End the drag in blank space on the same line. The following visible
    // paragraph stays outside the selection.
    secondHeading.x += 100;
    tail.x += 100;
    const expected = { whileDragging: true, afterRelease: true, formattingToolbar: false, edgeError: null, text: [suffix, ...body.slice(0, 4)] };
    const lateExpected = { ...expected, text: [title.slice(lateOffset), ...body.slice(0, 4)] };
    const range = [titlePoint.x, titleEnd.x];
    const lateRange = [lateTitlePoint.x, titleEnd.x];
    const actual = {
      headings: await dragAndCopy(page, firstHeading, secondHeading, 'before body heading drag'),
      bodyToTitle: await dragAndCopy(page, tail, titlePoint, 'before body to title drag', range),
      titleToBody: await dragAndCopy(page, titlePoint, tail, 'before title to body drag', range),
      lateBodyToTitle: await dragAndCopy(page, tail, lateTitlePoint, 'before body to later title drag', lateRange),
      lateTitleToBody: await dragAndCopy(page, lateTitlePoint, tail, 'before later title to body drag', lateRange),
    };
    assert.deepEqual(actual, {
      headings: { whileDragging: false, afterRelease: false, formattingToolbar: mode === 'editing', edgeError: null, text: body.slice(1, 3) },
      bodyToTitle: expected, titleToBody: expected,
      lateBodyToTitle: lateExpected, lateTitleToBody: lateExpected,
    }, `${mode}: mouse release must freeze the visible and copied title/body range in reading order`);
  }
  await page.getByTestId('exit-reading-mode').click();
}
