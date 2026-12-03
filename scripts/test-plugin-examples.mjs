// Build the public SDK examples without the application checkout on the dependency path.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cp, mkdir, readFile, writeFile } from 'node:fs/promises';
import { basename, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = fileURLToPath(new URL('../', import.meta.url));
const output = process.argv[2];
if (!output) throw new Error('Usage: node scripts/test-plugin-examples.mjs <new-directory>');
const root = resolve(output);
await mkdir(root); // Refuse to mix a previous build with these receipts.
const packages = join(root,'packages');
await mkdir(packages);
async function copy(path) {
  await cp(join(repo,path), join(root,path), {recursive:true, filter: path => basename(path) !== 'target' && !path.endsWith('.wasm')});
}
await copy('scripts/pack-extension.mjs');
await copy('examples/extensions/paper');
await copy('sdk/plugins/rust');
const pack = (dir,name,assets=[]) => execFileSync(process.execPath, [
  join(root,'scripts/pack-extension.mjs'), dir, join(packages,name+'.micaext'), ...assets
], {cwd:root, stdio:'inherit'});
pack(join(root,'examples/extensions/paper'),'paper');
for (const [name,artifact,module,subdir] of [
  ['calendar','mica_example_calendar','calendar.wasm',''],
  ['timeline','mica_example_timeline','timeline.wasm',''],
  ['reading-workflow','mica_reading_workflow','plugin.wasm','package']
]) {
  const source = 'examples/plugins/'+name;
  await copy(source);
  execFileSync('cargo', ['build','--locked','--target','wasm32-unknown-unknown','--release','--manifest-path',join(root,source,'Cargo.toml')], {
    cwd:root, stdio:'inherit', env:{...process.env,CARGO_TARGET_DIR:join(root,'target')}
  });
  const directory=join(root,source,subdir);
  const bytes = await readFile(join(root,'target/wasm32-unknown-unknown/release',artifact+'.wasm'));
  assert.equal(WebAssembly.Module.imports(await WebAssembly.compile(bytes)).length,0);
  await writeFile(join(directory,module),bytes);
  pack(directory,name,subdir ? [] : [module]);
}
const paper = join(root,'examples/extensions/paper');
const manifest = await readFile(join(paper,'manifest.toml'),'utf8');
const upgraded = manifest.replace(/^version\s*=.*$/m,'version = "1.0.1"');
assert.notEqual(manifest, upgraded);
await writeFile(join(paper,'manifest.toml'),upgraded);
pack(paper,'paper-upgrade');
for(const name of ['paper','calendar','timeline','reading-workflow','paper-upgrade']) {
  const data = JSON.parse(await readFile(join(packages,name+'.micaext'),'utf8'));
  const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
  assert.equal(sha256(data.manifest),data.manifest_sha256);
  for(const item of Object.values(data.resources))
    assert.equal(sha256(Buffer.from(item.base64,'base64')),item.sha256);
}
console.log('PASS four independently built packages and a theme update:', packages);
