import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

// Use the product's architecture guide, including its real system diagram and
// tables. The appendix exercises content types that do not occur in the guide.
export async function verifyWordExport(phone, base, headers, workspaceId) {
  const read = path => readFile(new URL(path, import.meta.url));
  const guide = await read('../docs/architecture/architecture.md');
  const screenshot = await read('../docs/assets/large-workspace-optimized.png');
  const board = { title: '离线编辑', nodes: [
    { id: 'editor', kind: 'rounded', text: '本地编辑器', x: 0, y: 0, w: 180, h: 80 },
    { id: 'storage', kind: 'rect', text: 'SQLite', x: 240, y: 0, w: 160, h: 80 },
  ] };
  const markdown = [
    guide.toString(), '## 附录：离线交付验收',
    '![Mica 工作区](data:image/png;base64,' + screenshot.toString('base64') + ')',
    '```mica-board\n' + JSON.stringify(board) + '\n```',
    '行内公式 $2 \\times 64$，完整计算如下。',
    '$$\n' + String.raw`2\,\text{颗 CPU}\times 64\,\text{个物理核心}\times 2\,\text{（超线程）}=256\,\text{个逻辑核心}` + '\n$$',
  ].join('\n\n');
  const title = 'Mica 系统架构与离线交付';
  const imported = await fetch(`${base}/api/workspaces/${workspaceId}/documents/import/markdown`, {
    method: 'POST', headers, body: JSON.stringify({ name: title, markdown }),
  });
  assert(imported.ok, `import Word acceptance page: HTTP ${imported.status}`);
  await phone.reload();
  const entry = phone.getByTestId(/^sidebar-row-\d+$/).filter({ hasText: title }).last();
  if (!await entry.isVisible()) await phone.getByTestId('toggle-sidebar-btn').tap();
  await entry.tap();
  await phone.getByTestId('mermaid-preview-btn').first().waitFor({state: 'attached'});
  await phone.getByTestId('ed-more').tap();
  const [download] = await Promise.all([
    phone.waitForEvent('download', { timeout: 90000 }),
    phone.getByTestId('page-menu-export-word').tap(),
  ]);
  assert.match(download.suggestedFilename(), /\.docx$/i);
  assert.equal(await download.failure(), null);
  const path = process.env.MICA_WORD_EXPORT_SAMPLE || await download.path();
  if (process.env.MICA_WORD_EXPORT_SAMPLE) await download.saveAs(path);
  const validator = fileURLToPath(new URL('./verify_docx.py', import.meta.url));
  execFileSync(process.platform === 'win32' ? 'python' : 'python3', [validator, path], { stdio: 'inherit' });
}
