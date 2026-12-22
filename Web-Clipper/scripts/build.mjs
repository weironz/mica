#!/usr/bin/env node
/**
 * Cross-browser build script for Mica Web Clipper (Chrome, Edge, Firefox MV3).
 *
 * Outputs:
 *   Web-Clipper/dist/chromium/                       Unpacked Chromium extension (Chrome & Edge)
 *   Web-Clipper/dist/firefox/                        Unpacked Firefox MV3 extension
 *   Web-Clipper/dist/test-bundle/                    ESM modules compiled for `node --test`
 *   Web-Clipper/dist/mica-web-clipper-chromium-v*.zip
 *   Web-Clipper/dist/mica-web-clipper-firefox-v*.zip
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import * as esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, '..');
const repoRoot = path.resolve(rootDir, '..');
const distDir = path.join(rootDir, 'dist');
const wasmWebDir = path.join(repoRoot, 'packages', 'mica-md-js', 'dist', 'web');

const pkg = JSON.parse(fs.readFileSync(path.join(rootDir, 'package.json'), 'utf8'));
const version = pkg.version;

function ensureWasmArtifacts() {
  const wasmFile = path.join(wasmWebDir, 'mica_md_bg.wasm');
  const glueFile = path.join(wasmWebDir, 'mica_md.js');
  if (!fs.existsSync(wasmFile) || !fs.existsSync(glueFile)) {
    throw new Error(
      `Missing Rust md-wasm artifacts in ${wasmWebDir}.\nRun \`npm run build:wasm\` (or \`bash scripts/build-md-npm.sh\`) first.`,
    );
  }
  return { wasmFile, glueFile };
}

function cleanDir(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
}

function copyDirContents(src, dest) {
  fs.mkdirSync(dest, { recursive: true });
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const srcPath = path.join(src, entry.name);
    const destPath = path.join(dest, entry.name);
    if (entry.isDirectory()) {
      copyDirContents(srcPath, destPath);
    } else {
      fs.copyFileSync(srcPath, destPath);
    }
  }
}

function mergeManifest(target) {
  const base = JSON.parse(fs.readFileSync(path.join(rootDir, 'manifests', 'base.json'), 'utf8'));
  const overlay = JSON.parse(fs.readFileSync(path.join(rootDir, 'manifests', `${target}.json`), 'utf8'));
  return {
    ...base,
    ...overlay,
    version,
  };
}

async function bundleExtensionScripts(outDir) {
  // Content & Highlighter scripts MUST be self-contained IIFEs for `scripting.executeScript`.
  await esbuild.build({
    entryPoints: {
      content: path.join(rootDir, 'src', 'content', 'index.ts'),
      highlighter: path.join(rootDir, 'src', 'content', 'highlighter.ts'),
    },
    outdir: outDir,
    bundle: true,
    format: 'iife',
    target: ['chrome116', 'firefox121'],
    platform: 'browser',
    legalComments: 'none',
    minify: false,
  });

  // Background, Popup, and Options run inside extension pages as native ES modules.
  await esbuild.build({
    entryPoints: {
      background: path.join(rootDir, 'src', 'background', 'index.ts'),
      popup: path.join(rootDir, 'src', 'popup', 'popup.ts'),
      options: path.join(rootDir, 'src', 'options', 'options.ts'),
    },
    outdir: outDir,
    bundle: true,
    format: 'esm',
    target: ['chrome116', 'firefox121'],
    platform: 'browser',
    legalComments: 'none',
    minify: false,
  });
}

async function bundleTestModules() {
  const testOut = path.join(distDir, 'test-bundle');
  cleanDir(testOut);
  await esbuild.build({
    entryPoints: {
      registry: path.join(rootDir, 'src', 'content', 'registry.ts'),
      wechat: path.join(rootDir, 'src', 'content', 'adapters', 'wechat.ts'),
      dom: path.join(rootDir, 'src', 'content', 'dom-to-htmlnode.ts'),
      mdEngine: path.join(rootDir, 'src', 'shared', 'md-engine.ts'),
      micaApi: path.join(rootDir, 'src', 'shared', 'mica-api.ts'),
      pipeline: path.join(rootDir, 'src', 'background', 'clip-pipeline.ts'),
      storage: path.join(rootDir, 'src', 'shared', 'storage.ts'),
    },
    outdir: testOut,
    bundle: true,
    format: 'esm',
    platform: 'node',
    target: ['node20'],
  });
}

function zipDirectory(sourceDir, zipFile) {
  fs.rmSync(zipFile, { force: true });
  if (process.platform === 'win32') {
    execFileSync(
      'powershell.exe',
      [
        '-NoProfile',
        '-Command',
        `Compress-Archive -Path '${sourceDir}\\*' -DestinationPath '${zipFile}' -Force`,
      ],
      { stdio: 'inherit' },
    );
  } else {
    execFileSync('zip', ['-r', '-q', zipFile, '.'], { cwd: sourceDir, stdio: 'inherit' });
  }
}

async function buildTarget(target, wasmPaths) {
  const outDir = path.join(distDir, target);
  cleanDir(outDir);

  await bundleExtensionScripts(outDir);

  // Copy UI HTML/CSS
  for (const [sub, file] of [
    ['popup', 'popup.html'],
    ['popup', 'popup.css'],
    ['options', 'options.html'],
    ['options', 'options.css'],
  ]) {
    fs.copyFileSync(path.join(rootDir, 'src', sub, file), path.join(outDir, file));
  }

  // Copy brand icons
  copyDirContents(path.join(rootDir, 'assets', 'icons'), path.join(outDir, 'icons'));

  // Copy同仓 Rust md-wasm bundle
  const wasmOut = path.join(outDir, 'wasm');
  fs.mkdirSync(wasmOut, { recursive: true });
  fs.copyFileSync(wasmPaths.wasmFile, path.join(wasmOut, 'mica_md_bg.wasm'));
  fs.copyFileSync(wasmPaths.glueFile, path.join(wasmOut, 'mica_md.js'));

  // Write merged MV3 manifest
  const manifest = mergeManifest(target);
  fs.writeFileSync(path.join(outDir, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n', 'utf8');

  const zipPath = path.join(distDir, `mica-web-clipper-${target}-v${version}.zip`);
  zipDirectory(outDir, zipPath);
  const sizeKb = (fs.statSync(zipPath).size / 1024).toFixed(1);
  console.log(`==> built ${target}: ${path.relative(repoRoot, zipPath)} (${sizeKb} KiB)`);
}

async function main() {
  const wasmPaths = ensureWasmArtifacts();
  fs.mkdirSync(distDir, { recursive: true });

  await buildTarget('chromium', wasmPaths);
  await buildTarget('firefox', wasmPaths);
  await bundleTestModules();
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
