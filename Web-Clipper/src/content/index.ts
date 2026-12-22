/**
 * On-demand content script entry injected via `scripting.executeScript`
 * (requires only `activeTab`, zero permanent `<all_urls>` host permission).
 * Reads the active page DOM and exposes an idempotent extraction helper on
 * `globalThis.__micaClipperExtract`.
 */

import type { ClipMode, ExtractedPage } from '../shared/types.js';
import { extractPage } from './registry.js';

declare global {
  // eslint-disable-next-line no-var
  var __micaClipperExtract: ((mode?: ClipMode) => ExtractedPage) | undefined;
}

globalThis.__micaClipperExtract = (mode: ClipMode = 'article'): ExtractedPage => {
  return extractPage(document, window.location.href, mode, window);
};
