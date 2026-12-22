# Mica Web Clipper 整体架构与详细设计方案（定稿）

> **状态**：方案 A 已确认（薄 TypeScript 外壳 + 复用同仓 Rust `crates/md-wasm`）；含微信公众号（`mp.weixin.qq.com`）实测调研结论与专项设计。
> **关联文档**：可行性评估与竞品调研见 [evaluation.md](evaluation.md)；Mica API 契约见 [docs/dev/api.md](../docs/dev/api.md)。

---

## 1. 设计目标、原则与一期边界

### 1.1 核心目标
为 Mica 提供一套**单一代码库、三端上架（Chrome / Microsoft Edge / Firefox）**的浏览器剪藏扩展，满足：
1. **语法单一真相源**：复用意图明确的同仓 Rust 引擎（`crates/md-core` → `crates/md-wasm`），杜绝维护第二套 HTML → Markdown 语法实现，确保剪藏文档与 Mica 编辑器、导出、Round-Trip 契约 100% 一致。
2. **默认即具备微信公众号高质量采集能力**：将 `mp.weixin.qq.com` 作为内置一等公民站点适配器，原生解决懒加载占位图、`mmbiz.qpic.cn` 防盗链、底部推荐噪点、代码块行号污染与元数据提取。
3. **零全站警告、快速过审**：严格遵循 Manifest V3 最小权限原则（默认 `activeTab`，不索取 `<all_urls>`），同步满足 Chrome Web Store、Edge Add-ons 与 Firefox AMO（含 Rust/WASM 可复现源码构建）全部审核政策。
4. **严格遵守 Mica 数据不变量与安全边界**：
   - `folder` 是唯一容器，`page` 是叶子；
   - `e2ee_v1` 端到端加密工作区一期严禁扩展明文写入或存储密钥；
   - 仅使用 MIT / Apache-2.0 生态或自研代码，严禁引入 AGPL-3.0 代码。

### 1.2 一期（MVP）范围 vs 刻意不做

| 类别 | 一期（MVP）纳入 | 一期刻意不做（留二期按需评估） |
| --- | --- | --- |
| **浏览器支持** | Chrome、Microsoft Edge、Firefox（MV3） | Safari（需 Xcode / Apple 开发者年费封装） |
| **剪藏模式** | 智能正文（Article）、选中内容（Selection）、纯书签（Bookmark）、一键复制规范 Markdown | 网页常驻荧光笔多段划线标注（Highlighter） |
| **站点适配** | 通用网页（`defuddle` MIT）+ **微信公众号专项适配器** + 可扩展站点注册表 | 数十个站点的复杂用户自定义模板 DSL |
| **认证与多端** | 多自托管服务器 + PAT（API 令牌）+ `/api/health` 连通校验 | 共享 Web `HttpOnly` Cookie 刷新（防竞态）；桌面端 `127.0.0.1` 本地监听桥接 |
| **图片处理** | 秒级建页 + 后台 Worker 并发转存图片（服务端空 Referer 直拉 + 浏览器抓取回退） | 端到端加密工作区 `MCEF` 分块加密附件上传 |
| **AI 能力** | 无（保持纯剪藏单一用途与轻体积） | 侧边栏 AI 对话 / 自动摘要 |

---

## 2. 微信公众号文章实测结论（第一手证据）

为确认微信公众号文章在通用剪藏逻辑下是否“默认可用”，我们对真实公众号文章进行了浏览器实机 DOM 探针与图床 HTTP 防盗链实测（样本：`https://mp.weixin.qq.com/s?__biz=MzIyMDE3MzE2Mw==&mid=2247485205&...`，《第56天｜IB 交付前的健康底账》，公众号：听风行疆）。

### 2.1 实测暴露的 6 个真实坑点（证明不能只靠通用 Readability）

1. **视口外图片默认是 SVG 占位图（必然丢图）**：
   - 实测首屏外的第 2 张正文图片在未滚动时，`src` 为 `data:image/svg+xml,...`（1x1 占位图，`class="... js_img_placeholder wx_img_placeholder"`），真实高清 URL 藏在 `data-src` 中；只有滚动进入视口后微信 JS 才把 `src` 替换为真图并拼接 `&tp=webp&wxfrom=5&wx_lazy=1`。
   - 对照 [crates/md-core/src/html/paste.rs](../crates/md-core/src/html/paste.rs#L333-L339) 的 `clean_src()`：**所有 `data:` URL 会被直接丢弃**。如果通用逻辑不主动将 `data-src` 提升为 `src`，未滚动到底的长文将会丢掉大部分图片！
2. **`mmbiz.qpic.cn` 防盗链静默返回「2 KB 假图」（直接留外链必裂）**：
   - 我们对实测抓到的微信正文图片 URL 发起两次真实 HTTP `HEAD` 探测：
     - **不带 `Referer`（空 Referer）**：返回 `HTTP 200`，`Content-Type: image/png`，`Content-Length: 219,495`（**真图原字节**）。
     - **带第三方域名 `Referer: https://example.com/`**：同样返回 `HTTP 200`，但变为 `Content-Type: image/jpeg`，`Content-Length: 2,090`（**微信“此图片来自微信公众平台未经允许不可引用”防盗链拦截假图**）。
   - **关键推论**：
     - 绝对不能只保留 `mmbiz.qpic.cn` 外链——一旦在 Mica Web 端打开就会全变成防盗链假图；
     - **好消息**：Mica 服务端现成的 `fetch_and_store_image_url`（[crates/api-server/src/routes/files.rs](../crates/api-server/src/routes/files.rs#L601-L670)）由服务端 `reqwest` 出站，天然**不带第三方 `Referer`**，直接拿到 219 KB 真 PNG！这让插件在**不申请 `<all_urls>` 跨域权限**的前提下，也能 100% 转存微信公众号图片！
3. **图片 URL 无文件后缀且带 `#imgIndex=N` 锚点**：
   - 实测图 1 `data-src` 形如 `https://mmbiz.qpic.cn/sz_mmbiz_png/.../640?from=appmsg&watermark=1#imgIndex=0`，既无 `.png` 后缀，也无 `data-type` / `wx_fmt` 参数，格式信息仅位于路径 `sz_mmbiz_png` 或响应头 `Content-Type`。
4. **正文外噪点紧邻正文极易被通用算法误吸入**：
   - `.rich_media_area_primary_inner` 下，`#img-content`（正文）紧邻 `#content_bottom_area`（合集付费卡片 `#js_pay_panel`、3 篇合集文章推荐目录、“上一篇 / 下一篇”导航）以及固定底栏 `#js_article_bottom_bar`。通用 Readability 按文本密度打分，极易把合集推荐目录当成正文末尾一并吸入。
5. **公众号特有元数据与纯净链接与正文分离**：
   - 标题在 `#activity-name`（`document.title` 初始为“微信公众平台”，延迟更新）；
   - 公众号名在 `#js_name`、原创作者在 `.rich_media_meta_text` / `meta[name="author"]`、发布时间在 `#publish_time`、封面图在 `meta[property="og:image"]`；
   - 分享链接带有大量追踪参数（`mpshare`, `scene`, `srcid`, `sharer_shareinfo*`），而 `meta[property="og:url"]` 提供了纯净规范链接。
6. **微信排版结构与常见变体**：
   - 本篇实测中，微信将 3 个列表项拆成了 3 个独立 `<ul class="list-paddingleft-1"><li><section>...</section></li></ul>`；全网其他技术公众号还大量存在微信自带代码块 `.code-snippet__fix`（把行号放在 `ul.code-snippet__line-index` 中）、零宽字符 `\u200b`、以及付费/合集截断卡片 `#js_pay_panel`（本篇实测仅公开前 58%）。

> [!IMPORTANT]
> **结论**：通用 Readability / Defuddle 无法开箱即用地稳定采集微信公众号。因此，**本设计将 `WeChatAdapter`（`mp.weixin.qq.com`）内置为 Phase 1 默认出厂能力**，用户装好插件即可一键无痛剪藏微信公众号文章与图片。

---

## 3. 整体系统架构与仓库组织

### 3.1 分层架构图

```mermaid
flowchart TB
  subgraph Page["目标网页上下文 (临时按需注入, 无 Token)"]
    Entry["Content Extractor 入口"]
    Reg["SiteAdapterRegistry (站点适配器注册表)"]
    WX["WeChatAdapter (mp.weixin.qq.com)"]
    Gen["GenericAdapter (Defuddle MIT 兜底)"]
    Sel["SelectionAdapter (鼠标选区克隆)"]
    Norm["DOM Normalizer (补全 URL / data-src / 序列化 HtmlNode JSON)"]

    Entry --> Reg
    Reg --> WX
    Reg --> Gen
    Reg --> Sel
    WX --> Norm
    Gen --> Norm
    Sel --> Norm
  end

  subgraph Ext["扩展沙箱上下文 (extension://, CSP: wasm-unsafe-eval)"]
    Popup["Popup UI (原生 HTML/CSS + 轻量 TS)"]
    Options["Options 设置页 (多服务器 / PAT / 默认目录)"]
    WasmBridge["Markdown Engine Bridge (crates/md-wasm)"]
    SW["Background Worker (Service Worker / Event Page)"]
    Store["chrome.storage.local (服务器配置 / PAT / 剪藏任务队列)"]

    Popup <--> WasmBridge
    Popup -- "ClipCommand" --> SW
    Options <--> Store
    SW <--> Store
  end

  subgraph Server["Mica API Server (云端 / 自托管)"]
    EpHealth["GET /api/health"]
    EpWs["GET /api/workspaces + GET .../views"]
    EpImport["POST .../documents/import/markdown"]
    EpRehost["POST .../documents/{doc}/rehost-image"]
    EpImportUrl["POST .../files/import-url"]
  end

  Norm -- "ExtractedPayload (HtmlNode + Meta + Images)" --> Popup
  SW -- "Bearer PAT" --> EpHealth
  SW -- "Bearer PAT" --> EpWs
  SW -- "Step 1: 秒级落库 Markdown" --> EpImport
  SW -- "Step 2A: 空 Referer 服务端抓图 / 单块替换" --> EpImportUrl
  SW -- "Step 2B: 浏览器侧抓字节直传" --> EpRehost
```

### 3.2 目录结构（统一归位 `Web-Clipper/`）

遵循 Mica 仓库现有的多产物独立发版模式（参照 [docs/ops/sdk-release.md](../docs/ops/sdk-release.md) 的 `packages/mica-md-js` 模式），插件文档、源码、构建脚本与打包配置统一归入仓库根下的 `Web-Clipper/` 目录：

```text
Web-Clipper/
├── evaluation.md                 # 已保存：可行性评估与竞品调研报告
├── design.md                     # 本文档：定稿整体架构与详细设计方案
├── README.md                     # 开发、本地加载调试与发版说明
├── BUILD.md                      # Firefox AMO 审核专用可复现构建指南
├── package.json                  # 极简依赖：defuddle (MIT), esbuild, typescript
├── tsconfig.json
├── assets/
│   └── icons/                    # 16 / 32 / 48 / 128 PNG（复用 docs/brand/ 品牌标志）
├── manifests/
│   ├── base.json                 # 公共 MV3 清单字段
│   ├── chromium.json             # Chrome / Edge 差异（background.service_worker）
│   └── firefox.json              # Firefox 差异（background.scripts + gecko.id + data_collection）
├── scripts/
│   ├── build.mjs                 # 产出 dist/chromium、dist/firefox 与发布 .zip
│   └── package-amo-source.sh     # 打包含 crates/md-core + crates/md-wasm 的 AMO 源码包
├── src/
│   ├── shared/
│   │   ├── browser.ts            # Chrome / Firefox 极薄 API 适配层（零重量级 polyfill）
│   │   ├── types.ts              # 消息协议、配置、任务状态与 API DTO 类型
│   │   ├── storage.ts            # 服务器/PAT/默认收集箱/最近剪藏记录持久化
│   │   ├── mica-api.ts           # Mica HTTP API 客户端（health/workspaces/views/import/rehost）
│   │   └── md-engine.ts          # 封装 crates/md-wasm：initWeb + htmlToMarkdown + properties
│   ├── content/
│   │   ├── index.ts              # 按需注入入口，根据模式调度提取器
│   │   ├── dom-to-htmlnode.ts    # DOM → crates/md-core 规范 HtmlNode JSON + 相对 URL 绝对化
│   │   ├── registry.ts           # SiteAdapter 注册表（URL 匹配 → 对应适配器）
│   │   └── adapters/
│   │       ├── wechat.ts         # 微信公众号（mp.weixin.qq.com）专项适配器
│   │       ├── generic.ts        # 通用网页适配器（基于 defuddle MIT）
│   │       └── selection.ts      # 网页当前鼠标选区提取器
│   ├── background/
│   │   ├── index.ts              # Worker 生命周期、右键菜单、快捷键、消息路由
│   │   └── clip-pipeline.ts      # 两阶段异步剪藏执行器与图片并发转存队列
│   ├── popup/
│   │   ├── popup.html
│   │   ├── popup.css             # 沿用 Mica 暖灰纸张色板与极简排版
│   │   └── popup.ts              # 瞬开交互、预览字数/图片数、保存与复制 Markdown
│   └── options/
│       ├── options.html
│       ├── options.css
│       └── options.ts            # 多自托管服务器管理、PAT 校验、权限管理与历史记录
└── tests/
    ├── fixtures/
    │   └── wechat-sample.html    # 脱敏的微信公众号真实结构回归样本（含 data-src / code-snippet / pay_panel）
    ├── wechat-adapter.test.mjs   # 微信适配器与真实 md-wasm 端到端转换单测
    ├── dom-to-htmlnode.test.mjs  # URL 绝对化、属性过滤、节点序列化单测
    └── clip-pipeline.test.mjs    # 两阶段入库与图片转存回退逻辑单测（Mock API）
```

> [!NOTE]
> **与仓库门禁的兼容性**：[scripts/check-file-size.sh](../scripts/check-file-size.sh) 仅扫描 `crates/*/src` 与 `clients/mica_rust/src`；`Web-Clipper/dist/` 与 `Web-Clipper/node_modules/` 加入 `.gitignore`（不触发 `check-ignored-sources.sh` 对跟踪源码的告警）；插件使用独立 Tag `mica-clipper-vX.Y.Z` 发版，完全不影响主应用 `vX.Y.Z` 发布链。

---

## 4. 核心管线详细设计

### 4.1 站点适配器注册表（`SiteAdapterRegistry`）

参考 Mica 编辑器中 `render_atomic_block` 的“注册表优先、未命中走通用兜底”设计，所有网页提取器统一实现如下接口：

```ts
export interface ExtractedPage {
  title: string;
  url: string;                  // 归一化后的纯净永久链接（去追踪参数）
  author?: string;
  siteName?: string;            // 微信公众号即公众号名称，如 "听风行疆"
  publishedAt?: string;         // 尽量归一化为 YYYY-MM-DD 或原始发布时间
  excerpt?: string;             // 摘要（书签模式与描述元数据）
  coverImage?: string;          // 封面图 URL（og:image）
  contentNode: HtmlNode;        // 符合 crates/md-core::html::paste::HtmlNode 的 JSON 树
  imageUrls: string[];          // 清洗后正文内全部外链图片 URL（去重有序）
  warnings: ClipWarning[];      // 如 "wechat_paywall_truncated"（付费/合集截断提醒）
}

export interface SiteAdapter {
  readonly id: string;
  match(url: URL, doc: Document): boolean;
  extract(doc: Document, url: URL): ExtractedPage;
}
```

调度顺序：
1. 若用户选择了 **「选中内容（Selection）」** 且页面存在非空 `window.getSelection()` → 走 `SelectionAdapter`（克隆选区 `Range.cloneContents()`，即使在微信页面也执行微信图片 `data-src` 与代码块清洗规则）；
2. 若用户选择了 **「纯书签（Bookmark）」** → 仅提取元数据与摘要，不解析正文 DOM；
3. 若用户选择了 **「智能正文（Article）」** → 按注册顺序匹配 `SiteAdapter`（当前首项为 `WeChatAdapter`），未命中则回退至 `GenericAdapter`（`defuddle`）。

### 4.2 微信公众号专项适配器（`WeChatAdapter`）确定性规则

匹配条件：`url.hostname === "mp.weixin.qq.com"` 且文档存在 `#js_content`。

| 步骤 | 处理规则 | 解决的实测问题 |
| --- | --- | --- |
| **1. 精确锁定正文** | 克隆 `#js_content`（绝不修改原页面 DOM），彻底隔离 `#content_bottom_area`、`#js_pay_panel`、`#js_article_bottom_bar`、`#js_pc_qr_code` 等正文外容器 | 根治合集推荐目录、底部赞赏栏混入正文 |
| **2. 付费/截断检测** | 检测 `#js_pay_panel` 或 `.pay_area` 是否存在且可见；若命中，写入 `warnings: [{ code: "wechat_paywall_truncated", message: "检测到付费/合集截断，仅将保存当前可见部分" }]` | 避免用户误以为完整保存了未解锁付费文章 |
| **3. 元数据精准提取** | - `title`：`#activity-name` → `og:title` → `document.title`<br>- `siteName`：`#js_name`<br>- `author`：`#js_author_name`（非空时）→ `.rich_media_meta_text`（排除日期/原创）→ `meta[name="author"]`<br>- `publishedAt`：`#publish_time`（解析 `2026年12月21日 09:00` → `2026-12-21`）<br>- `url`：`meta[property="og:url"]` 或保留 `__biz` / `mid` / `idx` / `sn` 剥离追踪参数<br>- `coverImage`：`meta[property="og:image"]` | 准确填充 Mica Front-matter 属性并生成干净链接 |
| **4. 懒加载图片还原** | 遍历克隆树内全部 `<img>`：<br>- 优先读取 `data-src`，其次 `src`；<br>- 丢弃仍为 `data:image/svg+xml`、空值或 1x1 追踪像素的占位图；<br>- 规范化 URL：`http://` → `https://`，去除 `#imgIndex=N` fragment，移除 `&tp=webp` 参数以获取原 PNG/JPEG；<br>- 写回 `img.setAttribute("src", cleanUrl)` | 彻底解决未滚动长文丢图与 `paste.rs` 丢弃 `data:` 的问题 |
| **5. 微信代码块规范化** | 查找 `.code-snippet__fix` 容器：<br>- 移除行号列表 `ul.code-snippet__line-index`；<br>- 读取 `code-snippet__js` / `data-lang` 等语言提示；<br>- 抽取内部所有代码行文本，重组为标准 `<pre><code class="language-{lang}">...</code></pre>` | 防止行号污染与代码块碎成多段纯文本 |
| **6. 列表与嵌套清洗** | - 合并连续相邻且均仅含单层列表项的 `ul.list-paddingleft-1`；<br>- 移除 `display: none` / `visibility: hidden`（注意：微信在渲染前常给 `#js_content` 本身设 `visibility: hidden`，**不可**误删根节点）的隐藏噪点与 `mp-common-profile` 公众号推广名片；<br>- 清理微信编辑器残留的零宽字符（`\u200b`、`\ufeff`）与纯空装饰节点 | 还原紧凑干净的 GFM 列表与段落 |
| **7. 媒体卡片降级** | 对 `<mp-common-mpaudio>` / 音频 / 视频卡片，提取标题转为简洁引用提示（如 `> 🎵 音频：{title}`），避免静默消失或输出乱码 | 保留信息上下文 |

### 4.3 DOM → `HtmlNode` JSON → Rust `md-wasm` 转换契约

为保证 100% 遵循 [crates/md-core/src/html/paste.rs](../crates/md-core/src/html/paste.rs#L25-L49) 的线格式：
- `dom-to-htmlnode.ts` 将清洗后的 DOM 根节点递归序列化为极简 `HtmlNode` JSON：
  - 文本节点：`{ "t": textContent }`
  - 元素节点：`{ "e": tagName.toLowerCase(), "a": { ...白名单属性 }, "c": [ ...children ] }`
    - **白名单属性**（只保留 `paste.rs` 真正消费的属性，大幅减小消息体）：`href`（用 `new URL(val, pageUrl)` 补全绝对地址）、`src`（绝对地址）、`alt`、`class`、`style`（仅保留粗体/斜体/删除线/字重相关声明）、`start`、`type`、`checked`、`data-lang`、`data-language`、`data-code-language`、`lang`、`data-math`、`data-math-source`、`data-math-display`、`display`、`encoding`。
    - 跳过 `<script>`、`<style>`、`<noscript>`、`<template>`、`<svg>`（非公式内联图标）、`<iframe>`、`<button>`、`<form>`。
- 在 Popup / Background（扩展沙箱内）调用同仓 `crates/md-wasm`：
  1. `htmlToMarkdown(JSON.stringify(contentNode))` → 生成严格满足 CommonMark/GFM Round-Trip 不变量的规范 Markdown 正文；
  2. 使用 `md-wasm` 的 `properties({ op: "upsert", ... })` 按用户勾选的元数据构建标准 YAML Front-matter：
     ```yaml
     ---
     source: https://mp.weixin.qq.com/s?__biz=...
     author: w6901620
     site: 听风行疆
     published: 2026-12-21
     clipped: 2026-12-22
     tags:
       - 剪藏
       - 微信文章
     ---
     ```
     （与 Mica `CAP-12` Front-matter 属性面板及文件夹数据库表格视图天然无缝联动！）

### 4.4 两阶段异步入库与图片防盗链双通道转存

```mermaid
sequenceDiagram
  participant Popup as Popup UI
  participant SW as Background Worker
  participant API as Mica API Server
  participant CDN as 外部图床 (如 mmbiz.qpic.cn)

  Popup->>SW: CLIP_SAVE { server, wsId, parentFolderId, title, icon, markdown, rehostImages }
  SW->>API: POST /api/workspaces/{ws}/documents/import/markdown
  API-->>SW: 200 { document, view, snapshot (含 image block_id 与 url 列表) }
  SW-->>Popup: 立即返回成功 + 文档打开链接 (弹窗可随时关闭)

  opt rehostImages == true 且存在外链图片块
    Note over SW: 后台并发池 (concurrency = 4) 逐块转存
    loop 每个外链 image block (block_id, url)
      alt 通道 A (默认零额外权限，微信图床实测 100% 命中)
        SW->>API: POST .../documents/{doc}/rehost-image?block_id={id}&file_name={name}&source_url={url}
        API->>CDN: 服务端空 Referer 出站拉图 (8s 超时 + SSRF 校验)
        CDN-->>API: 200 真图字节 (如 219KB PNG)
        API-->>SW: 200 单块 UpdateBlock + WS 实时广播
      else 通道 B (服务端拉不到: 内网图 / 海外 CDN / 需登录态)
        Note over SW: 若用户已开启可选跨域抓图权限或当前页已抓取字节
        SW->>CDN: 浏览器侧 fetch 字节
        SW->>API: POST .../documents/{doc}/rehost-image?block_id={id}&file_name={name} (body=bytes)
        API-->>SW: 200 单块 UpdateBlock + WS 实时广播
      end
    end
    SW->>SW: 更新最近剪藏记录中的转存进度 (成功 N / 失败 M)
  end
```

**为什么「通道 A（服务端 `source_url`）优先 + 通道 B（浏览器传字节）回退」是最优解？**
1. **默认零额外浏览器权限就能完美转存微信公众号图片**：我们在 §2.1 实测证实，服务端空 Referer 请求 `mmbiz.qpic.cn` 直接拿到完整原图，扩展无需在安装时索取 `<all_urls>` 或 `mmbiz.qpic.cn` 权限！
2. **绝不阻断与不丢图**：文档在第一步即已安全落库；每张图独立原子更新（`UpdateBlock`），单张失败自动保留原外链并在历史记录中标明，且支持用户在历史记录里点一次「重试未转存图片」。
3. **自动同步到已打开的 Mica 客户端**：服务端 `rehost_image` 完成后会直接调用 `ws::broadcast_applied_update`（[images.rs](../crates/api-server/src/routes/documents/images.rs#L168)），桌面端与 Web 端打开页面时无需刷新即可看到图片逐张落盘生效。

---

## 5. 服务端最小配套变更（向后 100% 兼容）

为配合上述两阶段剪藏流，Mica 服务端仅需 **2 处极小、无破坏性、无 DB 迁移的增量增强**：

1. **`ImportMarkdownRequest` 新增可选 `icon` 字段**（[crates/api-server/src/routes/documents/mod.rs](../crates/api-server/src/routes/documents/mod.rs#L102-L107) & [crud.rs](../crates/api-server/src/routes/documents/crud.rs#L249-L261)）：
   - 添加 `#[serde(default)] icon: Option<String>`，并在 `InsertPage` 中透传 `icon: payload.icon.as_deref()`（做长度与空白规范化校验），剪藏时可默认附带 `🔖` 或用户选择的图标。
2. **`rehost_image` 兼容可选 `source_url` 参数**（[crates/api-server/src/routes/documents/images.rs](../crates/api-server/src/routes/documents/images.rs#L116-L175)）：
   - 保持现有「客户端 POST 原始图片字节 (`!body.is_empty()`)」行为 100% 不变；
   - 当 `body.is_empty()` 且查询参数提供 `source_url` 时，直接复用同仓现成的 `files::fetch_and_store_image_url`（已内置 DNS Pinning SSRF 防护、8s 超时、SHA-256 去重与配额事务），并走同一段单块 `UpdateBlock` + WS 广播逻辑！
   - 若服务端拉取失败（如 CN 服务器访问海外图床超时或需登录 401/403），返回清晰的 4xx/502 错误码，供插件自动切入通道 B 回退。
3. **补充生产 CORS 兼容性回归测试**：
   - 在 `crates/api-server` 集成测试中验证：`Environment::Production` 且 `CORS_ALLOWED_ORIGINS` 为空时，携带 `Origin: chrome-extension://...` / `moz-extension://...` 与 `Authorization: Bearer <PAT>` 的 `GET` / `POST` 请求正常通过且返回 200。

---

## 6. UI / UX 与交互设计

沿用 Mica 的暖灰纸张色板与紧凑清爽风格（纯原生 HTML/CSS，无前端框架，Popup 宽度 `380px`，打开延迟 < 30ms）：

### 6.1 Popup 弹窗布局
1. **顶栏**：Mica 图标 + 当前已连服务器域名（带连通状态点）+ 右侧「设置 ⚙」按钮；
2. **上下文提示条（按需出现）**：
   - 微信公众号付费截断时显示暖黄提示：“检测到文章存在付费/合集截断，将保存当前可见内容”；
   - 未配置服务器时显示引导卡（仍可直接使用底部「复制 Markdown」离线兜底）；
3. **剪藏模式切换（分段控件）**：`智能正文` ｜ `选中内容`（无选区时置灰）｜ `纯书签`；
4. **标题与属性表单**：
   - 图标（默认 `🔖`，可点击替换）+ 可编辑页面标题；
   - **保存到**：工作区下拉框（`e2ee_v1` 加密工作区带 `🔒` 标注并置灰）+ 目标文件夹选择器（仅列根目录与 `folder`，支持按名称过滤、记忆上次位置）；
   - 标签输入框（逗号/回车添加 tag chip，写入 Front-matter `tags`）；
   - 折叠区「元数据与预览」：展示提取到的 `url`、`site`、`author`、`published`、正文字数与图片数量，提供开关「自动转存外链图片到 Mica（默认开启）」；
5. **底栏双动作**：
   - 次按钮：**「复制 Markdown」**（绿勾反馈，支持纯离线桌面端直接 `Ctrl+V`）；
   - 主按钮：**「保存到 Mica」**（成功后切换为「已保存 · 在 Mica 中打开 ↗」，后台继续完成图片转存）。

### 6.2 快捷入口与 Options 设置页
- **右键菜单**：在网页任意位置提供「剪藏整页到 Mica」「保存为书签到 Mica」，选中文本时额外出现「剪藏选中内容到 Mica」；
- **快捷键**：默认注册 `_execute_action` 快捷键（`Alt+Shift+M`，可在浏览器扩展快捷键页自定义）；
- **Options 设置页**：
  - **多服务器管理**：添加/切换/删除多个自托管或官方 Mica 服务器（URL + PAT + 一键「测试连接」，添加时动态调用 `permissions.request` 申请该单一域名的访问权）；
  - **默认规则**：每个服务器记住默认工作区与收集箱文件夹、默认标签、默认是否转存图片；
  - **可选增强权限**：提供默认关闭的「允许浏览器抓取跨域/防盗链/内网图片（当服务端拉图失败时回退）」开关，用户主动勾选时才按需申请对应主机权限；
  - **最近剪藏记录（保留最近 30 条）**：显示保存时间、标题、目标工作区、图片转存结果（如 `图片 2/2 已转存`）及单条失败重试按钮。

---

## 7. 跨浏览器 MV3 清单、权限与安全模型

### 7.1 权限与 CSP 设计（零全站警告）

```json
{
  "manifest_version": 3,
  "name": "Mica Web Clipper",
  "version": "0.1.0",
  "permissions": [
    "activeTab",
    "scripting",
    "storage",
    "contextMenus"
  ],
  "optional_host_permissions": [
    "https://*/*",
    "http://*/*"
  ],
  "content_security_policy": {
    "extension_pages": "script-src 'self' 'wasm-unsafe-eval'; object-src 'self';"
  }
}
```

- **Chrome / Edge 差异清单（`manifests/chromium.json`）**：
  ```json
  {
    "background": {
      "service_worker": "background.js",
      "type": "module"
    }
  }
  ```
- **Firefox 差异清单（`manifests/firefox.json`）**：
  ```json
  {
    "background": {
      "scripts": ["background.js"],
      "type": "module"
    },
    "browser_specific_settings": {
      "gecko": {
        "id": "web-clipper@mica.app",
        "strict_min_version": "121.0",
        "data_collection_permissions": {
          "required": ["none"]
        }
      }
    }
  }
  ```

### 7.2 安全不变量
1. **凭据零暴露给网页**：PAT 令牌仅保存在扩展沙箱的 `storage.local` 且仅由 Background / Options 读取，**严禁**通过消息或全局变量传入 Content Script。
2. **远程代码零加载**：`mica_md_bg.wasm` 与全部 JS/CSS 静态打包在扩展压缩包内，通过 `runtime.getURL("wasm/mica_md_bg.wasm")` 加载初始化。
3. **跨异步归属校验**（对齐 [docs/dev/async-review-checklist.md](../docs/dev/async-review-checklist.md)）：切换当前服务器或重新加载目录树时，异步回调必须校验 `server_id` / `request_seq`，丢弃陈旧响应，防止串服务器显示目录。
4. **隐私政策**：在 [crates/api-server/legal/privacy.md](../crates/api-server/legal/privacy.md) 补充浏览器扩展独立条款（说明仅在用户主动触发时将所选网页内容提交至用户配置的 Mica 服务器，零遥测/零历史收集），供三大商店审核填写。

---

## 8. 构建、Firefox AMO 源码打包与验证矩阵

### 8.1 构建与打包链路
1. **编译 Rust WASM**：复用 [scripts/build-md-npm.sh](../scripts/build-md-npm.sh)（受 [scripts/check-md-wasm-toolchain.sh](../scripts/check-md-wasm-toolchain.sh) 精确锁死 `wasm-bindgen` 版本），产出 `mica_md.js` + `mica_md_bg.wasm`；
2. **打包扩展产物**（`node Web-Clipper/scripts/build.mjs`）：
   - 用 `esbuild` 分别打包 `content.js`（IIFE，适配 `scripting.executeScript`）、`background.js`（ESM）、`popup.js`（ESM）、`options.js`（ESM）；
   - 复制静态 HTML/CSS/图标与 `wasm/mica_md_bg.wasm`；
   - 合并 `manifests/base.json` + 对应平台清单，生成：
     - `Web-Clipper/dist/chromium/` 与 `mica-web-clipper-chromium-vX.Y.Z.zip`（同时提交 Chrome Web Store 与 Edge Add-ons）；
     - `Web-Clipper/dist/firefox/` 与 `mica-web-clipper-firefox-vX.Y.Z.zip`（提交 Firefox AMO）；
3. **生成 Firefox AMO 可复现源码包**（`bash Web-Clipper/scripts/package-amo-source.sh`）：
   - 自动归档最小自包含源码集：`rust-toolchain.toml`、`Cargo.toml`（裁剪或完整 workspace 声明）、`Cargo.lock`、`crates/md-core/`、`crates/md-wasm/`、`crates/mica-board/`（若 `md-core` 依赖）、`Web-Clipper/`（不含 `node_modules` 与 `dist`）与根目录 `BUILD.md`；
   - 在干净环境实跑 `BUILD.md` 验证产物完整可复现，彻底规避 AMO “包含预编译 WASM 缺少源码”的驳回。

### 8.2 测试与验收矩阵

| 层级 | 测试内容 | 验收标准 |
| --- | --- | --- |
| **Rust 服务端测试** | `import/markdown` 可选 `icon` 字段、`rehost_image` `source_url` 服务端拉图（含 SSRF 拦截用例）、生产 `CorsLayer` 扩展 `Origin` 请求回归 | `cargo test -p mica-api-server` 全绿（真实 Postgres） |
| **插件单元测试** (`node --test`) | 1. **WeChatAdapter 回归**：加载实测公众号脱敏 HTML，验证懒加载 `data-src` 还原、`.code-snippet__fix` 去行号、单条 `ul` 合并、`#content_bottom_area` 剥离、`#js_pay_panel` 警告触发、纯净 `og:url` 提取；<br>2. **真 `md-wasm` 联动**：DOM → `HtmlNode` → 真实 `mica-md` WASM → 验证 Markdown Round-Trip 与 YAML Front-matter 合法；<br>3. **两阶段入库管线**：Mock API 验证建页失败回滚提示、单图转存失败降级保留外链与通道 A→B 自动回退 | 全部自动化测试通过，零 skipped |
| **三端真机实测** | Chrome、Edge、Firefox 分别加载 `dist/chromium` 与 `dist/firefox`：<br>1. 实剪用户提供的微信公众号链接；<br>2. 实剪带代码块与公式的技术博客（如 GitHub / Wikipedia / MDN）；<br>3. 验证 Mica Web/桌面端实时收到新页面、YAML 属性面板正确显示、**微信公众号图片在 Mica 内正常加载（非 2 KB 防盗链假图）** | 三浏览器全路径实测通过，无 Console 报错与权限泄漏 |

---

## 9. 分阶段实施里程碑

1. **M1 — 服务端最小配套与契约验收**：`ImportMarkdownRequest.icon`、`rehost_image` `source_url` 回退与扩展 `Origin` 回归测试 + 更新 `docs/dev/api.md`。
2. **M2 — 提取内核与微信公众号适配器**：搭建 `Web-Clipper/` 工程、集成 `crates/md-wasm` 与 `defuddle`、完成 `WeChatAdapter` / `GenericAdapter` / `SelectionAdapter` / `dom-to-htmlnode` 及全套单元测试。
3. **M3 — 扩展交互与两阶段入库流水线**：完成 `Background Worker`、`Popup UI`、`Options 设置页`、多服务器 PAT 管理、右键菜单、快捷键与图片并发转存队列。
4. **M4 — 跨浏览器打包、AMO 源码包验证与文档收口**：完成 `build.mjs`、`package-amo-source.sh`、`BUILD.md`、隐私政策补充及 Chrome / Edge / Firefox 三端验收清单，准备提交商店审核。
