/**
 * Generic web article adapter powered by `defuddle` (MIT license), with safe
 * fallback to semantic `<article>` / `<main>` / `<body>` when a page cannot be
 * distilled heuristically.
 */

import Defuddle from 'defuddle';
import { extractImageUrlFromElement, resolveAbsoluteUrl, serializeDomToHtmlNode, stripZeroWidth } from '../dom-to-htmlnode.js';
import type { ClipWarning, ExtractedPage } from '../../shared/types.js';
import type { SiteAdapter } from '../registry.js';

function getMeta(doc: Document, selector: string): string | undefined {
  const val = stripZeroWidth((doc.querySelector(selector)?.getAttribute('content') ?? '').trim());
  return val || undefined;
}

function normalizePublishedDate(raw: string | undefined): string | undefined {
  if (!raw) return undefined;
  const iso = raw.match(/(\d{4})-(\d{1,2})-(\d{1,2})/);
  if (iso) {
    return `${iso[1]}-${iso[2]!.padStart(2, '0')}-${iso[3]!.padStart(2, '0')}`;
  }
  return raw.trim() || undefined;
}

function hydrateLazyImages(container: Element, baseUrl: string): void {
  for (const img of Array.from(container.querySelectorAll('img'))) {
    const resolved = extractImageUrlFromElement(img, baseUrl);
    if (resolved) {
      img.setAttribute('src', resolved);
    }
  }
}

export const genericAdapter: SiteAdapter = {
  id: 'generic',

  match(): boolean {
    return true;
  },

  extract(doc: Document, url: URL): ExtractedPage {
    const pageUrl = url.toString();
    const warnings: ClipWarning[] = [];

    let title = '';
    let author: string | undefined;
    let siteName: string | undefined;
    let publishedAt: string | undefined;
    let excerpt: string | undefined;
    let coverImage: string | undefined;
    let contentContainer: Element | null = null;

    try {
      // Defuddle mutates the document it parses — always pass a detached clone.
      const clonedDoc = doc.cloneNode(true) as Document;
      if (clonedDoc.body) {
        hydrateLazyImages(clonedDoc.body, pageUrl);
      }
      const parsed = new Defuddle(clonedDoc, { url: pageUrl }).parse();
      title = stripZeroWidth((parsed.title ?? '').trim());
      author = stripZeroWidth((parsed.author ?? '').trim()) || undefined;
      siteName = stripZeroWidth((parsed.site ?? '').trim()) || undefined;
      publishedAt = normalizePublishedDate(parsed.published);
      excerpt = stripZeroWidth((parsed.description ?? '').trim()) || undefined;
      coverImage = resolveAbsoluteUrl(parsed.image, pageUrl) ?? undefined;

      if (parsed.content?.trim()) {
        const wrapper = doc.createElement('div');
        wrapper.innerHTML = parsed.content;
        hydrateLazyImages(wrapper, pageUrl);
        contentContainer = wrapper;
      }
    } catch {
      warnings.push({
        code: 'fallback_used',
        message: '智能正文提取已降级为主容器模式。',
      });
    }

    if (!contentContainer) {
      const fallback = doc.querySelector('article, main, [role="main"]') ?? doc.body;
      const clone = (fallback ? fallback.cloneNode(true) : doc.createElement('div')) as Element;
      hydrateLazyImages(clone, pageUrl);
      contentContainer = clone;
    }

    title =
      title ||
      getMeta(doc, 'meta[property="og:title"]') ||
      stripZeroWidth(doc.title.trim()) ||
      url.hostname;
    siteName = siteName || getMeta(doc, 'meta[property="og:site_name"]') || url.hostname;
    author = author || getMeta(doc, 'meta[name="author"]');
    excerpt =
      excerpt ||
      getMeta(doc, 'meta[property="og:description"]') ||
      getMeta(doc, 'meta[name="description"]');
    coverImage = coverImage || resolveAbsoluteUrl(getMeta(doc, 'meta[property="og:image"]'), pageUrl) || undefined;

    const { root, imageUrls } = serializeDomToHtmlNode(contentContainer, pageUrl);

    return {
      adapterId: 'generic',
      mode: 'article',
      title,
      url: pageUrl,
      author,
      siteName,
      publishedAt,
      excerpt,
      coverImage,
      contentNode: root,
      imageUrls,
      hasSelection: false,
      warnings,
    };
  },
};
