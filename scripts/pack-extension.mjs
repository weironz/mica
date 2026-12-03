// Package a directory containing manifest.toml and its resources. For a source
// directory, pass only the resource paths to include after the output path.
import { createHash, randomUUID } from 'node:crypto';
import { lstat, readdir, readFile, realpath, rename, unlink, writeFile } from 'node:fs/promises';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';

const [directory, output, ...explicit] = process.argv.slice(2);
if (!output) throw new Error('Usage: node pack-extension.mjs <directory> <output.micaext> [resource ...]');
const root = await realpath(directory);
const inside = path => {
  const part = relative(root, path);
  return part !== '..' && !part.startsWith('..' + sep) && !isAbsolute(part);
};
if (inside(resolve(output))) throw new Error('Choose an output outside the resource directory');
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
async function readAsset(path, max) {
  const absolute = resolve(root, path);
  const canonical = await realpath(absolute);
  const stat = await lstat(absolute);
  if (!inside(canonical) || canonical !== absolute || !stat.isFile() || stat.size > max) {
    throw new Error('Invalid package resource: ' + path);
  }
  const bytes = await readFile(canonical);
  if (bytes.length > max) throw new Error('Resource grew beyond its size limit: ' + path);
  return bytes;
}
async function collect(folder, prefix = '') {
  const paths = [];
  for (const entry of await readdir(folder, { withFileTypes: true })) {
    const path = prefix + entry.name;
    if (path === 'manifest.toml') continue;
    if (entry.isSymbolicLink()) throw new Error('Symbolic links cannot be packaged: ' + path);
    if (entry.isDirectory()) paths.push(...await collect(join(folder, entry.name), path + '/'));
    else paths.push(path);
    if (paths.length > 256) throw new Error('More than 256 resources');
  }
  return paths;
}
const manifest = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(await readAsset('manifest.toml', 128 * 1024));
const resources = Object.create(null);
const paths = explicit.length ? explicit : await collect(root);
if (paths.length > 256) throw new Error('More than 256 resources');
let total = 0;
for (const name of paths.sort()) {
  if (name === 'manifest.toml' || name.includes('\\') || name.split('/').some(p => !p || p === '.' || p === '..') || Object.hasOwn(resources, name)) {
    throw new Error('Invalid or duplicate resource path: ' + name);
  }
  const data = await readAsset(name, 8 * 1024 * 1024);
  total += data.length;
  if (total > 16 * 1024 * 1024) throw new Error('Package exceeds 16 MiB');
  resources[name] = { base64: data.toString('base64'), sha256: sha256(data) };
}
const packed = JSON.stringify({ manifest, manifest_sha256: sha256(manifest), resources });
if (Buffer.byteLength(packed) > 16 * 1024 * 1024) throw new Error('Encoded package exceeds 16 MiB');
const tmp = join(dirname(resolve(output)), '.micaext-' + randomUUID());
try {
  await writeFile(tmp, packed, { flag: 'wx' });
  await rename(tmp, resolve(output));
} finally {
  await unlink(tmp).catch(err => { if (err.code !== 'ENOENT') throw err; });
}
console.log(output + ' (' + paths.length + ' resources, ' + Buffer.byteLength(packed) + ' bytes)');
