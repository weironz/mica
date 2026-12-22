/**
 * SiteAdapter for Juejin (`juejin.cn/post/...`).
 * Extracts `.markdown-body`, salvages code language from `.code-block-extension-lang`,
 * and strips the "复制代码" extension header bar before handing to `md-wasm`.
 */

import { extractImageUrlFromElement, serializeDomToHtmlNode, stripZeroWidth } from '../dom-to-htmlnode.js';
import type { ExtractedPage } from '../../shared/types.js';
import type { SiteAdapter } from '../registry.js';

function normalizeJuejinSubtree(root: Element, doc: Document, baseUrl: string): void {
  // Remove embedded style tags inside Juejin markdown themes
  for (const styleEl of Array.from(root.querySelectorAll('style'))) {
    styleEl.remove();
  }

  // Extract language from Juejin's `.code-block-extension-header` and rebuild clean <pre><code>
  for (const pre of Array.from(root.querySelectorAll('pre'))) {
    let lang = '';
    const header = pre.querySelector('.code-block-extension-header');
    if (header) {
      lang = stripZeroWidth(
        header.querySelector('.code-block-extension-lang')?.textContent?.trim() ?? '',
      ).toLowerCase();
      header.remove();
    }
    for (const copyBtn of Array.from(pre.querySelectorAll('.copy-code-btn, .code-block-extension-copyCodeBtn'))) {
      copyBtn.remove();
    }
    const codeEl = pre.querySelector('code');
    if (!lang && codeEl) {
      const m = `${pre.className} ${codeEl.className}`.match(/(?:language-|lang-)([a-z0-9_+#-]+)/i);
      lang = m?.[1]?.toLowerCase() ?? codeEl.getAttribute('data-lang')?.toLowerCase() ?? '';
    }
    const rawCode = stripZeroWidth((codeEl ?? pre).textContent ?? '').replace(/^\n+|\n+$/g, '');
    const cleanPre = doc.createElement('pre');
    const cleanCode = doc.createElement('code');
    if (lang) cleanCode.setAttribute('class', `language-${lang}`);
    cleanCode.textContent = rawCode;
    cleanPre.appendChild(cleanCode);
    pre.replaceWith(cleanPre);
  }

  for (const img of Array.from(root.querySelectorAll('img'))) {
    const resolved = extractImageUrlFromElement(img, baseUrl);
    if (!resolved) {
      img.remove();
      continue;
    }
    img.setAttribute('src', resolved);
  }
}

export const juejinAdapter: SiteAdapter = {
  id: 'juejin',

  match(url: URL, doc: Document): boolean {
    return (
      url.hostname === 'juejin.cn' &&
      url.pathname.startsWith('/post/') &&
      Boolean(doc.querySelector('.article-viewer .markdown-body, .markdown-body'))
    );
  },

  extract(doc: Document, url: URL): ExtractedPage {
    const contentEl =
      doc.querySelector('.article-viewer .markdown-body') ?? doc.querySelector('.markdown-body');
    const clone = (contentEl ? contentEl.cloneNode(true) : doc.createElement('div')) as Element;
    const cleanUrl = `${url.origin}${url.pathname}`;
    normalizeJuejinSubtree(clone, doc, cleanUrl);

    const title =
      stripZeroWidth(doc.querySelector('.article-title, h1')?.textContent?.trim() ?? '') ||
      stripZeroWidth(doc.title.replace(/\s*-\s*掘金\s*$/, '').trim()) ||
      '掘金文章';

    const author =
      stripZeroWidth(doc.querySelector('.author-info-block .name, .author-name .name, .author-name')?.textContent?.trim() ?? '') ||
      undefined;

    const timeAttr =
      doc.querySelector('time.time')?.getAttribute('datetime') ??
      doc.querySelector('time.time')?.textContent ??
      '';
    const dateMatch = timeAttr.match(/(\d{4})-(\d{1,2})-(\d{1,2})/);
    const publishedAt = dateMatch
      ? `${dateMatch[1]}-${dateMatch[2]!.padStart(2, '0')}-${dateMatch[3]!.padStart(2, '0')}`
      : undefined;

    const excerpt = doc.querySelector('meta[name="description"]')?.getAttribute('content')?.trim() || undefined;
    const coverImage = doc.querySelector('meta[property="og:image"]')?.getAttribute('content')?.trim() || undefined;
    const { root, imageUrls } = serializeDomToHtmlNode(clone, cleanUrl);

    return {
      adapterId: 'juejin',
      mode: 'article',
      title,
      url: cleanUrl,
      author,
      siteName: '稀土掘金',
      publishedAt,
      excerpt,
      coverImage,
      contentNode: root,
      imageUrls,
      hasSelection: false,
      warnings: [],
    };
  },
};
