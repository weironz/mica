/**
 * Extracts only the user's current DOM selection (`window.getSelection()`),
 * reusing site-specific normalization (e.g. WeChat lazy images & code blocks)
 * when the selection sits inside a recognized site.
 */

import { extractImageUrlFromElement, serializeDomToHtmlNode } from '../dom-to-htmlnode.js';
import type { ExtractedPage } from '../../shared/types.js';
import { isWeChatArticleHost, normalizeWeChatSubtree } from './wechat.js';

export function hasNonEmptySelection(win: Window | null): boolean {
  const sel = win?.getSelection?.();
  if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return false;
  return sel.toString().trim().length > 0;
}

export function extractSelectionPage(
  doc: Document,
  url: URL,
  baseMetadata: ExtractedPage,
  win: Window | null = typeof window !== 'undefined' ? window : null,
): ExtractedPage {
  const sel = win?.getSelection?.();
  const wrapper = doc.createElement('div');

  if (sel && sel.rangeCount > 0 && !sel.isCollapsed) {
    for (let i = 0; i < sel.rangeCount; i++) {
      const range = sel.getRangeAt(i);
      const frag = range.cloneContents();
      wrapper.appendChild(frag);
    }
  }

  if (isWeChatArticleHost(url)) {
    normalizeWeChatSubtree(wrapper, doc);
  } else {
    for (const img of Array.from(wrapper.querySelectorAll('img'))) {
      const resolved = extractImageUrlFromElement(img, baseMetadata.url);
      if (resolved) img.setAttribute('src', resolved);
    }
  }

  const { root, imageUrls } = serializeDomToHtmlNode(wrapper, baseMetadata.url);

  return {
    ...baseMetadata,
    adapterId: `${baseMetadata.adapterId}:selection`,
    mode: 'selection',
    contentNode: root,
    imageUrls,
    hasSelection: true,
    warnings: [],
  };
}
