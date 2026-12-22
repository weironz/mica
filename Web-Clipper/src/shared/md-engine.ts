/**
 * Single-source Markdown engine bridge backed by同仓 `crates/md-wasm`.
 * No hand-rolled HTML -> Markdown grammar lives in TypeScript; all escaping,
 * marks, tables, code fences, math, and YAML front-matter serialization go
 * through Mica's authoritative Rust engine.
 */

import { runtimeUrl } from './browser.js';
import type { ClipMode, ExtractedPage, HtmlNode, PageHighlight } from './types.js';

export interface MdWasmNative {
  htmlToMarkdown(domJson: string): string;
  properties(requestJson: string): string;
}

export interface ComposeMarkdownOptions {
  mode: ClipMode;
  tags: string[];
  clippedDate?: string;
  includeMetadata?: boolean;
  includeCoverImage?: boolean;
  highlights?: PageHighlight[];
}

let cachedEngine: MdWasmNative | null = null;
let initPromise: Promise<MdWasmNative> | null = null;

/**
 * Inject a pre-initialized engine (used by Node.js unit tests loading
 * `packages/mica-md-js/dist/node/mica_md.js`).
 */
export function setMdEngineForTests(engine: MdWasmNative | null): void {
  cachedEngine = engine;
  initPromise = null;
}

/**
 * Load the bundled `wasm/mica_md.js` + `wasm/mica_md_bg.wasm` inside the
 * extension sandbox (popup / background / options). Requires CSP
 * `script-src 'self' 'wasm-unsafe-eval'`.
 */
export async function ensureMdEngine(): Promise<MdWasmNative> {
  if (cachedEngine) return cachedEngine;
  if (initPromise) return initPromise;

  initPromise = (async () => {
    const jsUrl = runtimeUrl('wasm/mica_md.js');
    const wasmUrl = runtimeUrl('wasm/mica_md_bg.wasm');
    // Dynamic runtime import keeps the generated wasm-bindgen glue intact.
    const mod = (await import(/* @vite-ignore */ jsUrl)) as {
      default: (input?: { module_or_path?: string }) => Promise<unknown>;
      htmlToMarkdown: (domJson: string) => string;
      properties: (requestJson: string) => string;
    };
    await mod.default({ module_or_path: wasmUrl });
    cachedEngine = {
      htmlToMarkdown: mod.htmlToMarkdown,
      properties: mod.properties,
    };
    return cachedEngine;
  })();

  try {
    return await initPromise;
  } catch (err) {
    initPromise = null;
    throw err;
  }
}

export function convertHtmlNodeToMarkdown(engine: MdWasmNative, root: HtmlNode): string {
  return engine.htmlToMarkdown(JSON.stringify(root));
}

function callPropertiesUpsert(
  engine: MdWasmNative,
  frontMatter: string,
  key: string,
  value: { type: 'text'; value: string } | { type: 'date'; value: string } | { type: 'list'; value: string[] },
): string {
  const raw = engine.properties(
    JSON.stringify({
      op: 'upsert',
      front_matter: frontMatter,
      key,
      value,
    }),
  );
  // `crates/md-wasm::properties` returns a JSON-encoded string over the wire contract.
  return JSON.parse(raw) as string;
}

function upsertTextProp(engine: MdWasmNative, fm: string, key: string, value: string | undefined): string {
  const clean = value?.trim();
  if (!clean) return fm;
  return callPropertiesUpsert(engine, fm, key, { type: 'text', value: clean });
}

function upsertDateProp(engine: MdWasmNative, fm: string, key: string, value: string | undefined): string {
  const clean = value?.trim();
  if (!clean) return fm;
  const isIsoDate = /^\d{4}-\d{2}-\d{2}$/.test(clean);
  return callPropertiesUpsert(
    engine,
    fm,
    key,
    isIsoDate ? { type: 'date', value: clean } : { type: 'text', value: clean },
  );
}

function upsertListProp(engine: MdWasmNative, fm: string, key: string, items: string[]): string {
  const clean = items.map((t) => t.trim()).filter(Boolean);
  if (clean.length === 0) return fm;
  return callPropertiesUpsert(engine, fm, key, { type: 'list', value: clean });
}

export function buildFrontMatter(
  engine: MdWasmNative,
  extracted: ExtractedPage,
  tags: string[],
  clippedDate: string,
): string {
  let fm = '';
  fm = upsertTextProp(engine, fm, 'source', extracted.url);
  fm = upsertTextProp(engine, fm, 'site', extracted.siteName);
  fm = upsertTextProp(engine, fm, 'author', extracted.author);
  fm = upsertDateProp(engine, fm, 'published', extracted.publishedAt);
  fm = upsertDateProp(engine, fm, 'clipped', clippedDate);
  fm = upsertListProp(engine, fm, 'tags', tags);
  return fm.trim();
}

export function todayIsoDate(now = new Date()): string {
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, '0');
  const d = String(now.getDate()).padStart(2, '0');
  return `${y}-${m}-${d}`;
}

export function composeClippedMarkdown(
  engine: MdWasmNative,
  extracted: ExtractedPage,
  options: ComposeMarkdownOptions,
): string {
  const clippedDate = options.clippedDate ?? todayIsoDate();
  const includeMetadata = options.includeMetadata !== false;
  const parts: string[] = [];

  if (includeMetadata) {
    const fm = buildFrontMatter(engine, extracted, options.tags, clippedDate);
    if (fm) {
      parts.push(`---\n${fm}\n---`);
    }
  }

  if (options.mode === 'highlights') {
    const items = (options.highlights ?? []).filter((h) => h.text.trim().length > 0);
    const linkTitle = extracted.title.replace(/[\[\]]/g, '\\$&');
    const blocks: string[] = [`摘录自 [${linkTitle}](${extracted.url})`];
    for (const item of items) {
      const quoted = item.text
        .trim()
        .split(/\r?\n/)
        .map((line) => (line.trim() ? `> ${line}` : '>'))
        .join('\n');
      blocks.push(quoted);
    }
    if (items.length === 0) {
      blocks.push('> （暂无高亮摘录）');
    }
    parts.push(blocks.join('\n\n'));
    return parts.join('\n\n').trim() + '\n';
  }

  if (options.mode === 'bookmark') {
    const linkTitle = extracted.title.replace(/[\[\]]/g, '\\$&');
    const lines = [`> [${linkTitle}](${extracted.url})`];
    if (extracted.excerpt?.trim()) {
      lines.push('>');
      lines.push(`> ${extracted.excerpt.trim().replace(/\n+/g, '\n> ')}`);
    }
    if (options.includeCoverImage && extracted.coverImage) {
      lines.push('');
      lines.push(`![cover](${extracted.coverImage})`);
    }
    parts.push(lines.join('\n'));
    return parts.join('\n\n').trim() + '\n';
  }

  const bodyMd = convertHtmlNodeToMarkdown(engine, extracted.contentNode).trim();
  const bodyBlocks: string[] = [];
  if (options.includeCoverImage && extracted.coverImage && !bodyMd.includes(extracted.coverImage)) {
    bodyBlocks.push(`![cover](${extracted.coverImage})`);
  }
  if (bodyMd) {
    bodyBlocks.push(bodyMd);
  } else {
    bodyBlocks.push(`> 来源：[${extracted.title}](${extracted.url})`);
  }

  parts.push(bodyBlocks.join('\n\n'));
  return parts.join('\n\n').trim() + '\n';
}
