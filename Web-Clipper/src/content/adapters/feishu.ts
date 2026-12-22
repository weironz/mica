/**
 * SiteAdapter for Feishu / Lark Docs (`*.feishu.cn`, `*.larksuite.com`, `*.larkoffice.com`).
 * Normalizes Feishu docx block DOM (`docx-heading*-block`, `docx-code-block`,
 * `docx-quote_container-block`, `docx-callout-block`, `docx-bullet-block`,
 * `docx-ordered-block`, `docx-todo-block`, `docx-image-block`) into clean
 * semantic HTML for Rust `md-wasm`.
 */

import { extractImageUrlFromElement, serializeDomToHtmlNode, stripZeroWidth } from '../dom-to-htmlnode.js';
import type { ClipWarning, ExtractedPage } from '../../shared/types.js';
import type { SiteAdapter } from '../registry.js';

function isFeishuHost(hostname: string): boolean {
  return (
    hostname.endsWith('.feishu.cn') ||
    hostname === 'feishu.cn' ||
    hostname.endsWith('.larksuite.com') ||
    hostname.endsWith('.larkoffice.com')
  );
}

function getCleanBlockText(el: Element): string {
  return stripZeroWidth(el.textContent ?? '').replace(/\r\n/g, '\n').trim();
}

function normalizeFeishuBlocks(container: Element, doc: Document, baseUrl: string): Element {
  const out = doc.createElement('div');
  const blocks = Array.from(
    container.querySelectorAll(
      '.docx-heading1-block, .docx-heading2-block, .docx-heading3-block, .docx-heading4-block, .docx-heading5-block, .docx-heading6-block, .docx-text-block, .docx-code-block, .docx-quote_container-block, .docx-callout-block, .docx-bullet-block, .docx-ordered-block, .docx-todo-block, .docx-image-block, .docx-divider-block, .docx-table-block',
    ),
  );

  if (blocks.length === 0) {
    const clone = container.cloneNode(true) as Element;
    for (const img of Array.from(clone.querySelectorAll('img'))) {
      const resolved = extractImageUrlFromElement(img, baseUrl);
      if (resolved) img.setAttribute('src', resolved);
    }
    return clone;
  }

  let currentList: HTMLUListElement | HTMLOListElement | null = null;
  let currentListType: 'ul' | 'ol' | 'todo' | null = null;

  const flushList = (): void => {
    if (currentList) {
      out.appendChild(currentList);
      currentList = null;
      currentListType = null;
    }
  };

  for (const block of blocks) {
    // Skip nested blocks already captured inside quote/callout/table parents
    if (
      block.parentElement?.closest(
        '.docx-quote_container-block, .docx-callout-block, .docx-table-block',
      ) &&
      !block.matches('.docx-quote_container-block, .docx-callout-block, .docx-table-block')
    ) {
      continue;
    }

    const cls = block.className;

    // Headings
    const headingMatch = cls.match(/docx-heading([1-6])-block/);
    if (headingMatch) {
      flushList();
      const text = getCleanBlockText(block);
      if (text) {
        const h = doc.createElement(`h${headingMatch[1]}`);
        h.textContent = text;
        out.appendChild(h);
      }
      continue;
    }

    // Code block
    if (cls.includes('docx-code-block')) {
      flushList();
      const clone = block.cloneNode(true) as Element;
      const langText = stripZeroWidth(
        clone.querySelector('.code-block-header-lang, .docx-code-block-lang, [data-lang]')?.textContent?.trim() ??
          clone.getAttribute('data-lang') ??
          '',
      ).toLowerCase();
      for (const chrome of Array.from(
        clone.querySelectorAll('.code-block-header, .docx-code-block-header, .code-block-line-number, .ace-line-number, button'),
      )) {
        chrome.remove();
      }
      const lines = Array.from(clone.querySelectorAll('.ace-line, .code-line'));
      const codeText =
        lines.length > 0
          ? lines.map((l) => stripZeroWidth(l.textContent ?? '')).join('\n')
          : stripZeroWidth(clone.textContent ?? '');
      const pre = doc.createElement('pre');
      const code = doc.createElement('code');
      if (langText && langText !== 'plain text' && langText !== 'plaintext') {
        code.setAttribute('class', `language-${langText}`);
      }
      code.textContent = codeText.replace(/^\n+|\n+$/g, '');
      pre.appendChild(code);
      out.appendChild(pre);
      continue;
    }

    // Quote / Callout
    if (cls.includes('docx-quote_container-block') || cls.includes('docx-callout-block')) {
      flushList();
      const text = getCleanBlockText(block);
      if (text) {
        const bq = doc.createElement('blockquote');
        for (const line of text.split('\n').filter(Boolean)) {
          const p = doc.createElement('p');
          p.textContent = line;
          bq.appendChild(p);
        }
        out.appendChild(bq);
      }
      continue;
    }

    // Divider
    if (cls.includes('docx-divider-block')) {
      flushList();
      out.appendChild(doc.createElement('hr'));
      continue;
    }

    // Image
    if (cls.includes('docx-image-block')) {
      flushList();
      const img = block.querySelector('img');
      if (img) {
        const resolved = extractImageUrlFromElement(img, baseUrl);
        if (resolved) {
          const cleanImg = doc.createElement('img');
          cleanImg.setAttribute('src', resolved);
          const alt = img.getAttribute('alt')?.trim();
          if (alt) cleanImg.setAttribute('alt', alt);
          out.appendChild(cleanImg);
        }
      }
      continue;
    }

    // Table
    if (cls.includes('docx-table-block')) {
      flushList();
      const table = block.querySelector('table');
      if (table) {
        out.appendChild(table.cloneNode(true));
      }
      continue;
    }

    // Lists & Todos
    if (cls.includes('docx-bullet-block') || cls.includes('docx-ordered-block') || cls.includes('docx-todo-block')) {
      const kind = cls.includes('docx-ordered-block')
        ? 'ol'
        : cls.includes('docx-todo-block')
          ? 'todo'
          : 'ul';
      if (currentListType !== kind) {
        flushList();
        currentList = doc.createElement(kind === 'ol' ? 'ol' : 'ul');
        currentListType = kind;
      }
      const li = doc.createElement('li');
      if (kind === 'todo') {
        const cb = doc.createElement('input');
        cb.setAttribute('type', 'checkbox');
        const checked =
          Boolean(block.querySelector('input[type="checkbox"]:checked, .todo-checked, [data-checked="true"]')) ||
          cls.includes('checked');
        if (checked) cb.setAttribute('checked', '');
        li.appendChild(cb);
      }
      const text = getCleanBlockText(block);
      li.appendChild(doc.createTextNode(text));
      currentList!.appendChild(li);
      continue;
    }

    // Plain paragraph
    flushList();
    const pClone = block.cloneNode(true) as Element;
    const p = doc.createElement('p');
    for (const child of Array.from(pClone.childNodes)) {
      p.appendChild(child);
    }
    if (getCleanBlockText(p)) {
      out.appendChild(p);
    }
  }

  flushList();
  return out;
}

export const feishuAdapter: SiteAdapter = {
  id: 'feishu',

  match(url: URL, doc: Document): boolean {
    if (!isFeishuHost(url.hostname)) return false;
    return Boolean(
      doc.querySelector('.page-main-item, .docx-root-block, .bear-web-x-container, [data-record-id]'),
    );
  },

  extract(doc: Document, url: URL): ExtractedPage {
    const container =
      doc.querySelector('.docx-root-block, .page-main-item, .bear-web-x-container') ?? doc.body;
    const cleanUrl = `${url.origin}${url.pathname}`;
    const normalized = normalizeFeishuBlocks(container, doc, cleanUrl);
    const { root, imageUrls } = serializeDomToHtmlNode(normalized, cleanUrl);

    const title =
      stripZeroWidth(
        doc.querySelector('.page-block-header .ace-line, .docx-page-block-title, h1')?.textContent?.trim() ?? '',
      ) ||
      stripZeroWidth(doc.title.replace(/\s*-\s*(飞书云文档|Lark Docs)\s*$/, '').trim()) ||
      '飞书文档';

    const warnings: ClipWarning[] = [];
    const hasVirtualScroll = Boolean(
      doc.querySelector('.virtual-list-placeholder, .docx-virtual-scroll-placeholder, .render-unit-wrapper'),
    );
    if (hasVirtualScroll) {
      warnings.push({
        code: 'feishu_virtual_scroll',
        message: '飞书长文档采用虚拟滚动渲染，若正文不完整请先滚动浏览全文后再剪藏，或使用「选中内容」模式。',
      });
    }

    return {
      adapterId: 'feishu',
      mode: 'article',
      title,
      url: cleanUrl,
      siteName: '飞书文档',
      contentNode: root,
      imageUrls,
      hasSelection: false,
      warnings,
    };
  },
};
