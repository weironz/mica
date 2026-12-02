import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

async function uploadWorkspaceScreenshot(base, workspaceId, headers, bytes) {
  const filesPath = `/api/workspaces/${workspaceId}/files`;
  const post = async (operation, data) => {
    const response = await fetch(`${base}${filesPath}/${operation}`, {
      method: 'POST', headers, body: JSON.stringify(data),
    });
    assert(response.ok, `screenshot ${operation}: HTTP ${response.status}`);
    return response.json();
  };
  const info = { file_name: 'workspace.png', mime_type: 'image/png', byte_size: bytes.length };
  const presigned = await post('presign', {
    ...info, content_hash: createHash('sha256').update(bytes).digest('hex'),
  });
  let record = presigned.existing;
  if (!record) {
    const { upload } = presigned;
    const written = await fetch(upload.upload_url, {
      method: 'PUT', body: bytes,
      headers: {
        'Content-Type': upload.content_type, 'If-None-Match': upload.if_none_match,
        'x-amz-checksum-sha256': upload.checksum_sha256,
      },
    });
    assert(written.ok || written.status === 412, `screenshot upload: HTTP ${written.status}`);
    record = await post('complete', { ...info, object_key: presigned.object_key });
  }
  const id = record.file.id;
  return { id, path: `${filesPath}/${id}/blob/workspace.png`, resolve: `${filesPath}/resolve` };
}

// Use the product's architecture guide, including its real system diagram and
// tables. The appendix exercises content types that do not occur in the guide.
export async function verifyWordExport(phone, base, headers, workspaceId) {
  const read = path => readFile(new URL(path, import.meta.url));
  const guide = await read('../docs/architecture/architecture.md');
  const screenshot = await read('../docs/assets/large-workspace-optimized.png');
  const attachment = await uploadWorkspaceScreenshot(base, workspaceId, headers, screenshot);
  const board = { title: '离线编辑', nodes: [
    { id: 'editor', kind: 'rounded', text: '本地编辑器', x: 0, y: 0, w: 180, h: 80 },
    { id: 'storage', kind: 'rect', text: 'SQLite', x: 240, y: 0, w: 160, h: 80 },
  ] };
  const markdown = [
    guide.toString(), '## 附录：离线交付验收',
    `![Mica 工作区](${attachment.path})`,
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
  const [download, resolved] = await Promise.all([
    phone.waitForEvent('download', { timeout: 90000 }),
    phone.waitForResponse(r => new URL(r.url()).pathname === attachment.resolve &&
      r.request().method() === 'POST' && r.request().postDataJSON()?.ids.includes(attachment.id), { timeout: 90000 }),
    phone.getByTestId('page-menu-export-word').tap(),
  ]);
  assert.equal(resolved.status(), 200, 'export resolves the private workspace attachment');
  assert.match(download.suggestedFilename(), /\.docx$/i);
  assert.equal(await download.failure(), null);
  const path = process.env.MICA_WORD_EXPORT_SAMPLE || await download.path();
  if (process.env.MICA_WORD_EXPORT_SAMPLE) await download.saveAs(path);
  const validator = fileURLToPath(new URL('./verify_docx.py', import.meta.url));
  execFileSync(process.platform === 'win32' ? 'python' : 'python3', [validator, path], { stdio: 'inherit' });
}
