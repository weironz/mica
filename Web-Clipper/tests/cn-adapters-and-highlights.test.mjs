import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import test from 'node:test';
import { parseHTML } from 'linkedom';

import { composeClippedMarkdown } from '../dist/test-bundle/mdEngine.js';
import { extractPage } from '../dist/test-bundle/registry.js';

const require = createRequire(import.meta.url);
const mdWasm = require('../../packages/mica-md-js/dist/node/mica_md.js');

test('ZhihuAdapter unwraps redirect links, restores ztext-math LaTeX, and hydrates data-actualsrc images', () => {
  const { document, window } = parseHTML(`
    <!doctype html>
    <html>
      <head><title>深入理解 CRDT - 知乎</title></head>
      <body>
        <h1 class="Post-Title">深入理解 CRDT</h1>
        <span class="AuthorInfo-name"><a class="UserLink-link">张工</a></span>
        <div class="ContentItem-time">发布于 2026-12-20 10:30</div>
        <div class="Post-RichTextContainer">
          <div class="RichText">
            <p>参考 <a href="https://link.zhihu.com/?target=https%3A%2F%2Frust-lang.org%2F">Rust 官网</a>。</p>
            <p>状态收敛公式：<span class="ztext-math" data-tex="x \\sqcup y = y \\sqcup x"></span></p>
            <img src="data:image/svg+xml,..." data-actualsrc="https://picx.zhimg.com/v2-demo.png" alt="CRDT 图示" />
            <div class="ContentItem-actions">赞同 999 评论 42</div>
          </div>
        </div>
      </body>
    </html>
  `);

  const extracted = extractPage(document, 'https://zhuanlan.zhihu.com/p/123456', 'article', window);
  assert.equal(extracted.adapterId, 'zhihu');
  assert.equal(extracted.siteName, '知乎专栏');
  assert.equal(extracted.author, '张工');
  assert.equal(extracted.publishedAt, '2026-12-20');
  assert.deepEqual(extracted.imageUrls, ['https://picx.zhimg.com/v2-demo.png']);

  const md = composeClippedMarkdown(mdWasm, extracted, {
    mode: 'article',
    tags: ['知乎'],
    clippedDate: '2026-12-22',
  });
  assert.ok(md.includes('[Rust 官网](https://rust-lang.org/)'), md);
  assert.ok(md.includes('\\(x \\sqcup y = y \\sqcup x\\)'), md);
  assert.ok(md.includes('![CRDT 图示](https://picx.zhimg.com/v2-demo.png)'), md);
  assert.ok(!md.includes('赞同 999'), md);
});

test('CsdnAdapter isolates #content_views and strips pre-numbering & copy buttons', () => {
  const { document, window } = parseHTML(`
    <!doctype html>
    <html>
      <head><title>Nginx 调优实战_CSDN博客</title></head>
      <body>
        <aside>广告推荐流</aside>
        <h1 id="articleContentId" class="title-article">Nginx 调优实战</h1>
        <a class="follow-nickName">运维老李</a>
        <span class="time">2026-11-18 16:00:00</span>
        <div id="content_views">
          <p>核心配置如下：</p>
          <pre class="prism-nginx">
            <ul class="pre-numbering"><li>1</li><li>2</li></ul>
            <code class="language-nginx">worker_processes auto;\nworker_connections 4096;</code>
            <div class="hljs-button">复制</div>
          </pre>
        </div>
      </body>
    </html>
  `);

  const extracted = extractPage(document, 'https://blog.csdn.net/demo/article/details/1001', 'article', window);
  assert.equal(extracted.adapterId, 'csdn');
  assert.equal(extracted.author, '运维老李');
  assert.equal(extracted.publishedAt, '2026-11-18');

  const md = composeClippedMarkdown(mdWasm, extracted, {
    mode: 'article',
    tags: ['CSDN'],
    clippedDate: '2026-12-22',
  });
  assert.ok(md.includes('```nginx\nworker_processes auto;\nworker_connections 4096;\n```'), md);
  assert.ok(!md.includes('广告推荐流'), md);
  assert.ok(!md.includes('复制'), md);
});

test('JuejinAdapter extracts language from code-block-extension-header and removes copy chrome', () => {
  const { document, window } = parseHTML(`
    <!doctype html>
    <html>
      <head><title>TypeScript 进阶 - 掘金</title></head>
      <body>
        <h1 class="article-title">TypeScript 进阶</h1>
        <div class="author-name"><span class="name">前端小王</span></div>
        <time class="time" datetime="2026-12-01T08:00:00.000Z">2026-12-01</time>
        <div class="article-viewer">
          <div class="markdown-body">
            <style>.markdown-body { color: #333; }</style>
            <p>类型体操示例：</p>
            <pre>
              <div class="code-block-extension-header">
                <span class="code-block-extension-lang">ts</span>
                <span class="code-block-extension-copyCodeBtn">复制代码</span>
              </div>
              <code>type NonEmpty&lt;T&gt; = [T, ...T[]];</code>
            </pre>
          </div>
        </div>
      </body>
    </html>
  `);

  const extracted = extractPage(document, 'https://juejin.cn/post/7001', 'article', window);
  assert.equal(extracted.adapterId, 'juejin');
  assert.equal(extracted.siteName, '稀土掘金');
  assert.equal(extracted.author, '前端小王');
  assert.equal(extracted.publishedAt, '2026-12-01');

  const md = composeClippedMarkdown(mdWasm, extracted, {
    mode: 'article',
    tags: ['掘金'],
    clippedDate: '2026-12-22',
  });
  assert.ok(md.includes('```ts\ntype NonEmpty<T> = [T, ...T[]];\n```'), md);
  assert.ok(!md.includes('复制代码'), md);
  assert.ok(!md.includes('.markdown-body'), md);
});

test('FeishuAdapter converts docx blocks (heading, todo, code, quote) and emits virtual scroll warning', () => {
  const { document, window } = parseHTML(`
    <!doctype html>
    <html>
      <head><title>架构评审记录 - 飞书云文档</title></head>
      <body>
        <div class="page-block-header"><div class="ace-line">架构评审记录</div></div>
        <div class="docx-root-block">
          <div class="docx-heading2-block">核心结论</div>
          <div class="docx-quote_container-block">保持单一语法真相源</div>
          <div class="docx-todo-block checked"><input type="checkbox" checked />完成 MV3 最小权限设计</div>
          <div class="docx-todo-block"><input type="checkbox" />提交 Edge 商店</div>
          <div class="docx-code-block" data-lang="rust">
            <div class="code-block-header"><span class="code-block-header-lang">rust</span><button>复制</button></div>
            <div class="ace-line">fn ping() -&gt; bool { true }</div>
          </div>
          <div class="virtual-list-placeholder"></div>
        </div>
      </body>
    </html>
  `);

  const extracted = extractPage(document, 'https://team.feishu.cn/docx/AbcDef123', 'article', window);
  assert.equal(extracted.adapterId, 'feishu');
  assert.equal(extracted.title, '架构评审记录');
  assert.ok(extracted.warnings.some((w) => w.code === 'feishu_virtual_scroll'));

  const md = composeClippedMarkdown(mdWasm, extracted, {
    mode: 'article',
    tags: ['飞书'],
    clippedDate: '2026-12-22',
  });
  assert.ok(md.includes('## 核心结论'), md);
  assert.ok(md.includes('> 保持单一语法真相源'), md);
  assert.ok(md.includes('- [x] 完成 MV3 最小权限设计'), md);
  assert.ok(md.includes('- [ ] 提交 Edge 商店'), md);
  assert.ok(md.includes('```rust\nfn ping() -> bool { true }\n```'), md);
});

test('Highlighter mode composes multi-excerpt Markdown quotes with front-matter', () => {
  const extracted = {
    adapterId: 'generic',
    mode: 'highlights',
    title: '深度长文',
    url: 'https://example.org/essay',
    siteName: 'Example',
    contentNode: { e: 'body', c: [] },
    imageUrls: [],
    hasSelection: false,
    warnings: [],
  };

  const md = composeClippedMarkdown(mdWasm, extracted, {
    mode: 'highlights',
    tags: ['高亮'],
    clippedDate: '2026-12-22',
    highlights: [
      { id: '1', text: '第一段值得记住的洞见。', createdAt: '2026-12-22T01:00:00Z' },
      { id: '2', text: '第二段多行摘录\n保留换行结构。', createdAt: '2026-12-22T01:02:00Z' },
    ],
  });

  assert.match(md, /^---\n[\s\S]*source: https:\/\/example\.org\/essay/m);
  assert.ok(md.includes('摘录自 [深度长文](https://example.org/essay)'), md);
  assert.ok(md.includes('> 第一段值得记住的洞见。'), md);
  assert.ok(md.includes('> 第二段多行摘录\n> 保留换行结构。'), md);
});
