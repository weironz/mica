/**
 * Converts a live or cloned DOM subtree into Mica's canonical `HtmlNode` JSON
 * shape (`crates/md-core/src/html/paste.rs`), resolving relative URLs and
 * normalizing lazy-loaded images along the way.
 */

import type { HtmlNode } from '../shared/types.js';

const SKIP_TAGS = new Set([
  'script',
  'style',
  'noscript',
  'template',
  'iframe',
  'frame',
  'frameset',
  'object',
  'embed',
  'form',
  'button',
  'textarea',
  'select',
  'option',
  'link',
  'meta',
  'head',
  'title',
  'canvas',
  'audio',
  'video',
  'source',
  'track',
  'map',
  'area',
]);

const ALLOWED_ATTRS = new Set([
  'href',
  'src',
  'alt',
  'class',
  'style',
  'start',
  'type',
  'checked',
  'data-lang',
  'data-language',
  'data-code-language',
  'lang',
  'data-math',
  'data-math-source',
  'data-math-display',
  'display',
  'encoding',
  'data-mica-math',
  'data-mica-footnote',
  'data-mica-fndef',
]);

const ZERO_WIDTH_RE = /[\u200B-\u200D\uFEFF]/g;

export function stripZeroWidth(input: string): string {
  return input.replace(ZERO_WIDTH_RE, '');
}

export function resolveAbsoluteUrl(raw: string | null | undefined, baseUrl: string): string | null {
  const trimmed = (raw ?? '').trim();
  if (!trimmed || trimmed.startsWith('#') || /^javascript:/i.test(trimmed) || /^data:/i.test(trimmed)) {
    return null;
  }
  try {
    const resolved = new URL(trimmed, baseUrl);
    if (resolved.protocol !== 'http:' && resolved.protocol !== 'https:') return null;
    return resolved.toString();
  } catch {
    return null;
  }
}

function pickFirstSrcsetUrl(srcset: string | null | undefined): string | null {
  if (!srcset) return null;
  const candidates = srcset
    .split(',')
    .map((part) => part.trim().split(/\s+/))
    .filter((tokens) => Boolean(tokens[0]));
  if (candidates.length === 0) return null;
  // Prefer the last (typically highest-resolution) entry.
  return candidates[candidates.length - 1]?.[0] ?? null;
}

export function extractImageUrlFromElement(el: Element, baseUrl: string): string | null {
  const lazyAttrs = ['data-src', 'data-original', 'data-actualsrc', 'data-lazy-src', 'data-url'];
  for (const attr of lazyAttrs) {
    const candidate = resolveAbsoluteUrl(el.getAttribute(attr), baseUrl);
    if (candidate) return candidate;
  }
  const direct = resolveAbsoluteUrl(el.getAttribute('src'), baseUrl);
  if (direct) return direct;

  const fromSrcset = pickFirstSrcsetUrl(el.getAttribute('data-srcset') || el.getAttribute('srcset'));
  return resolveAbsoluteUrl(fromSrcset, baseUrl);
}

function sanitizeInlineStyle(rawStyle: string): string | null {
  const kept: string[] = [];
  for (const decl of rawStyle.split(';')) {
    const idx = decl.indexOf(':');
    if (idx <= 0) continue;
    const prop = decl.slice(0, idx).trim().toLowerCase();
    const val = decl.slice(idx + 1).trim();
    if (!val) continue;
    if (prop === 'font-weight' || prop === 'font-style' || prop === 'text-decoration' || prop === 'text-decoration-line') {
      kept.push(`${prop}:${val}`);
    }
  }
  return kept.length > 0 ? kept.join(';') : null;
}

function isHiddenElement(el: Element): boolean {
  if (el.hasAttribute('hidden')) return true;
  if (el.getAttribute('aria-hidden') === 'true' && !el.querySelector('math, annotation')) {
    // Preserve KaTeX math annotation subtrees, skip ordinary aria-hidden decorative chrome.
    if (!el.classList.contains('katex') && !el.classList.contains('katex-display')) {
      return false;
    }
  }
  const style = (el.getAttribute('style') ?? '').toLowerCase();
  if (/display\s*:\s*none\b/.test(style)) return true;
  return false;
}

function isTinyTrackingPixel(el: Element): boolean {
  const w = Number.parseInt(el.getAttribute('width') ?? '', 10);
  const h = Number.parseInt(el.getAttribute('height') ?? '', 10);
  return (w === 1 && h === 1) || (w === 0 && h === 0);
}

export interface SerializeDomResult {
  root: HtmlNode;
  imageUrls: string[];
}

export function serializeDomToHtmlNode(container: Node, baseUrl: string): SerializeDomResult {
  const imageSet = new Set<string>();

  function walk(node: Node, isRoot: boolean): HtmlNode | null {
    // Text node (Node.TEXT_NODE === 3)
    if (node.nodeType === 3) {
      const cleaned = stripZeroWidth(node.textContent ?? '');
      if (!cleaned) return null;
      return { t: cleaned };
    }

    // Element node (Node.ELEMENT_NODE === 1)
    if (node.nodeType !== 1) {
      return null;
    }

    const el = node as Element;
    const tag = el.tagName.toLowerCase();

    if (!isRoot && (SKIP_TAGS.has(tag) || isHiddenElement(el))) {
      return null;
    }

    // Drop decorative inline SVGs unless they explicitly carry math source attributes.
    if (tag === 'svg' && !el.hasAttribute('data-math') && !el.hasAttribute('data-math-source')) {
      return null;
    }

    // Drop 1x1 tracking pixels and unresolvable data-URI placeholders.
    if (tag === 'img') {
      if (isTinyTrackingPixel(el)) return null;
      const resolvedSrc = extractImageUrlFromElement(el, baseUrl);
      if (!resolvedSrc) return null;
      imageSet.add(resolvedSrc);
      const attrs: Record<string, string> = { src: resolvedSrc };
      const alt = stripZeroWidth((el.getAttribute('alt') ?? '').trim());
      if (alt) attrs.alt = alt;
      return { e: 'img', a: attrs, c: [] };
    }

    const attrs: Record<string, string> = {};
    for (const attr of Array.from(el.attributes)) {
      const name = attr.name.toLowerCase();
      if (!ALLOWED_ATTRS.has(name)) continue;
      if (name === 'href') {
        const abs = resolveAbsoluteUrl(attr.value, baseUrl);
        if (abs) attrs.href = abs;
      } else if (name === 'style') {
        const kept = sanitizeInlineStyle(attr.value);
        if (kept) attrs.style = kept;
      } else if (name === 'checked') {
        attrs.checked = '';
      } else if (attr.value !== '') {
        attrs[name] = attr.value;
      }
    }

    // Sync live checkbox state on `<input type="checkbox">`
    if (tag === 'input' && (attrs.type ?? '').toLowerCase() === 'checkbox') {
      const inputEl = el as HTMLInputElement;
      if (inputEl.checked) attrs.checked = '';
    }

    const children: HtmlNode[] = [];
    for (const child of Array.from(el.childNodes)) {
      const converted = walk(child, false);
      if (converted) children.push(converted);
    }

    return {
      e: isRoot ? 'body' : tag,
      ...(Object.keys(attrs).length > 0 ? { a: attrs } : {}),
      c: children,
    };
  }

  const root = walk(container, true) ?? { e: 'body', c: [] };
  return {
    root,
    imageUrls: Array.from(imageSet),
  };
}
