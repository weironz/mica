/**
 * First-class SiteAdapter for WeChat Official Account articles
 * (`mp.weixin.qq.com`). Designed from live DOM and `mmbiz.qpic.cn` hotlink
 * verification documented in `Web-Clipper/design.md`.
 */

import { serializeDomToHtmlNode, stripZeroWidth } from '../dom-to-htmlnode.js';
import type { ClipWarning, ExtractedPage } from '../../shared/types.js';
import type { SiteAdapter } from '../registry.js';

const WECHAT_TRACKING_PARAMS = new Set([
  'mpshare',
  'scene',
  'srcid',
  'sharer_shareinfo',
  'sharer_shareinfo_first',
  'from',
  'isappinstalled',
  'subscene',
  'clicktime',
  'enterid',
  'ascene',
  'devicetype',
  'version',
  'nettype',
  'abtest_cookie',
  'lang',
  'exportkey',
  'pass_ticket',
  'wx_header',
]);

export function isWeChatArticleHost(url: URL): boolean {
  return url.hostname === 'mp.weixin.qq.com';
}

export function cleanWeChatArticleUrl(rawUrl: string, ogUrl?: string | null): string {
  const candidate = (ogUrl ?? '').trim() || rawUrl;
  try {
    const parsed = new URL(candidate);
    if (parsed.hostname !== 'mp.weixin.qq.com') return candidate;
    parsed.hash = '';
    for (const key of Array.from(parsed.searchParams.keys())) {
      if (WECHAT_TRACKING_PARAMS.has(key)) {
        parsed.searchParams.delete(key);
      }
    }
    return parsed.toString();
  } catch {
    return candidate;
  }
}

export function normalizeWeChatImageUrl(raw: string | null | undefined): string | null {
  const trimmed = (raw ?? '').trim();
  if (!trimmed || /^data:/i.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed.startsWith('//') ? `https:${trimmed}` : trimmed);
    if (parsed.protocol === 'http:') {
      parsed.protocol = 'https:';
    }
    if (parsed.protocol !== 'https:') return null;
    // Strip `#imgIndex=N` fragment and WeChat's forced `&tp=webp` transcoding
    // so server-side rehost fetches original PNG/JPEG bytes cleanly.
    parsed.hash = '';
    if (parsed.searchParams.get('tp') === 'webp') {
      parsed.searchParams.delete('tp');
    }
    parsed.searchParams.delete('wxfrom');
    parsed.searchParams.delete('wx_lazy');
    parsed.searchParams.delete('wx_co');
    return parsed.toString();
  } catch {
    return null;
  }
}

export function parseWeChatPublishDate(raw: string | null | undefined): string | undefined {
  const text = stripZeroWidth((raw ?? '').trim());
  if (!text) return undefined;
  const cjkMatch = text.match(/(\d{4})年(\d{1,2})月(\d{1,2})日/);
  if (cjkMatch) {
    const [, y, m, d] = cjkMatch;
    return `${y}-${m!.padStart(2, '0')}-${d!.padStart(2, '0')}`;
  }
  const isoMatch = text.match(/(\d{4})-(\d{1,2})-(\d{1,2})/);
  if (isoMatch) {
    const [, y, m, d] = isoMatch;
    return `${y}-${m!.padStart(2, '0')}-${d!.padStart(2, '0')}`;
  }
  return text;
}

function getMetaContent(doc: Document, selector: string): string | undefined {
  const val = doc.querySelector(selector)?.getAttribute('content');
  const clean = stripZeroWidth((val ?? '').trim());
  return clean || undefined;
}

function extractWeChatAuthor(doc: Document): string | undefined {
  const authorNode = stripZeroWidth(doc.querySelector('#js_author_name')?.textContent?.trim() ?? '');
  if (authorNode) return authorNode;

  const metaTexts = Array.from(doc.querySelectorAll('#meta_content .rich_media_meta_text'))
    .map((el) => stripZeroWidth(el.textContent?.trim() ?? ''))
    .filter(Boolean)
    .filter((text) => text !== '原创' && !/^\d{4}[年\-]/.test(text));
  if (metaTexts[0]) return metaTexts[0];

  return getMetaContent(doc, 'meta[name="author"]') ?? getMetaContent(doc, 'meta[property="og:article:author"]');
}

function detectCodeLanguageFromSnippet(container: Element): string {
  const explicit =
    container.getAttribute('data-lang') ||
    container.querySelector('[data-lang]')?.getAttribute('data-lang') ||
    '';
  if (explicit.trim()) return explicit.trim().toLowerCase();

  const classes = [
    container.className,
    ...Array.from(container.querySelectorAll('pre, code')).map((el) => el.className),
  ].join(' ');
  const langMatch = classes.match(/(?:language-|lang-|code-snippet__)([a-z0-9_+#-]+)/i);
  const candidate = langMatch?.[1]?.toLowerCase() ?? '';
  if (candidate && candidate !== 'fix' && candidate !== 'js-line' && candidate !== 'line-index') {
    return candidate;
  }
  return '';
}

function normalizeCodeSnippets(root: Element, doc: Document): void {
  const snippets = Array.from(root.querySelectorAll('.code-snippet__fix, .code-snippet'));
  for (const snippet of snippets) {
    // Strip WeChat's line-number list (`ul.code-snippet__line-index`) so line
    // numbers never leak as a bulleted list before the code fence.
    for (const lineIndex of Array.from(snippet.querySelectorAll('.code-snippet__line-index'))) {
      lineIndex.remove();
    }

    const lang = detectCodeLanguageFromSnippet(snippet);
    const codeNodes = Array.from(snippet.querySelectorAll('pre code, code'));
    let codeText = '';
    if (codeNodes.length > 1) {
      codeText = codeNodes
        .map((node) => stripZeroWidth(node.textContent ?? '').replace(/\r\n/g, '\n'))
        .join('\n');
    } else if (codeNodes.length === 1) {
      const target = codeNodes[0]!;
      // Preserve explicit <br> breaks inside single-node WeChat code blocks.
      const clone = target.cloneNode(true) as Element;
      for (const br of Array.from(clone.querySelectorAll('br'))) {
        br.replaceWith(doc.createTextNode('\n'));
      }
      codeText = stripZeroWidth(clone.textContent ?? '');
    } else {
      codeText = stripZeroWidth(snippet.textContent ?? '');
    }

    const pre = doc.createElement('pre');
    const code = doc.createElement('code');
    if (lang) {
      code.setAttribute('class', `language-${lang}`);
    }
    code.textContent = codeText.replace(/^\n+|\n+$/g, '');
    pre.appendChild(code);
    snippet.replaceWith(pre);
  }
}

function mergeAdjacentWeChatLists(root: Element): void {
  const lists = Array.from(root.querySelectorAll('ul.list-paddingleft-1, ol.list-paddingleft-1'));
  for (const list of lists) {
    if (!list.parentElement) continue;
    const tag = list.tagName;
    let next = list.nextElementSibling;
    while (next && next.tagName === tag && next.classList.contains('list-paddingleft-1')) {
      const toMerge = next;
      next = toMerge.nextElementSibling;
      for (const child of Array.from(toMerge.children)) {
        list.appendChild(child);
      }
      toMerge.remove();
    }
  }
}

function normalizeMediaCards(root: Element, doc: Document): void {
  // Remove embedded official account profile cards & ad placeholders.
  const noiseSelectors = [
    'mp-common-profile',
    '.mp_profile_iframe_wrp',
    '.js_ad_link',
    '#js_pay_panel',
    '#content_bottom_area',
    '#js_article_bottom_bar',
    '#js_pc_qr_code',
  ];
  for (const sel of noiseSelectors) {
    for (const el of Array.from(root.querySelectorAll(sel))) {
      el.remove();
    }
  }

  // Convert WeChat audio/video cards into readable blockquote notes instead of dropping silently.
  const mediaCards = Array.from(
    root.querySelectorAll('mp-common-mpaudio, mpvoice, qqmusic, mp-common-videosnap, .video_iframe'),
  );
  for (const card of mediaCards) {
    const tag = card.tagName.toLowerCase();
    const label =
      card.getAttribute('name') ||
      card.getAttribute('title') ||
      card.getAttribute('music_name') ||
      stripZeroWidth(card.textContent?.trim() ?? '') ||
      '微信内嵌媒体';
    const icon = tag.includes('video') ? '🎬 视频' : '🎵 音频';
    const quote = doc.createElement('blockquote');
    const p = doc.createElement('p');
    p.textContent = `${icon}：${label}`;
    quote.appendChild(p);
    card.replaceWith(quote);
  }
}

/**
 * Shared WeChat DOM normalizer — reused by both full-article `WeChatAdapter`
 * and `SelectionAdapter` when clipping a selection inside `mp.weixin.qq.com`.
 */
export function normalizeWeChatSubtree(root: Element, doc: Document): void {
  // 1. Restore lazy-loaded images (`data-src` -> `src`) and drop 1x1 SVG placeholders.
  for (const img of Array.from(root.querySelectorAll('img'))) {
    const cleanUrl =
      normalizeWeChatImageUrl(img.getAttribute('data-src')) ??
      normalizeWeChatImageUrl(img.getAttribute('src'));
    if (!cleanUrl) {
      img.remove();
      continue;
    }
    img.setAttribute('src', cleanUrl);
    img.removeAttribute('data-src');
    img.classList.remove('js_img_placeholder', 'wx_img_placeholder');
  }

  // 2. Normalize `.code-snippet__fix` blocks (strip line-number lists).
  normalizeCodeSnippets(root, doc);

  // 3. Merge WeChat's split single-item `ul.list-paddingleft-1` runs.
  mergeAdjacentWeChatLists(root);

  // 4. Clean promotional cards and preserve readable notes for audio/video embeds.
  normalizeMediaCards(root, doc);

  // 5. Remove hidden noise nodes inside the subtree (never the root itself,
  // because WeChat sets `visibility: hidden` on `#js_content` before hydration).
  for (const el of Array.from(root.querySelectorAll('*'))) {
    const style = (el.getAttribute('style') ?? '').toLowerCase();
    if (/display\s*:\s*none\b/.test(style)) {
      el.remove();
    }
  }
}

export function detectWeChatPaywallWarning(doc: Document): ClipWarning[] {
  const payPanel = doc.querySelector('#js_pay_panel, .pay_area, .js_pay_content_tips');
  if (!payPanel) return [];
  const style = (payPanel.getAttribute('style') ?? '').toLowerCase();
  if (/display\s*:\s*none\b/.test(style)) return [];
  const text = stripZeroWidth(payPanel.textContent?.trim() ?? '');
  if (!text) return [];
  return [
    {
      code: 'wechat_paywall_truncated',
      message: '检测到当前微信公众号文章存在付费/合集截断，仅将保存页面当前可见部分。',
    },
  ];
}

export const wechatAdapter: SiteAdapter = {
  id: 'wechat',

  match(url: URL, doc: Document): boolean {
    return isWeChatArticleHost(url) && Boolean(doc.querySelector('#js_content'));
  },

  extract(doc: Document, url: URL): ExtractedPage {
    const contentEl = doc.querySelector('#js_content');
    const clone = (contentEl ? contentEl.cloneNode(true) : doc.createElement('div')) as Element;

    normalizeWeChatSubtree(clone, doc);

    const ogUrl = getMetaContent(doc, 'meta[property="og:url"]');
    const canonicalUrl = cleanWeChatArticleUrl(url.toString(), ogUrl);

    const title =
      stripZeroWidth(doc.querySelector('#activity-name')?.textContent?.trim() ?? '') ||
      getMetaContent(doc, 'meta[property="og:title"]') ||
      stripZeroWidth(doc.title.trim()) ||
      '未命名微信文章';

    const siteName =
      stripZeroWidth(doc.querySelector('#js_name')?.textContent?.trim() ?? '') ||
      getMetaContent(doc, 'meta[property="og:site_name"]') ||
      '微信公众号';

    const author = extractWeChatAuthor(doc);
    const publishedAt = parseWeChatPublishDate(doc.querySelector('#publish_time')?.textContent);
    const excerpt =
      getMetaContent(doc, 'meta[property="og:description"]') ??
      getMetaContent(doc, 'meta[name="description"]');
    const coverImage = normalizeWeChatImageUrl(getMetaContent(doc, 'meta[property="og:image"]')) ?? undefined;

    const { root, imageUrls } = serializeDomToHtmlNode(clone, canonicalUrl);
    const warnings = detectWeChatPaywallWarning(doc);

    return {
      adapterId: 'wechat',
      mode: 'article',
      title,
      url: canonicalUrl,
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
