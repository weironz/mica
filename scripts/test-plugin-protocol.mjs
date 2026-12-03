// Run the same embedded contract corpus on the native host and in a plain Wasm VM.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const cwd = fileURLToPath(new URL('../', import.meta.url));
const example = ['--locked', '-p', 'mica-plugin-protocol', '--example', 'replay'];
const options = { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] };

const receipt = execFileSync('cargo', ['run', ...example], options).trim();
const match = /^replayed (\d+) fixtures$/.exec(receipt);
// Five manifests (including the mixed package) and six wire messages.
if (!match || Number(match[1]) < 11) {
  throw new Error(`native contract replay produced an incomplete receipt: ${receipt}`);
}
const nativeCount = Number(match[1]);

// Use Cargo's artifact path, including any configured target directory.
const build = execFileSync('cargo', [
  'build', ...example, '--target', 'wasm32-unknown-unknown', '--message-format=json-render-diagnostics',
], options);
const artifact = build.trim().split(/\r?\n/).map(line => JSON.parse(line)).find(message =>
  message.reason === 'compiler-artifact' && message.target.name === 'replay' &&
  message.target.kind.includes('example') && message.executable?.endsWith('.wasm'),
);
if (!artifact) throw new Error('Cargo did not produce the Wasm replay example');

const { instance } = await WebAssembly.instantiate(readFileSync(artifact.executable), {});
const wasmCount = instance.exports.replay_fixture_count();
if (wasmCount !== nativeCount) {
  throw new Error(`contract replay diverged: native=${nativeCount}, wasm=${wasmCount}`);
}
console.log(`plugin protocol: ${nativeCount} fixtures passed natively (${process.platform}) and in wasm32-unknown-unknown`);
