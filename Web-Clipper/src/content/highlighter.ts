/**
 * On-demand page Highlighter overlay (injected via `activeTab` + `scripting.executeScript`,
 * zero permanent `<all_urls>` host permission).
 * Uses an isolated Shadow DOM floating pill so host page styles never clash.
 */

import { getExtApi } from '../shared/browser.js';
import type { PageHighlight } from '../shared/types.js';

interface HighlighterController {
  active: boolean;
  toggle: () => Promise<boolean>;
  destroy: () => void;
}

declare global {
  // eslint-disable-next-line no-var
  var __micaHighlighter: HighlighterController | undefined;
}

const HOST_ID = 'mica-clipper-highlighter-host';
const STYLE_ID = 'mica-clipper-highlighter-mark-style';

function ensureMarkStyle(): void {
  if (document.getElementById(STYLE_ID)) return;
  const style = document.createElement('style');
  style.id = STYLE_ID;
  style.textContent = `
    mark.mica-clip-hl {
      background: rgba(255, 224, 102, 0.55) !important;
      color: inherit !important;
      border-radius: 3px;
      padding: 0 2px;
      cursor: pointer;
      transition: background 0.12s ease;
    }
    mark.mica-clip-hl:hover {
      background: rgba(255, 196, 61, 0.8) !important;
    }
  `;
  (document.head ?? document.documentElement).appendChild(style);
}

function unwrapAllMarks(): void {
  for (const mark of Array.from(document.querySelectorAll('mark.mica-clip-hl'))) {
    const parent = mark.parentNode;
    if (!parent) continue;
    while (mark.firstChild) {
      parent.insertBefore(mark.firstChild, mark);
    }
    parent.removeChild(mark);
  }
}

async function sendBg<T>(msg: unknown): Promise<T> {
  const api = getExtApi();
  if (!api?.runtime?.sendMessage) {
    throw new Error('扩展运行时不可用');
  }
  return (await api.runtime.sendMessage(msg)) as T;
}

function createController(): HighlighterController {
  let active = false;
  let hostEl: HTMLDivElement | null = null;
  let countSpan: HTMLSpanElement | null = null;
  let highlights: PageHighlight[] = [];

  const pageUrl = window.location.href;

  function updatePillCount(): void {
    if (countSpan) {
      countSpan.textContent = `已高亮 ${highlights.length} 处`;
    }
  }

  function wrapRangeIfSimple(range: Range, id: string): void {
    try {
      const mark = document.createElement('mark');
      mark.className = 'mica-clip-hl';
      mark.dataset.micaHlId = id;
      mark.title = '点击取消此条 Mica 高亮';
      mark.addEventListener('click', (e) => {
        if (!active) return;
        e.preventDefault();
        e.stopPropagation();
        const parent = mark.parentNode;
        if (parent) {
          while (mark.firstChild) parent.insertBefore(mark.firstChild, mark);
          parent.removeChild(mark);
        }
        void sendBg<{ ok: true; highlights: PageHighlight[] }>({
          type: 'REMOVE_PAGE_HIGHLIGHT',
          payload: { url: pageUrl, id },
        }).then((res) => {
          if (res?.ok) {
            highlights = res.highlights;
            updatePillCount();
          }
        });
      });
      range.surroundContents(mark);
    } catch {
      // Cross-element ranges cannot be wrapped with surroundContents; text highlight is still saved.
    }
  }

  const onMouseUp = (ev: MouseEvent): void => {
    if (!active) return;
    if (hostEl && ev.composedPath().includes(hostEl)) return;
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return;
    const text = sel.toString().trim();
    if (text.length < 2) return;

    const range = sel.getRangeAt(0).cloneRange();
    sel.removeAllRanges();

    void sendBg<{ ok: true; highlights: PageHighlight[] }>({
      type: 'ADD_PAGE_HIGHLIGHT',
      payload: { url: pageUrl, text },
    }).then((res) => {
      if (res?.ok) {
        highlights = res.highlights;
        const added = highlights[highlights.length - 1];
        if (added) {
          wrapRangeIfSimple(range, added.id);
        }
        updatePillCount();
      }
    });
  };

  function mountPill(): void {
    if (hostEl) return;
    hostEl = document.createElement('div');
    hostEl.id = HOST_ID;
    hostEl.style.position = 'fixed';
    hostEl.style.right = '20px';
    hostEl.style.bottom = '20px';
    hostEl.style.zIndex = '2147483647';

    const shadow = hostEl.attachShadow({ mode: 'open' });
    shadow.innerHTML = `
      <style>
        .pill {
          display: flex;
          align-items: center;
          gap: 10px;
          padding: 8px 12px;
          background: #22201d;
          color: #f7f6f3;
          border-radius: 99px;
          font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif;
          font-size: 12.5px;
          box-shadow: 0 10px 28px rgba(0, 0, 0, 0.28);
          user-select: none;
        }
        .dot { width: 8px; height: 8px; border-radius: 50%; background: #ffd43b; }
        .count { font-weight: 600; }
        .hint { color: #b5b0a6; font-size: 11.5px; }
        button {
          border: 1px solid rgba(255,255,255,0.2);
          background: rgba(255,255,255,0.1);
          color: #fff;
          border-radius: 99px;
          padding: 3px 10px;
          font-size: 11.5px;
          cursor: pointer;
        }
        button:hover { background: rgba(255,255,255,0.2); }
      </style>
      <div class="pill">
        <span class="dot"></span>
        <span class="count" id="hl-count">已高亮 0 处</span>
        <span class="hint">划选文字即可摘录，打开扩展即可一键剪藏</span>
        <button id="hl-clear" type="button">清空</button>
        <button id="hl-exit" type="button">退出</button>
      </div>
    `;

    countSpan = shadow.getElementById('hl-count') as HTMLSpanElement;
    shadow.getElementById('hl-clear')?.addEventListener('click', () => {
      unwrapAllMarks();
      void sendBg({ type: 'CLEAR_PAGE_HIGHLIGHTS', payload: { url: pageUrl } }).then(() => {
        highlights = [];
        updatePillCount();
      });
    });
    shadow.getElementById('hl-exit')?.addEventListener('click', () => {
      controller.destroy();
    });

    (document.body ?? document.documentElement).appendChild(hostEl);
  }

  const controller: HighlighterController = {
    get active() {
      return active;
    },
    async toggle() {
      if (active) {
        controller.destroy();
        return false;
      }
      active = true;
      ensureMarkStyle();
      mountPill();
      document.addEventListener('mouseup', onMouseUp, true);
      try {
        const res = await sendBg<{ ok: true; highlights: PageHighlight[] }>({
          type: 'GET_PAGE_HIGHLIGHTS',
          payload: { url: pageUrl },
        });
        if (res?.ok) {
          highlights = res.highlights;
          updatePillCount();
        }
      } catch {
        // non-fatal
      }
      return true;
    },
    destroy() {
      active = false;
      document.removeEventListener('mouseup', onMouseUp, true);
      hostEl?.remove();
      hostEl = null;
      countSpan = null;
    },
  };

  return controller;
}

if (!globalThis.__micaHighlighter) {
  globalThis.__micaHighlighter = createController();
}
void globalThis.__micaHighlighter.toggle();
