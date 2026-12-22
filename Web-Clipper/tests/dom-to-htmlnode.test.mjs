import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';
import { parseHTML } from 'linkedom';

import { serializeDomToHtmlNode } from '../dist/test-bundle/dom.js';
import { composeClippedMarkdown } from '../dist/test-bundle/mdEngine.js';
import { extractPage } from '../dist/test-bundle/registry.js';

const require = createRequire(import.meta.url);
const mdWasm = require('../../packages/mica-md-js/dist/node/mica_md.js');

test('serializeDomToHtmlNode resolves relative links/images, drops 1x1 pixels, and preserves KaTeX math', () => {
  const { document } = parseHTML(`
    <div id="root">
      <p>Read <a href="/docs/guide">Guide</a> and <a href="javascript:alert(1)">bad</a>.</p>
      <img src="/img/diagram.png" alt="Arch" />
      <img width="1" height="1" src="https://tracker.example.com/pixel.gif" />
      <p>Formula: <span class="katex"><annotation encoding="application/x-tex">E = mc^2</annotation></span></p>
      <script>console.log("xss")</script>
    </div>
  `);

  const rootEl = document.getElementById('root');
  const { root, imageUrls } = serializeDomToHtmlNode(rootEl, 'https://example.org/blog/post-1');

  assert.deepEqual(imageUrls, ['https://example.org/img/diagram.png']);

  const md = mdWasm.htmlToMarkdown(JSON.stringify(root));
  assert.ok(md.includes('[Guide](https://example.org/docs/guide)'), md);
  assert.ok(!md.includes('javascript:alert'), md);
  assert.ok(md.includes('![Arch](https://example.org/img/diagram.png)'), md);
  assert.ok(!md.includes('tracker.example.com'), md);
  assert.ok(md.includes('\\(E = mc^2\\)'), md);
  assert.ok(!md.includes('console.log'), md);
});

test('GenericAdapter extracts article via defuddle and supports bookmark mode cleanly', () => {
  const { document, window } = parseHTML(`
    <!doctype html>
    <html>
      <head>
        <title>Rust WASM Extensions</title>
        <meta property="og:description" content="Building MV3 extensions with Rust and WASM." />
        <meta name="author" content="Alice" />
      </head>
      <body>
        <nav><a href="/">Home</a><a href="/pricing">Pricing</a></nav>
        <article>
          <h1>Rust WASM Extensions</h1>
          <p>WebAssembly lets you reuse one authoritative Rust engine across desktop, web, and browser extensions.</p>
          <p>Manifest V3 requires declaring wasm-unsafe-eval in extension_pages CSP to instantiate local binaries safely.</p>
          <pre><code class="language-rust">fn main() { println!("hello"); }</code></pre>
        </article>
        <footer>Copyright 2026</footer>
      </body>
    </html>
  `);

  // Polyfill browser-native properties that linkedom omits so Defuddle runs cleanly in Node tests.
  if (!('styleSheets' in document)) {
    Object.defineProperty(document, 'styleSheets', { value: [], configurable: true });
  }
  if (typeof window.getComputedStyle !== 'function') {
    window.getComputedStyle = () => ({ display: 'block', visibility: 'visible', opacity: '1' });
  }
  if (!document.defaultView) {
    Object.defineProperty(document, 'defaultView', { value: window, configurable: true });
  }

  const article = extractPage(document, 'https://docs.example.com/rust-wasm', 'article', window);
  assert.equal(article.adapterId, 'generic');
  assert.equal(article.title, 'Rust WASM Extensions');
  assert.equal(article.author, 'Alice');

  const articleMd = composeClippedMarkdown(mdWasm, article, {
    mode: 'article',
    tags: ['rust'],
    clippedDate: '2026-12-22',
  });
  assert.ok(articleMd.includes('authoritative Rust engine'), articleMd);
  assert.ok(articleMd.includes('```rust'), articleMd);

  const bookmark = extractPage(document, 'https://docs.example.com/rust-wasm', 'bookmark', window);
  const bookmarkMd = composeClippedMarkdown(mdWasm, bookmark, {
    mode: 'bookmark',
    tags: ['bookmark'],
    clippedDate: '2026-12-22',
  });
  assert.ok(bookmarkMd.includes('> [Rust WASM Extensions](https://docs.example.com/rust-wasm)'), bookmarkMd);
  assert.ok(bookmarkMd.includes('Building MV3 extensions with Rust and WASM.'), bookmarkMd);
  assert.ok(!bookmarkMd.includes('fn main()'), 'bookmark mode must not include article body');
});
