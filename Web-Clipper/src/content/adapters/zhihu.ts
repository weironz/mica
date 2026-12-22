/**
 * SiteAdapter for Zhihu Columns (`zhuanlan.zhihu.com`) and Q&A answers
 * (`www.zhihu.com/question/...`).
 * - Restores `data-actualsrc` / `data-original` lazy images
 * - Converts `<span class="ztext-math" data-tex="...">` into `data-math-source`
 *   so Rust `md-wasm` emits exact inline/block LaTeX
 * - Unwraps `https://link.zhihu.com/?target=...` redirect wrappers
 */

import { extractImageUrlFromElement, serializeDomToHtmlNode, stripZeroWidth } from '../dom-to-htmlnode.js';
import type { ExtractedPage } from '../../shared/types.js';
import type { SiteAdapter } from '../registry.js';

export function unwrapZhihuRedirectUrl(rawHref: string): string {
  try {
    const parsed = new URL(rawHref);
    if (parsed.hostname === 'link.zhihu.com') {
      const target = parsed.searchParams.get('target');
      if (target && /^https?:\/\//i.test(target)) {
        return target;
      }
    }
  } catch {
    // keep raw
  }
  return rawHref;
}

function normalizeZhihuSubtree(root: Element, doc: Document, baseUrl: string): void {
  // Remove duplicate <noscript> fallbacks and interactive widgets
  for (const el of Array.from(
    root.querySelectorAll('noscript, .LinkCard-backdrop, .Reward, .ContentItem-actions, .RichContent-actions, .Catalog'),
  )) {
    el.remove();
  }

  // Restore Zhihu math formulas (`ztext-math` carrying `data-tex`)
  for (const mathEl of Array.from(root.querySelectorAll('.ztext-math[data-tex], [data-tex]'))) {
    const tex = stripZeroWidth((mathEl.getAttribute('data-tex') ?? '').trim());
    if (!tex) continue;
    const isBlock =
      mathEl.classList.contains('ztext-math-block') ||
      mathEl.parentElement?.classList.contains('ztext-math-block') ||
      (mathEl.parentElement?.tagName.toLowerCase() === 'p' &&
        stripZeroWidth(mathEl.parentElement.textContent?.trim() ?? '') ===
          stripZeroWidth(mathEl.textContent?.trim() ?? ''));
    const span = doc.createElement('span');
    span.setAttribute('data-math-source', tex);
    if (isBlock) {
      span.setAttribute('data-math-display', 'true');
    }
    span.textContent = tex;
    mathEl.replaceWith(span);
  }

  // Unwrap `link.zhihu.com/?target=...`
  for (const a of Array.from(root.querySelectorAll('a[href]'))) {
    const href = a.getAttribute('href');
    if (href) {
      a.setAttribute('href', unwrapZhihuRedirectUrl(href));
    }
  }

  // Restore high-res lazy images
  for (const img of Array.from(root.querySelectorAll('img'))) {
    const resolved = extractImageUrlFromElement(img, baseUrl);
    if (!resolved) {
      img.remove();
      continue;
    }
    img.setAttribute('src', resolved);
  }
}

function parseZhihuDate(raw: string | null | undefined): string | undefined {
  const text = stripZeroWidth((raw ?? '').trim());
  const m = text.match(/(\d{4})-(\d{1,2})-(\d{1,2})/);
  if (m) return `${m[1]}-${m[2]!.padStart(2, '0')}-${m[3]!.padStart(2, '0')}`;
  return undefined;
}

export const zhihuAdapter: SiteAdapter = {
  id: 'zhihu',

  match(url: URL, doc: Document): boolean {
    if (url.hostname === 'zhuanlan.zhihu.com') {
      return Boolean(doc.querySelector('.Post-RichTextContainer, .Post-RichText, .RichText'));
    }
    if (url.hostname === 'www.zhihu.com' && url.pathname.startsWith('/question/')) {
      return Boolean(doc.querySelector('.RichContent-inner .RichText, .QuestionAnswer-content .RichText'));
    }
    return false;
  },

  extract(doc: Document, url: URL): ExtractedPage {
    const isColumn = url.hostname === 'zhuanlan.zhihu.com';
    const contentEl = isColumn
      ? doc.querySelector('.Post-RichTextContainer .RichText, .Post-RichText, .RichText')
      : doc.querySelector('.QuestionAnswer-content .RichText, .RichContent-inner .RichText');

    const clone = (contentEl ? contentEl.cloneNode(true) : doc.createElement('div')) as Element;
    const cleanUrl = `${url.origin}${url.pathname}`;
    normalizeZhihuSubtree(clone, doc, cleanUrl);

    const title =
      stripZeroWidth(
        doc.querySelector('.Post-Title, .QuestionHeader-title, h1')?.textContent?.trim() ?? '',
      ) ||
      stripZeroWidth(doc.title.replace(/\s*-\s*知乎\s*$/, '').trim()) ||
      '知乎文章';

    const author =
      stripZeroWidth(
        doc.querySelector('.AuthorInfo-name .UserLink-link, .AuthorInfo-name, meta[name="author"]')
          ?.textContent?.trim() ?? '',
      ) ||
      doc.querySelector('meta[name="author"]')?.getAttribute('content')?.trim() ||
      undefined;

    const publishedAt = parseZhihuDate(
      doc.querySelector('.ContentItem-time, meta[itemprop="datePublished"]')?.textContent ??
        doc.querySelector('meta[itemprop="datePublished"]')?.getAttribute('content'),
    );

    const coverImage =
      doc.querySelector('meta[property="og:image"]')?.getAttribute('content')?.trim() || undefined;
    const excerpt =
      doc.querySelector('meta[name="description"]')?.getAttribute('content')?.trim() || undefined;

    const { root, imageUrls } = serializeDomToHtmlNode(clone, cleanUrl);

    return {
      adapterId: 'zhihu',
      mode: 'article',
      title,
      url: cleanUrl,
      author,
      siteName: isColumn ? '知乎专栏' : '知乎',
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
