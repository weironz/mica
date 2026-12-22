/**
 * SiteAdapter for CSDN blogs (`blog.csdn.net`).
 * Isolates `#content_views` / `#article_content` away from sidebars and
 * login/recommendation clutter, and strips code line numbers & copy buttons.
 */

import { extractImageUrlFromElement, serializeDomToHtmlNode, stripZeroWidth } from '../dom-to-htmlnode.js';
import type { ExtractedPage } from '../../shared/types.js';
import type { SiteAdapter } from '../registry.js';

function normalizeCsdnSubtree(root: Element, doc: Document, baseUrl: string): void {
  // Remove CSDN copy buttons, line-number columns, and inline promo widgets
  for (const noise of Array.from(
    root.querySelectorAll(
      'ul.pre-numbering, .hljs-ln-numbers, .hljs-button, .signin, .hide-preCode-box, .recommend-box, .more-toolbox-new',
    ),
  )) {
    noise.remove();
  }

  // Normalize CSDN <pre><code> blocks (which sometimes use table.hljs-ln)
  for (const pre of Array.from(root.querySelectorAll('pre'))) {
    const codeEl = pre.querySelector('code');
    const classStr = `${pre.className} ${codeEl?.className ?? ''}`;
    const langMatch = classStr.match(/(?:language-|prism-|lang-)([a-z0-9_+#-]+)/i);
    const lang = langMatch?.[1]?.toLowerCase() ?? '';

    const lnCodeCells = Array.from(pre.querySelectorAll('.hljs-ln-code'));
    let rawCode: string;
    if (lnCodeCells.length > 0) {
      rawCode = lnCodeCells.map((cell) => stripZeroWidth(cell.textContent ?? '')).join('\n');
    } else {
      rawCode = stripZeroWidth((codeEl ?? pre).textContent ?? '');
    }

    const cleanPre = doc.createElement('pre');
    const cleanCode = doc.createElement('code');
    if (lang) cleanCode.setAttribute('class', `language-${lang}`);
    cleanCode.textContent = rawCode.replace(/^\n+|\n+$/g, '');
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

function parseCsdnDate(raw: string | null | undefined): string | undefined {
  const m = (raw ?? '').match(/(\d{4})-(\d{1,2})-(\d{1,2})/);
  return m ? `${m[1]}-${m[2]!.padStart(2, '0')}-${m[3]!.padStart(2, '0')}` : undefined;
}

export const csdnAdapter: SiteAdapter = {
  id: 'csdn',

  match(url: URL, doc: Document): boolean {
    return (
      url.hostname === 'blog.csdn.net' &&
      Boolean(doc.querySelector('#content_views, #article_content'))
    );
  },

  extract(doc: Document, url: URL): ExtractedPage {
    const contentEl = doc.querySelector('#content_views') ?? doc.querySelector('#article_content');
    const clone = (contentEl ? contentEl.cloneNode(true) : doc.createElement('div')) as Element;
    const cleanUrl = `${url.origin}${url.pathname}`;
    normalizeCsdnSubtree(clone, doc, cleanUrl);

    const title =
      stripZeroWidth(doc.querySelector('#articleContentId, .title-article, h1')?.textContent?.trim() ?? '') ||
      stripZeroWidth(doc.title.replace(/_CSDN博客.*$/, '').trim()) ||
      'CSDN 博客';

    const author =
      stripZeroWidth(doc.querySelector('.follow-nickName, .bar-content a.follow-nickName')?.textContent?.trim() ?? '') ||
      undefined;

    const publishedAt = parseCsdnDate(doc.querySelector('.time, .up-time')?.textContent);
    const excerpt = doc.querySelector('meta[name="description"]')?.getAttribute('content')?.trim() || undefined;
    const { root, imageUrls } = serializeDomToHtmlNode(clone, cleanUrl);

    return {
      adapterId: 'csdn',
      mode: 'article',
      title,
      url: cleanUrl,
      author,
      siteName: 'CSDN',
      publishedAt,
      excerpt,
      contentNode: root,
      imageUrls,
      hasSelection: false,
      warnings: [],
    };
  },
};
