# Mica Web Clipper 方案评估报告

针对为 Mica 构建支持 **Chrome、Microsoft Edge、Firefox** 的浏览器剪藏插件（Web Clipper），本报告从**浏览器扩展底层机制**、**是否用 Rust 编写**、**五大同类产品拆解与许可证红线**、**Mica 现有资产对接**以及**三大插件商店上架限制**五个维度给出完整评估与推荐方案。

---

## 1. 浏览器插件是如何工作的？也是用 Rust 写的吗？

### 1.1 浏览器扩展的底层标准（WebExtension Manifest V3）

现代桌面浏览器（Chrome、Edge、Firefox、Brave、Arc 等）均已统一到 **WebExtension Manifest V3 (MV3)** 标准。一套代码库约 **95% 的逻辑可三端共用**，仅清单文件 `manifest.json` 存在少量跨浏览器字段差异。

一个剪藏扩展由 4 个隔离运行的部分组成：

```mermaid
flowchart LR
  subgraph Tab["目标网页上下文 (不可信页面)"]
    DOM["网页真实 DOM / 选区"] --> CS["Content Script (必须是 JS/TS)"]
  end

  subgraph Ext["扩展沙箱上下文 (extension://)"]
    Popup["Popup 弹窗 UI (选工作区 / 文件夹 / 属性 / 模式)"]
    SW["Background Worker (持 PAT 令牌 / 调 API / 异步转存图片)"]
    WASM["mica-md WASM (Rust HTML 转 Markdown + 属性注入)"]
  end

  subgraph Backend["Mica 服务端 / 本地端"]
    API["Mica API Server (import/markdown + rehost-image)"]
  end

  CS -- "清洗后的 DOM JSON + 元数据" --> Popup
  Popup <--> WASM
  Popup -- "剪藏任务指令" --> SW
  SW -- "Bearer PAT 请求" --> API
```

1. **`manifest.json`（扩展清单）**：声明权限、入口与安全策略（CSP）。Chrome 与 Edge 同属 Chromium 内核，安装包几乎 100% 通用；Firefox 仅需在构建时将后台配置由 `background.service_worker` 兼容为双字段（同时保留 `service_worker` 与 `scripts`），并补充 `browser_specific_settings.gecko.id`。
2. **Content Script（内容脚本 —— 必须是 JS/TS）**：按需注入到当前网页中，读取页面真实 DOM、用户鼠标选区、计算样式、懒加载图片地址及网页元数据（OpenGraph / JSON-LD）。
   - **为什么这一层不能纯用 Rust？** WebAssembly 无法脱离 JS 直接访问浏览器 DOM API；且注入到第三方网页时受目标网站自身的 CSP（Content Security Policy）限制，许多严格网站（如 GitHub、银行、飞书等）会直接拦截页面上下文中的 WASM 编译。
3. **Popup / Side Panel（交互界面）**：点击浏览器工具栏图标弹出的独立小页面（运行在 `chrome-extension://` 或 `moz-extension://` 协议下，不受目标网页 CSP 干扰），用于选择服务器、工作区、目标文件夹、修改标题/属性标签并触发保存。
4. **Background Service Worker / Event Page（后台脚本）**：事件驱动、空闲自动休眠（不能靠内存全局变量存状态，需存 `storage.local`）。负责统一保管认证 Token、发起网络请求、处理右键快捷剪藏，并在弹窗关闭后继续在后台完成多张图片的转存上传。

### 1.2 技术栈选型：纯 TS vs 全量 Rust vs「薄 TS + Rust `md-wasm` 混合」

5 款主流参考插件（Notion、Obsidian、AFFiNE、两款 AppFlowy Clipper）**全部采用 100% TypeScript / JavaScript 编写，零 Rust**。

但核查 Mica 现有代码库后发现，**Mica 拥有一个其它竞品都没有的现成杀手锏**：
- [crates/md-core/src/html/paste.rs](../crates/md-core/src/html/paste.rs) 已经在纯 Rust（`crates/md-core`）中实现了高保真 `html_to_markdown` 引擎（近期刚针对网页结构打磨过 `article`/`section`/`div` 段落、GFM 表格、`<pre><code data-lang>` 代码语言识别、KaTeX/MathML/`data-math-source` 公式还原，且严格满足 Mica **CommonMark/GFM Round-Trip 不变量**）。
- [crates/md-wasm/src/markdown.rs](../crates/md-wasm/src/markdown.rs#L58-L66)（即已发布 npm 的 `mica-md` SDK）**已经将 `htmlToMarkdown(domJson)` 和 `properties(requestJson)` 编译为 WASM 导出**，且受门禁严格控制在 **288 KiB** 预算内。

三种实现方案的工程取舍如下：

| 方案 | 架构分工 | 优势 | 劣势 / 风险 | 结论 |
| --- | --- | --- | --- | --- |
| **方案 A（推荐）：薄 TS 壳 + 复用现成 Rust `md-wasm`** | **TS**：WebExtension API 胶水、网页 DOM 提取与正文降噪、极简原生 HTML/CSS 弹窗 UI；<br>**Rust (`crates/md-wasm`)**：在扩展沙箱内执行 `htmlToMarkdown` 与 YAML Front-matter `properties` 序列化 | 1. **语法单一真相源**：剪藏产出的 Markdown 与编辑器粘贴引擎 100% 同源，公式/表格/转义零分叉（遵循 [single-source](../docs/single-source/README.md) 原则）；<br>2. **瞬开体验**：弹窗无重型前端框架或画布开销（< 30ms 打开）；<br>3. `md-wasm` 已现成可用 | Firefox AMO 上架时，上传的源码包须同时附上 `crates/md-core` + `crates/md-wasm` 源码与 Cargo 构建脚本（同仓极易自动化） | **强烈推荐** |
| **方案 B：100% 纯 TypeScript** | 正文提取与 HTML→Markdown（如 `Turndown` / `Defuddle`）全用 JS 库，不引入 `.wasm` | 包体积最小（~80 KiB）；无需声明 `'wasm-unsafe-eval'`；Firefox AMO 审查只需 `npm ci && npm run build` | **违背单一语法实现原则**：第三方 JS Markdown 转换器在 LaTeX 公式、复杂表格、反斜杠转义上与 `md-core` 必然产生方言偏差 | 备选（仅当想彻底省去 AMO 的 Rust 编译复现时） |
| **方案 C：重度全栈 Rust WASM（含 UI 画布）** | 连 Popup 界面、浏览器 API 绑定、HTTP 请求全部用 Rust (`nsh` / `web-sys`) 编译为 WASM | 语言表面统一 | **刻意不用**：扩展 Popup 每次点击即创建、失焦即销毁，加载数 MB 画布 WASM 会有肉眼可见的冷启动延迟与小弹窗焦点/IME 问题；对几十行就能写完的 `chrome.*` API 强套 `wasm-bindgen` 胶水纯属过度工程 | **淘汰** |

---

## 2. 五大参考产品深度拆解与许可证红线

| 产品 / 仓库 | 开源与许可证 | 核心提取管线 | 写入通道 | 值得借鉴之处 | 缺陷 / 刻意不学的点 |
| --- | --- | --- | --- | --- | --- |
| **Notion Web Clipper** | 闭源 | 早期简单 DOM 抓取 → 服务端私有转换 | 直连 Notion Cloud API | **极简交互路径**：点开即选工作区与位置，两步完成保存，默认自动填入来源 URL 属性 | 正文降噪极差（常把导航栏、广告、评论区一锅端）；不支持选区剪藏与转换前预览；公式与代码块经常破损 |
| **Obsidian Web Clipper** (`obsidianmd/obsidian-clipper`) | 开源 (**MIT**) | 自研 **Defuddle**（早期为 Mozilla Readability）+ Turndown + 模板引擎 | `obsidian://` URI 唤起本地客户端写入本地 `.md` 文件 | **目前行业标杆**：`Defuddle` 对现代 SPA、代码块去行号、MathML/LaTeX 公式、GitHub/Reddit/ArXiv 等站点提取质量极高；元数据自动映射 YAML Front-matter；支持网页选区高亮剪藏 | 纯本地文件耦合（未装桌面端无法剪藏入库，且受 OS URL 长度限制需借剪贴板中转）；默认申请 `<all_urls>` 全站权限导致警告重 |
| **AFFiNE Web Clipper** | 部分开源 (MIT / 商业混合) | Readability 类提取 → BlockSuite 块序列化 + 媒体资源抓取 | 本地/云端工作区同步接口 | 重视**离线可用性**：把网页外链图片抓取转存进工作区存储层，避免原网页失效后图片裂开 | 转换层强耦合内部编辑器块结构（Mica 可直接走权威 Markdown 导入接口，无需在插件侧耦合 `yrs` CRDT） |
| **clipper-for-appflowy** (`alexrosepizant`) | 开源 (**MIT**) | 直接 Fork 自 `obsidian-clipper` | 改造输出层对接 AppFlowy 云端 / 自托管 API | 证明了「Obsidian 级前端正文提取 + 云端/自托管 REST API 入库」路线完全可行，且已通过 Chrome / Firefox 审核上架 | 保留了较多 Obsidian 本地文件概念的历史包袱，模板配置偏重 |
| **AppFlowy-Web-Clipper** (`AppFlowy-IO`) | 开源 (**⚠️ AGPL-3.0**) | 基于上述思路演进 + AppFlowy AI 摘要/对话 | AppFlowy Cloud / 自托管 API | 展示了在侧边栏中结合工作区 AI 做网页一键摘要的产品形态 | **许可证污染红线（见下）**；绑定重权限与常驻注入脚本 |

> [!CAUTION]
> **开源许可证红线**：`AppFlowy-IO/AppFlowy-Web-Clipper` 采用 **AGPL-3.0** 强传染性许可证，而 Mica 全仓与公开 SDK 均为 **`MIT OR Apache-2.0`**。开发 Mica Web Clipper 时**严禁复制或衍生该 AGPL 仓库的任何代码**！如需复用成熟的网页正文降噪库，应选用 Apache-2.0 的 `@mozilla/readability` 或 MIT 许可证的 `defuddle`（Obsidian 官方提取器）。

---

## 3. 与 Mica 现有架构的无缝对接盘点

核对 [docs/dev/api.md](../docs/dev/api.md) 与服务端源码后可以确认：**Mica 服务端已经具备剪藏所需的几乎全部核心接口，甚至连最难的「防盗链图片客户端抓取转存」都有现成端点。**

### 3.1 认证与多服务器支持：复用现成 PAT（API 令牌）

- **现状就绪**：用户在 Mica「设置 → 账户 → API 令牌」（`CAP-14-07`，对应 `POST /api/auth/tokens`）已可一键创建个人访问令牌（PAT），通过 `Authorization: Bearer <token>` 鉴权。
- **为什么用 PAT 而不是复用 Web 端的 `HttpOnly` Cookie？**
  - Mica Web 端采用同源 `HttpOnly` Cookie + 单飞 Refresh Token 轮换（见 [docs/capabilities/14-workspace-cloud-sync-sharing.md](../docs/capabilities/14-workspace-cloud-sync-sharing.md#L9-L11)）。若浏览器插件共用或抢跑 Refresh 轮换，极易触发跨站 `SameSite` 拦截或并发刷新吊销。
  - 使用独立 PAT（如命名为 `Web Clipper - Edge`）天然无状态、长期有效、可随时在设置页单独吊销，且天然支持**在插件中添加多个自托管 Mica 服务器地址（Multi-Origin）**。
  - *体验优化（可选）*：除支持手动粘贴「服务器地址 + PAT」外，可在 Web 端提供一个轻量授权确认路由（插件点击「连接 Mica」打开 `{server}/#/authorize-clipper`，已登录用户点一次确认即可签发专用 PAT 回传给插件）。

### 3.2 目录树与两个核心数据不变量

1. **`folder` 是唯一容器，`page` 是叶子**：拉取 `GET /api/workspaces/{ws}/views` 后，插件中的保存位置选择器**只渲染工作区根节点与 `folder` 节点**，支持记忆每个工作区上次选择的默认收集箱文件夹（如 `📥 剪藏 / Inbox`）。
2. **端到端加密工作区（`e2ee_v1`）安全边界**：[crates/api-server/src/routes/documents/crud.rs](../crates/api-server/src/routes/documents/crud.rs#L231) 中的 `import_document_markdown` 已强制校验 `ensure_plaintext_workspace`，拒绝任何明文写入加密工作区。一期插件**绝不在浏览器扩展存储中留存主密钥**，遇到 `encryption_mode == "e2ee_v1"` 的工作区直接在列表中置灰并标注 `🔒 端到端加密（暂不支持扩展直剪）`。

### 3.3 正文落库 + 防盗链图片转存的「现成黄金两步流」

网页剪藏最常见的痛点是：**图片防盗链（校验 Referer / 登录 Cookie）、内网 Wiki 页面，或国内自托管服务器拉不到海外 CDN 图片**。Mica 现成的两个接口恰好完美闭环：

```mermaid
sequenceDiagram
  participant User as 用户 (Popup)
  participant CS as Content Script (网页内)
  participant SW as Background Worker (扩展后台)
  participant Server as Mica API Server

  User->>CS: 点击剪藏 (智能正文 / 选中内容 / 书签)
  CS-->>User: 返回降噪后 DOM + 元数据 (标题/作者/URL/选区)
  User->>SW: 确认保存 (经 md-wasm 转为带 YAML 属性的 Markdown)
  SW->>Server: 1. POST /api/workspaces/{ws}/documents/import/markdown
  Server-->>SW: 秒级返回 { document, view, snapshot (含各 image block_id) }
  SW-->>User: 立即提示「已保存到 Mica」并提供打开链接
  loop 后台异步转存每张外链图片 (弹窗关闭亦不中断)
    SW->>SW: 浏览器侧 fetch 图片字节 (享浏览器网络与缓存)
    SW->>Server: 2. POST .../documents/{doc}/rehost-image?block_id={id}&file_name={name}
    Note over Server: SHA-256 去重落库 + 单块原子 UpdateBlock + WS 实时广播
  end
```

- **第一步（毫秒级落库）**：调用现成 [crates/api-server/src/routes/documents/crud.rs](../crates/api-server/src/routes/documents/crud.rs#L219-L269) 的 `POST /api/workspaces/{ws}/documents/import/markdown`，将网页元数据写成顶部 YAML Front-matter（如 `url`、`author`、`clipped_at`、`tags`，自动联动 Mica 页面属性面板与文件夹数据库表视图）。
- **第二步（零阻塞图片持久化）**：直接复用现成 [crates/api-server/src/routes/documents/images.rs](../crates/api-server/src/routes/documents/images.rs#L110-L175) 的 `POST /api/workspaces/{ws}/documents/{doc}/rehost-image`。即便某张图抓取超时或失败，文档里依然保留原始外链图片，**绝不会因为一张图卡死整篇剪藏**。
- **服务端唯一建议顺手补的小增强（几行代码）**：
  1. 给 `ImportMarkdownRequest` 增加可选的 `icon: Option<String>`（允许剪藏时直接把 `🔖` 或站点图标带入 `InsertPage`）；
  2. 写一个集成测试确认生产环境 `CorsLayer::new()`（[crates/api-server/src/main.rs](../crates/api-server/src/main.rs#L357-L380)）面对携带 `Origin: chrome-extension://...` / `moz-extension://...` + `Authorization: Bearer` 的请求正常放行（拥有目标域名 `host_permissions` 的扩展后台 `fetch` 本身不受浏览器侧 CORS 拦截，只需确保服务端中间件不主动拒接陌生 `Origin` 头）。

### 3.4 纯离线桌面端（本地 SQLite Vault）如何兼顾？

Mica 桌面离线模式的真相源是本地 `store.db`（`yrs` CRDT SQLite 库，而非裸 `.md` 文件夹，见 [docs/features/vault-mode.md](../docs/features/vault-mode.md#L8)），且桌面客户端目前未监听本地端口。
- **一期最小充分解（零桌面改动）**：插件内置 **「一键复制为 Mica Markdown / 下载 `.md`」** 按钮。纯离线桌面用户点击复制后切回 Mica 按 `Ctrl+V`，即可 100% 无损还原标题、代码块、公式与表格。
- **二期按需扩展**：若未来纯离线静默入库呼声高，可在桌面端设置中增加默认关闭的「本地剪藏桥接（`127.0.0.1` 端口 + 本机配对 Bearer Token）」，让插件像连云端 API 一样直写本地库（刻意不用 `mica://` URL 传正文，规避 Windows 自定义协议 2KB–32KB 长度截断与无图片能力的硬伤）。

---

## 4. 上架三大插件市场的限制、费用与审核避坑指南

支持 **Chrome Web Store**、**Microsoft Edge Add-ons**、**Firefox Add-ons (AMO)** 完全可行，但扩展商店审核比普通 Web 发布严格得多，以下是关键规则对照与设计期的避坑手段：

### 4.1 三大商店基础政策对照表

| 维度 | Chrome Web Store | Microsoft Edge Add-ons | Firefox Add-ons (AMO) |
| --- | --- | --- | --- |
| **开发者注册费** | **一次性 \$5 美元**（需外币信用卡） | **免费**（Microsoft Partner Center） | **免费** |
| **安装包格式** | MV3 `.zip` | MV3 `.zip`（与 Chrome 几乎同包） | MV3 `.zip` / `.xpi`（含 `gecko.id`） |
| **常规审核耗时** | 几小时 ～ 3 个工作日（若申全站权限会延长至 1～2 周） | 1 ～ 7 个工作日 | 自动初审几分钟～数小时 + **人工源码抽检/复审**（数天） |
| **WASM 支持** | 支持，须在 `manifest.json` 声明 `'wasm-unsafe-eval'` CSP | 同 Chrome | 同 Chrome |
| **源码提交要求** | 无需提交源码（但严禁代码混淆） | 无需提交源码（有权限说明框） | **强制要求同时上传完整源码 `.zip` + 可复现构建指南** |
| **隐私政策要求** | **强制填写公开可访问的隐私政策 URL** 及数据用途问卷 | **强制填写隐私政策 URL** | 需填写隐私政策与 `data_collection_permissions` 数据收集声明 |

### 4.2 必须在架构设计期规避的 4 条审核红线

1. **权限最小化红线（决定过审速度从「2 周」缩短到「半天」）**
   - **大忌**：像部分竞品那样在 `manifest.json` 直接写死 `"host_permissions": ["<all_urls>"]`。安装时会弹出刺眼的「读取和更改您在所有网站上的所有数据」警告，且在三大商店都会触发最高级别的人工安全排队审核。
   - **正确做法**：
     - 默认权限只声明 `"permissions": ["activeTab", "scripting", "storage", "contextMenus"]`。`activeTab` 仅在用户**主动点击插件图标、快捷键或右键菜单时**临时授予当前标签页的 DOM 读取权，安装时**零全站隐私警告**。
     - 将 `"optional_host_permissions": ["https://*/*", "http://*/*"]` 设为**按需动态权限**：当用户在插件中填写自己的自托管服务器（如 `https://mica.myteam.com`）时，调用 `permissions.request({ origins: ["https://mica.myteam.com/*"] })` 仅申请该服务器域名的后台通信权；若用户主动开启「增强跨域防盗链图片直抓」，再按需授权图片源读取权限。

2. **MV3 严格禁止任何远程代码（Remote Hosted Code）**
   - 所有 JS、CSS、图标与 `mica_md_bg.wasm` 必须 **100% 静态打包在扩展压缩包内**，严禁从 CDN 加载脚本或 `.wasm`，严禁出现 `eval()` / `new Function()`。
   - 使用 Rust `md-wasm` 时，在 `manifest.json` 中显式声明：
     ```json
     "content_security_policy": {
       "extension_pages": "script-src 'self' 'wasm-unsafe-eval'; object-src 'self';"
     }
     ```

3. **Firefox AMO 的「可复现构建（Reproducible Build）」铁律**
   - Firefox AMO 规定：只要扩展包含 TypeScript 编译产物、Vite/esbuild 打包产物或 **Rust 编译出的 `.wasm` 二进制**，每次发版上传 `.xpi` 时**必须同步上传源码包（Source Code Archive）**。
   - **关键坑点**：**不能**在源码包里只放从 npm 下载的预编译 `mica_md_bg.wasm`！AMO 人工审查员会在干净的 Ubuntu 容器里按你的 `BUILD.md` 从零编译 Rust → WASM → JS Bundle，并校验产物一致性。
   - **同仓天然优势**：如果将插件源码放在本仓库 `Web-Clipper/` 或 `packages/mica-clipper/` 下，我们可以像 `scripts/build-md-npm.sh` 一样提供一个打包脚本，一键将 `crates/md-core`、`crates/md-wasm`、插件源码、`Cargo.lock`、`rust-toolchain.toml` 与确定性一键构建脚本打包成 AMO 源码包（依托现有的 [scripts/check-md-wasm-toolchain.sh](../scripts/check-md-wasm-toolchain.sh) 精确锁死 `wasm-bindgen` 版本）。

4. **单一用途与隐私披露合规**
   - 商店要求扩展严格遵守「单一用途原则（Single Purpose）」——即「将用户主动选择的网页内容保存到用户的 Mica 工作区」。
   - 扩展内零遥测、零第三方分析 SDK；公开隐私政策页面可直接复用或补充 [crates/api-server/legal/privacy.md](../crates/api-server/legal/privacy.md) 的对应条款（明确说明网页内容仅在用户触发剪藏时传输至用户自己配置的 Mica 服务器）。

---

## 5. 推荐的分期最小充分解（MVP → 进阶）

遵循仓库「按需求实现最小充分解，不为假想需求预先加层」的原则，建议分两期推进：

### Phase 1（MVP 上架版 —— 干净、极快、三端一次过审）
- **目录与构建**：使用独立 tag（如 `mica-clipper-vX.Y.Z`）发版，不耦合主应用 `vX.Y.Z` 发版链；采用 **TypeScript + 现成 `crates/md-wasm` + 轻量构建器（esbuild / Vite）**，一键产出 `dist/chromium`（Chrome & Edge 共用）与 `dist/firefox` + `amo-source.zip`。
- **四大核心剪藏模式**：
  1. **智能正文（Article）**：基于 MIT/Apache-2.0 提取引擎剥离广告与导航栏，保留代码块语言、LaTeX 公式、GFM 表格，经 `md-wasm` 输出纯净 Markdown；
  2. **选中内容（Selection）**：仅剪藏网页中鼠标框选的富文本片段（同时支持网页右键菜单「剪藏选中内容到 Mica」）；
  3. **纯书签（Bookmark）**：仅保存标题、摘要与原始链接属性，不抓正文；
  4. **离线兜底（Copy Markdown）**：一键复制带 YAML Front-matter 的规范 Markdown 到剪贴板（免登录即可给本地离线桌面端使用）。
- **工作区投递体验**：
  - 支持多自托管服务器 + PAT 配置（带 `/api/health` 连通性探测）；
  - 选择明文工作区与目标 `folder`（自动过滤 `page`、标记置灰 `e2ee_v1` 加密工作区、记忆默认收集箱）；
  - 自动填充 YAML Front-matter 属性（`url`、`author`、`clipped_at`、自定义 `tags`）；
  - 秒级调用 `import/markdown` 创建页面 + 后台 Worker 异步 `rehost-image` 转存页面图片。

### Phase 2（按真实使用反馈选做）
- **网页一键免手填授权**：在 Mica Web 端增加授权确认页，省去用户去设置页手动复制粘贴 PAT 的步骤；
- **多段荧光笔高亮剪藏（Highlighter）**：参考 Obsidian Web Clipper，在长文网页上划线多处后合并剪藏为引用块列表；
- **自定义站点模板 / AI 一键摘要**：接入工作区已配置的 `/api/ai/complete` 在剪藏时可选生成 `summary` 属性；
- **桌面离线直连桥接**：按需为桌面端提供本地 `127.0.0.1` 配对入库通道。
