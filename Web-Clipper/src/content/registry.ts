/**
 * Ordered registry of site adapters. Adding a new site (e.g. Zhihu, GitHub,
 * Feishu) is a single adapter module + one registration entry here — no
 * sprawling `if/else` chains in extractors.
 */

import type { ClipMode, ExtractedPage } from '../shared/types.js';
import { csdnAdapter } from './adapters/csdn.js';
import { feishuAdapter } from './adapters/feishu.js';
import { genericAdapter } from './adapters/generic.js';
import { juejinAdapter } from './adapters/juejin.js';
import { extractSelectionPage, hasNonEmptySelection } from './adapters/selection.js';
import { wechatAdapter } from './adapters/wechat.js';
import { zhihuAdapter } from './adapters/zhihu.js';

export interface SiteAdapter {
  readonly id: string;
  match(url: URL, doc: Document): boolean;
  extract(doc: Document, url: URL): ExtractedPage;
}

const ADAPTERS: SiteAdapter[] = [
  wechatAdapter,
  zhihuAdapter,
  csdnAdapter,
  juejinAdapter,
  feishuAdapter,
  genericAdapter,
];

export function selectAdapter(url: URL, doc: Document): SiteAdapter {
  for (const adapter of ADAPTERS) {
    if (adapter.match(url, doc)) return adapter;
  }
  return genericAdapter;
}

export function extractPage(
  doc: Document,
  rawUrl: string,
  mode: ClipMode = 'article',
  win: Window | null = typeof window !== 'undefined' ? window : null,
): ExtractedPage {
  const url = new URL(rawUrl);
  const adapter = selectAdapter(url, doc);
  const base = adapter.extract(doc, url);
  const hasSelection = hasNonEmptySelection(win);

  if (mode === 'selection' && hasSelection) {
    return extractSelectionPage(doc, url, base, win);
  }

  if (mode === 'bookmark') {
    return {
      ...base,
      mode: 'bookmark',
      contentNode: { e: 'body', c: [] },
      imageUrls: [],
      hasSelection,
    };
  }

  return {
    ...base,
    mode: 'article',
    hasSelection,
  };
}
