# Mica Web Clipper 商店上架资料包与 Chrome Web Store 实操指南

本文档提供可直接复制粘贴到 **Chrome Web Store**（以及 Microsoft Edge Add-ons / Firefox AMO）后台的完整中英文文案、权限理由表、隐私披露问卷清单与分步上架流程。

---

## 1. 商店商品文案（可直接复制）

### 1.1 中文商店页（简体中文 `zh_CN`）

- **名称**：`Mica Web Clipper`
- **简短说明（Chrome 限 132 字符以内）**：
  > 一键将网页文章、微信公众号内容、选中片段或书签转换为高保真 Markdown，安全保存到你的 Mica 云端或自托管工作区。
- **分类**：`生产力工具（Productivity）`
- **详细说明**：
  ```text
  Mica Web Clipper 是 Mica 知识库的官方网页剪藏扩展，帮助你在浏览网页时快速采集、整理并沉淀高质量资料。

  核心特性：
  • 高保真 Rust Markdown 引擎：内置 Mica 同源 WebAssembly Markdown 引擎，完整保留标题层级、加粗/斜体、GFM 表格、代码块语言与 LaTeX 数学公式。
  • 微信公众号文章专项优化：自动还原未滚动加载的图片、剥离代码块行号与文末推荐噪点、保留公众号名称与发布日期，并通过你的 Mica 服务器安全转存防盗链图片。
  • 三种剪藏模式 + 离线兜底：支持「智能正文」「选中内容」「纯书签」，同时提供「一键复制 Markdown」供纯离线桌面端直接粘贴使用。
  • 树形目录与元数据属性：支持选择任意工作区与多级文件夹（支持快速搜索），自动写入 source、site、author、published、clipped 与 tags 等 Front-matter 页面属性。
  • 支持多自托管服务器：可添加多个官方或自托管 Mica 实例，使用个人 API 令牌（PAT）直连。
  • 隐私优先、最小权限：默认仅使用 activeTab 权限，不申请全站数据读取权限，不收集浏览历史，零广告、零第三方统计。

  使用方式：
  1. 在你的 Mica 应用「设置 → 账户 → API 令牌」创建一个新的访问令牌（PAT）。
  2. 打开扩展设置页，填写你的 Mica 服务器地址与令牌并测试连接。
  3. 浏览任意网页时点击工具栏图标或按 Alt+Shift+M 即可保存到 Mica。
  ```

### 1.2 英文商店页（English `en` — Chrome 审核主语言建议提供）

- **Name**：`Mica Web Clipper`
- **Summary (≤ 132 chars)**：
  > Clip web articles, selections, and bookmarks into clean Markdown in your Mica cloud or self-hosted workspace.
- **Category**：`Productivity`
- **Description**：
  ```text
  Mica Web Clipper is the official browser extension for Mica, built to capture clean, structured Markdown from the web directly into your Mica workspaces.

  Key Features:
  • Authoritative Rust/WASM Markdown Engine: Uses the exact same Markdown engine as Mica (compiled to local WebAssembly) to preserve headings, inline formatting, GFM tables, fenced code blocks with language detection, and LaTeX math.
  • Dedicated WeChat Official Account Support: Restores lazy-loaded images, strips code line numbers and footer clutter, preserves publication metadata, and rehosts hotlink-protected images directly through your Mica server.
  • Flexible Clipping Modes: Clip Smart Article, Page Selection, or Bookmark — plus one-click "Copy Markdown" for offline desktop workflows.
  • Folder Tree & Page Properties: Pick any plaintext workspace and nested folder with instant search, and automatically populate YAML front-matter properties (source, site, author, published, clipped, tags).
  • Self-Hosted Friendly: Connect multiple cloud or self-hosted Mica servers using revocable Personal Access Tokens (PATs).
  • Privacy-First & Least Privilege: Uses `activeTab` instead of broad all-site permissions. Zero tracking, zero telemetry, zero remote code.

  Getting Started:
  1. Generate a Personal Access Token (PAT) in Mica under Settings → Account → API Tokens.
  2. Open the extension Options page, enter your Mica server URL and PAT, and test the connection.
  3. Click the Mica icon or press Alt+Shift+M on any page to clip directly into your workspace.
  ```

---

## 2. Chrome Web Store「隐私权做法（Privacy Practices）」填写清单

Chrome 后台审核最看重以下表单，请按表中英文内容原样填写（审核员主要读英文）：

### 2.1 单一用途说明（Single Purpose Description）
> Clip user-selected web page content (articles, selections, or bookmarks) as clean Markdown and save it to the user's configured Mica workspace or copy it to the clipboard.

### 2.2 权限理由说明表（Permission Justifications）

| 权限项 | 填写的英文审核理由（直接复制） |
| --- | --- |
| **`activeTab`** | Grants temporary read access to the currently active tab strictly when the user explicitly invokes the extension (toolbar click, keyboard shortcut, or context menu) to extract the page title, metadata, and visible article/selection DOM for clipping. |
| **`scripting`** | Injects the bundled, local content-extraction script (`content.js`) on demand into the active tab only after explicit user invocation, avoiding persistent background injection across unrelated websites. |
| **`storage`** | Stores the user's self-hosted Mica server URLs, Personal Access Tokens (PATs), default workspace/folder preferences, and recent clip history locally inside `chrome.storage.local`. |
| **`contextMenus`** | Adds right-click context menu shortcuts ("Clip article to Mica", "Clip selection to Mica", "Save bookmark to Mica") for quick clipping. |
| **`optional_host_permissions`** (`https://*/*`, `http://*/*`) | Requested dynamically at runtime only when the user configures a specific self-hosted Mica server origin (requesting only that exact origin, e.g. `https://mica.example.com/*`) or explicitly opts in to browser-side fallback image fetching in Settings. No host permissions are granted at install time. |

### 2.3 远程代码声明（Are you using remote code?）
- 选择：**`No, I am not using remote code`**
- 说明：所有 JS、CSS 与 Rust 编译生成的 `wasm/mica_md_bg.wasm` 均 100% 静态打包在扩展压缩包内部，无任何 CDN 或远程脚本加载。

### 2.4 数据使用披露问卷（Data Usage）

- **What user data do you plan to collect from users now or in the future?**
  - 勾选：**`Website content`**（网页内容：文本、图片与元数据——仅在用户主动触发剪藏时提取并发送至用户自行配置的 Mica 服务器）。
  - 其余全部**不勾选**（不收集个人身份信息、健康、财务、认证、通信、位置、浏览历史 `Web history`、用户活动监测）。
- **认证勾选（Certify the following disclosures）**—— 三项全勾：
  - [x] I do not sell or transfer user data to third parties, outside of the approved use cases
  - [x] I do not use or transfer user data for purposes that are unrelated to the item's single purpose
  - [x] I do not use or transfer user data to determine creditworthiness or for lending purposes
- **Privacy Policy URL（必填）**：
  - 填写你已部署的 Mica 实例真实隐私页公开地址：**`https://mica.cloudcele.com/privacy`**（服务端真实渲染路由，发版部署最新服务端后即同步显示本次新增的「浏览器扩展（Mica Web Clipper）」条款），或直接填写 GitHub 仓库的公开隐私页（已包含最新扩展条款）：**`https://github.com/weironz/mica/blob/main/crates/api-server/legal/privacy.md`**。

---

## 3. Chrome Web Store 宣传素材规格清单

上传前准备以下图片（均用 PNG 或 24-bit JPG，无透明度要求处保持实色背景）：

1. **Store Icon（商店图标）**：`128 × 128 px` —— 可直接上传 [icon-128.png](assets/icons/icon-128.png)。
2. **Screenshots（截图，至少 1 张，建议 3 张）**：尺寸 **`1280 × 800 px`**（或 `640 × 400 px`）：
   - 截图 1：打开一篇技术博客或微信公众号文章，展开 Mica Web Clipper 弹窗与树形文件夹选择器；
   - 截图 2：剪藏成功后在 Mica 页面中完整呈现标题、YAML 属性、代码块与图片的对比画面；
   - 截图 3：Options 设置页（多服务器配置、PAT 连接测试与最近剪藏状态）。
3. **Small Promo Tile（小促销图，可选但推荐）**：`440 × 280 px`（Mica 图标 + “Mica Web Clipper” 标题）。

---

## 4. 上架 Chrome 应用商店分步操作流程

### 第 1 步：准备构建好的上传包
确认本地已构建最新版 Chromium 安装包（已生成于 `Web-Clipper/dist/`）：
```bash
bash scripts/build-md-npm.sh
cd Web-Clipper
npm run build
```
要上传给 Chrome 商店的文件是：**`Web-Clipper/dist/mica-web-clipper-chromium-v0.1.0.zip`**（约 350 KiB，含 `manifest.json`、前端脚本、图标与本地 `wasm/mica_md_bg.wasm`）。

### 第 2 步：注册 Chrome Web Store 开发者账号
1. 访问 Chrome Web Store 开发者控制台：<https://chrome.google.com/webstore/devconsole>
2. 使用 Google 账号登录，缴纳 **一次性 \$5 美元** 注册费（仅首次需要，支持 Visa/Mastercard）。
3. 进入左侧 **Account（账号）**：
   - 填写并验证联系邮箱（Contact Email）；
   - 设置发布者名称（如 `Mica` 或你的个人/组织名）；
   - 按实际情况勾选「Non-trader（非商业交易商）」声明（免费开源个人项目选 Non-trader 即可）。

### 第 3 步：新建商品并上传 ZIP 包
1. 在控制台点击右上角 **「+ New Item（新建商品）」**；
2. 拖入或选择 **`Web-Clipper/dist/mica-web-clipper-chromium-v0.1.0.zip`**；
3. 上传成功后会自动解析 `manifest.json` 跳转到商品编辑页。

### 第 4 步：填写 3 个核心标签页
1. **Store Listing（商品详情）**：
   - 复制 §1 的名称、简介、详细说明与分类（可在底部添加 `zh_CN` 本地化语言页）；
   - 上传 `128×128` 图标和 `1280×800` 截图；
   - 填写官方主页（如 GitHub 仓库地址或 `https://mica.cloudcele.com`）。
2. **Privacy Practices（隐私权做法）**：
   - 逐项复制 §2 的 Single Purpose、5 条权限理由、选「不使用远程代码」、勾选 `Website content` 与 3 项承诺、填写 Privacy Policy URL。
3. **Distribution（分发范围）**：
   - **Visibility（可见性）**：
     - 如果想先仅自己和团队安装测试（**同样拥有谷歌官方签名，彻底告别开发者模式且支持自动更新**）：先选 **`Unlisted（不公开列出，仅凭链接访问）`**；
     - 如果希望所有人在商店搜到：选 **`Public（公开）`**；
   - **Geographic distribution**：全选所有国家/地区；
   - **Pricing**：选 `Free`。

### 第 5 步：提交审核与等待过审
1. 点击右上角 **「Save draft（保存草稿）」** → **「Submit for review（提交审核）」**；
2. 因为我们使用了 `activeTab` 最小权限（零 `<all_urls>` 警告），通常 **几小时 ～ 2 个工作日**即可过审（首次新开发者账号可能需 1～3 天）；
3. 审核通过后，状态变为 `Published`。打开商店链接点击「添加至 Chrome」，即可卸载本地开发版并**彻底关闭“开发者模式”**！

### 第 6 步：后续更新版本与同步 Edge / Firefox
- **更新版本**：修改 `Web-Clipper/package.json` 的 `version`（如 `0.1.1`），重新运行 `npm run build`，在 Chrome 后台点「Package → Upload new package」上传新 zip，审核通过后所有已安装用户的 Chrome 会在数小时内**静默自动更新**。
- **同步上架 Microsoft Edge Add-ons（免费）**：访问 <https://partner.microsoft.com/dashboard/microsoftedge>，**直接上传同一个 `mica-web-clipper-chromium-v*.zip`** 与同一套文案即可。
- **同步上架 Firefox Add-ons / AMO（免费）**：访问 <https://addons.mozilla.org/developers/>，上传 **`mica-web-clipper-firefox-v*.zip`**，当页面询问「Do you need to submit source code?」时选 **Yes**，并上传由 `bash Web-Clipper/scripts/package-amo-source.sh` 生成的 **`mica-web-clipper-amo-source-v*.zip`** 即可。
