# Mica Web Clipper

面向 **Chrome、Microsoft Edge、Firefox**（Manifest V3）的 Mica 官方网页剪藏扩展。

- **一键安装**：[Chrome Web Store（已上架）](https://chromewebstore.google.com/detail/mica-web-clipper/ojgpjkmalhbfadiddkgieopbobmjmnme)（Chrome 及 Edge 等 Chromium 内核浏览器均可直接安装）
- **架构方案**：薄 TypeScript 壳 + 复用同仓 Rust Markdown 引擎（`crates/md-core` → `crates/md-wasm`），保证剪藏结果与 Mica 编辑器、CommonMark/GFM Round-Trip 契约完全同源。
- **中文高频站点专项适配**：内置微信公众号（`mp.weixin.qq.com`）、知乎、CSDN、稀土掘金、飞书文档适配器 + `defuddle` 通用兜底；自动还原懒加载图片、剥离代码块行号与推荐噪点、还原数学公式，并通过 Mica 服务端空 Referer 安全转存微信防盗链原图。
- **多段荧光笔划线高亮（Highlighter）**：按需注入 Shadow DOM 浮动胶囊，零 `<all_urls>` 权限支持网页多段划线摘录并一键汇总剪藏为引用块列表。
- **一键网页授权 & 本地离线直连**：支持点击「一键网页授权连接」（走 `/clipper/authorize` 自动签发 PAT），亦可在 Mica 桌面端「设置 → 数据」开启 `127.0.0.1:27124` 本地桥接，纯离线直存 SQLite 库。
- **最小权限零警告**：默认仅声明 `activeTab`、`scripting`、`storage`、`contextMenus`，绝不申请常驻 `<all_urls>`，仅在配置自托管服务器时按需申请该单一域名权限。
- **自动化发布流水线**：推送 tag `mica-clipper-v*` 或手动触发 `.github/workflows/web-clipper-release.yml` 即可自动构建测试、发布 GitHub Release（含 Chromium / Firefox / AMO 源码包与校验和），并在配置密钥时自动提审三大商店。

相关文档：
- 可行性与竞品调研：[evaluation.md](evaluation.md)
- 整体架构与详细设计：[design.md](design.md)
- 商店中英文文案、权限说明与上架指南：[STORE_LISTING.md](STORE_LISTING.md)
- Firefox AMO 审核构建说明：[BUILD.md](BUILD.md)

## 本地构建与测试

```bash
# 1. 编译同仓 Rust md-wasm（首次或更新 md-core 后运行）
bash scripts/build-md-npm.sh

# 2. 安装前端构建依赖并打包 Chrome/Edge 与 Firefox 扩展包
cd Web-Clipper
npm ci
npm run typecheck
npm run build
npm test
```

构建产物位于 `Web-Clipper/dist/`：
- `dist/chromium/` 与 `dist/mica-web-clipper-chromium-v*.zip`（Chrome & Microsoft Edge 共用）
- `dist/firefox/` 与 `dist/mica-web-clipper-firefox-v*.zip`（Firefox）

生成 Firefox AMO 审核所需的含 Rust 源码可复现包：

```bash
bash Web-Clipper/scripts/package-amo-source.sh
```

## 浏览器本地加载调试

- **Chrome / Edge**：打开 `chrome://extensions`（或 `edge://extensions`）→ 开启「开发者模式」→「加载已解压的扩展程序」→ 选择 `Web-Clipper/dist/chromium`。
- **Firefox**：打开 `about:debugging#/runtime/this-firefox` →「临时载入附加组件」→ 选择 `Web-Clipper/dist/firefox/manifest.json`。

## 配置连接 Mica

1. 在 Mica Web 或桌面端打开「设置 → 账户 → API 令牌」，创建一个新的 PAT（例如命名为 `Web Clipper`）。
2. 在扩展的「设置」页填写服务器地址（如 `https://mica.cloudcele.com` 或自托管地址）与 PAT，点击「测试连接与令牌」并保存。
3. 浏览任意文章或微信公众号文章时，点击浏览器工具栏 Mica 图标或按 `Alt+Shift+M` 即可一键剪藏；纯离线用户可直接点击「复制 Markdown」后在 Mica 桌面端 `Ctrl+V` 粘贴。
