# 15 — 导入导出、数据互通与 Markdown Round-Trip

> **适用范围**：桌面端、Web、CLI / MCP。

## 核心不变量

1. **Markdown Round-Trip 是绝对不变量**：保持 CommonMark 0.31.2 / GFM 与 Mica 扩展方言（Callout、数学公式、Mermaid、`mica-board`、Front-Matter、硬换行）双向兼容；写侧输出规范化子集，修改解析或序列化必须过 [规范记分牌](../architecture/commonmark-scoreboard.md) 与回归测试。
2. **单一互通引擎（`crates/interchange`）**：所有 `.mica.zip`、Markdown ZIP、Notion 导入导出、文件夹递归导入均由 `crates/interchange` 统一编解码，桌面/Web/CLI/服务端共享同一逻辑。
3. **无锁定数据主权**：用户任何时候均可一键导出为开放标准 Markdown + 图片目录或完整 `.mica.zip` 备份，绝不绑架用户数据。

---

## 能力与交互规格

### 导出能力
- **`CAP-15-01` 单页多格式导出**：页面 `⋯` 菜单支持导出为：
  - **Word（`.docx`）**：在「导出为 Word」中保存当前页。标题可用于 Word 导航，正文和表格可以继续编辑。普通图片随文件携带；Mermaid、画板和公式使用 Mica 的渲染结果，以图片嵌入，宽图和长公式按版心等比缩放。接收方可离线查看。若导出时无法取得图像，向用户提示失败，以便补齐资源后重试。
  - **ZIP（含图片资源）**：标准 Markdown 正文 + 相对路径图片附件包；文档内的 `mica-board` 画板自动渲染为**自包含矢量 `.svg`**（内嵌 `<metadata id="mica-board-v1">` Base64 源码）写入 `assets/`，正文改为标准 `![画板标题](assets/xxx.svg)` 方便外部工具直接预览。
  - **独立 Markdown（`.md`）**：单文件无伴生 `assets/` 目录时，保留标准围栏代码块 ` ```mica-board `，避免死链且保证数据完整。
  - **独立 HTML**：Warm-Paper 排版样式、自动转义标题、内嵌样式可离线浏览器打开，画板与 Mermaid 无头渲染为内联 `<svg>`。
  - **PDF**：桌面端/浏览器支持打印级 PDF 导出（纯 Rust 无内嵌浏览器内核时导出可打印 Warm-Paper HTML 供一键另存 PDF）。
- **`CAP-15-02` 文件夹与整工作区导出**：支持两种模式：
  - **Mica 无损备份（`.mica.zip`）**：完整保留目录层级、页面 ID/图标/属性、`.mica.json` 原生块、原始 ` ```mica-board ` 围栏块与图片附件，支持 100% 无损恢复。
  - **标准 Markdown ZIP（`.zip`）**：按目录树结构展开为标准文件夹与 `.md` 文件，安全清洗非法文件名与路径穿越字符；所有内嵌画板自动导出为 `assets/<标题>.svg` 自包含矢量图并在 `.md` 中改写为标准图片引用，同时保证外部工具可见图、导回 Mica 可编辑。

### 导入能力
- **`CAP-15-03` 多源导入（文件 / 文件夹 / ZIP / Notion）**：
  - 支持多选 `.md` 文件导入、本地目录递归导入（自动映射为 Mica 文件夹与页面树，支持根包裹）、`.mica.zip` 备份还原、普通 Markdown ZIP 导入、Notion 导出 ZIP 解析导入（自动清理 Notion 哈希后缀并修复内部链接）。
  - **自包含画板 SVG 自动无损还原**：无论通过服务端 ZIP 导入、桌面 ZIP 导入、解压后的本地文件夹导入、还是单文件 `.md` 导入，遇到指向自包含 Mica 画板 `.svg`（含 `<metadata id="mica-board-v1">`）的相对路径图片引用时，自动提取源码并还原为可编辑的 ` ```mica-board ` 块（不重复上传预览图）；画板编辑器本身也支持直接导出/重导自包含 `.svg`。普通 SVG 或被第三方剥离 metadata 的 SVG 安全降级为普通图片。
  - 桌面端使用原生系统文件/文件夹/另存为对话框（支持 Headless 降级路径）；Web 端使用浏览器原生 `Blob` + `<a download>` 下载与 `<input type="file">` + `FileReader` 选择上传，并在云端模式下直接通过服务端 API 持久化导入的文件夹与页面。

- **`CAP-15-06` 导入不怕服务器重启**：
  - 命令行和 API 发起的导入由服务端执行。服务器重启、崩溃或升级后，从断点继续，不重复、不遗漏页面，也不需要重新上传。命令行在此期间继续等待。
  - App 内导入到云端时，服务器暂时连不上就原地等待（最多 5 分钟），进度卡片写明原因，恢复后继续；等待时可以取消。
  - 反例：把连不上期间的页面直接记为失败；重试时同一页创建两次；图片没传上去却报导入成功。
  - 边界：关闭 App 或网页会结束 App 内的导入。服务端没有配置对象存储，或升级改变了压缩包的解析方式时，任务标为「已中断」并说明原因，已导入的页面保留。

### Vault 本地文件模式与外部集成
- **`CAP-15-04` 开放接口（CLI / HTTP API / MCP）**：文档读写同时通过 `mica-cli`、REST API 与 `mica-mcp` 暴露给外部脚本与 AI Agent（如 Claude Code / Antigravity），所有写入口遵守同一份树规则与 Markdown 规范。
- **`CAP-15-07` 页面链接用标准 Markdown**：MCP、REST 与导出文件里的页面链接都是相对路径（`[标题](../目录/页面.md)`），只按路径找页面，不按名字猜。目标还不存在时原样保留，写入结果用 `unresolved_links` 列出，页面建好后自动连上。导入 Obsidian 笔记时 `[[页面#标题|别名]]` 转成标准链接。规则见 [导入导出](../features/export-import.md#page-links)。
- **`CAP-15-05` 浏览器网页剪藏（Mica Web Clipper，Chrome / Edge / Firefox MV3）**：
  - 采用薄 TypeScript 外壳 + 复用同仓 Rust `crates/md-wasm`（`htmlToMarkdown` + `properties`），确保剪藏结果与编辑器粘贴/导出 100% 语法同源；
  - 默认仅申请 `activeTab`、`scripting`、`storage`、`contextMenus` 最小权限，按需动态申请用户自托管服务器域名权限（零 `<all_urls>` 全站警告）；
  - 内置 `SiteAdapterRegistry` 站点适配器注册表与**微信公众号（`mp.weixin.qq.com`）专项适配器**：自动还原未滚动懒加载 `data-src` 图片、剥离 `.code-snippet__fix` 行号节点、合并拆散列表、隔离文末合集/推荐噪点并检测 `#js_pay_panel` 付费截断提醒；
  - 采用两阶段异步入库（先秒级调用 `POST .../documents/import/markdown` 落库，后台 Worker 再并发转存外链图片——优先服务端空 Referer `rehost-image?source_url=...` 直拉微信 `mmbiz.qpic.cn` 防盗链原图，失败时按需回退浏览器抓取字节直传），严格遵循 `folder` 唯一容器与 `e2ee_v1` 加密工作区禁止扩展明文写入红线，并提供「一键复制规范 Markdown」离线桌面端兜底。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-15-01` 单页 Word / ZIP / HTML / PDF 导出 | P0 | 桌面/Web | ✅ | `e2e/word_export.mjs`、`transfer::tests::standalone_html_wraps_warm_paper_document_and_escapes_title`、`html_and_workspace_bundle_export_round_trip` |
| `CAP-15-02` 文件夹/工作区 `.mica.zip` 与 Markdown ZIP 导出 | P0 | 桌面/Web | ✅ | `transfer::tests::mica_zip_backup_and_markdown_zip_round_trip` |
| `CAP-15-03` Markdown / 文件夹 / ZIP / Notion 导入 | P0 | 桌面/Web | ✅ | `transfer::tests::import_folder_walks_nested_markdown_and_wraps_root` + `markdown_export_and_import_round_trip` |
| `CAP-15-04` CommonMark / GFM Round-Trip 记分牌 | P0 | 全端/后端 | ✅ | `crates/md-core` 测试套件与 [commonmark-scoreboard.md](../architecture/commonmark-scoreboard.md) |
| `CAP-15-05` 浏览器网页剪藏与微信公众号采集（Web Clipper） | P1 | 扩展/后端 | ✅ | `Web-Clipper/tests/*.test.mjs`（真 `md-wasm` 联动 6/6）+ `mica-api-server` 413/413 + 2026-12-22 真机实测确认 |
| `CAP-15-06` 导入不怕服务器重启 | P1 | 全端/后端 | ✅ | `an_import_goes_on_elsewhere_while_the_old_process_still_runs` + `a_shutdown_hands_the_import_over_at_once` + `an_import_that_cannot_go_on_is_closed` + `an_import_waits_for_the_server_and_creates_the_page_once` + `a_restart_of_the_server_does_not_end_the_watching` |
| `CAP-15-07` 标准 Markdown 页面链接 | P0 | 全端/后端 | ✅ | `page_links_pg_tests`（真实 Postgres）、`interchange::wiki_link::tests`、`transfer::tests::links_between_imported_notes_lead_to_the_new_pages`、`e2e/web_e2e.mjs` |

---

## 演进记录

- **2026-12-30（`CAP-15-07`，去掉 `mica://`）**：AI 通过 MCP 写入的文档无法互相链接，因为只认私有的 `mica://page/<id>`，而写入方拿不到也猜不到这种写法。改用相对路径；旧链接自动转换，不再产生新的 `mica://`。
- **2026-12-29（`CAP-15-06`，导入续跑）**：服务端导入的压缩包原先只在内存里，重启即丢；现在运行期间存入对象存储，页面编号在写第一页前入库（迁移 0056），接手的进程据此跳过已有页面。写页面与「任务仍归本进程」的检查在同一事务里，旧进程恢复后也不会重复写。App 内导入改为等待服务器恢复，创建页面使用客户端指定的编号，重试前先确认是否已经建成。实测：3000 页导入途中正常重启与强制结束各一次，浏览器 120 页 120 图同样各一次，均无重复、无遗漏。
- **2026-11-23**：沉淀导入导出、`.mica.zip` 无损备份、Notion 导入与 Markdown 往返不变量规格。
- **2026-11-24**：实现「自包含画板 SVG」全链路互通——`crates/mica-board` 支持 `<metadata id="mica-board-v1">` 嵌入与提取；`crates/interchange` 在纯 Markdown ZIP（工作区/文件夹/单页）导出时将 `mica-board` 块物化为 `assets/<标题>.svg` 标准图片引用，并在 ZIP、本地目录及单文件 `.md` 导入时自动无损还原为可编辑 ` ```mica-board ` 块；Mica 备份（`.mica.zip`）保持原生 ` ```mica-board ` 不变；画板独立 SVG 导出/导入同步支持无损往返。
- **2026-11-24**：打通 Web 端浏览器原生导出下载（Markdown / HTML / ZIP / 画板 SVG / 画板 JSON）与 `<input type="file">` 导入（`.md` / `.zip` / `.mica.zip` / 自包含画板 `.svg` / draw.io），修复云端页面 `view.id != object_id` 导出子树 ZIP 匹配问题，并支持云端导入直接写入服务端工作区。
- **2026-12-13（内置文档主题预设 & Word / PDF 导出精修）**：在 `extension_themes.rs` 内置 4 套开箱即用的明暗双色文档主题预设（纸质衬线 `Paper Serif` / 极简无衬线 `Nordic Minimal` / 技术等宽 `Tech Mono` / 墨韵青绿 `Botanical Ink`），并导出 `ExportThemeProfile` 联动导出链路：`crates/mica-docx` 新增 `DocxThemeStyle` / `write_docx_with_style` 继承当前主题字体、标题/引用配色、代码块底纹、表头底色与清晰边框；`transfer::wrap_themed_print_html` 补齐 A4 `@page` 与 `@media print` 防断块分页及外链 URL 注解。
- **2026-12-13（文件夹/ZIP/多文件导入非阻塞化与右下角导入进度条 HUD）**：修复导入文件夹时在 UI 线程同步遍历磁盘与批量写库导致界面假死、无任何反馈的问题——新增 [import_progress.rs](../../clients/mica_rust/src/import_progress.rs) 非阻塞悬浮进度卡片（`import-progress-card`），将目录扫描与 ZIP/文件解析下沉至后台线程（`mica_client::net::run_blocking`），本地 SQLite 导入改用每 4 篇让出事件循环的分批异步写入、云端导入（`cloud_sync::import_cloud_pages`）逐篇上报进度与单篇容错，全程界面保持可交互并支持一键「取消」与完成摘要自动收起。
- **2026-12-13（文件夹/ZIP 导入本地图片附件自动上传与 E2EE `MCEF` 密文上传）**：`transfer.rs` 扩展目录遍历与 `ImportPlan` 附件解析，自动抽取相对路径图片（`assets/...`、`./img.png`、`../img.png`）与 Obsidian `![[img.png]]`（单图 ≤ 20 MiB），提供按 SHA-256 批次去重；云端明文工作区自动上传对象存储并重写为持久 Mica Blob URL，云端 `e2ee_v1` 工作区自动走 `E2eeKeyManager::encrypt_file_for_upload` + `upload_encrypted_blob` 上传 `MCEF` 密文并将 `file_id` + `e2ee_file` 写入 `MicaDoc` 后经 `push_e2ee_document_update` 推送 `MCE1` 密文（零明文泄露）；桌面端本地库自动落盘至本地 CAS（加密库同样只落 `MCEF` 密文）。已通过 `transfer::tests::import_folder_collects_relative_and_obsidian_images_and_rewrites_cleanly` 验证。
- **2026-12-22（Mica Web Clipper MVP 落地：`CAP-15-05`）**：在 `Web-Clipper/` 落地跨 Chrome / Edge / Firefox 的 Manifest V3 剪藏扩展（薄 TypeScript 外壳 + 复用同仓 Rust `crates/md-wasm` + 微信公众号 `WeChatAdapter` + `defuddle` 通用提取 + 两阶段异步图片防盗链转存 + Firefox AMO 含 Rust 源码可复现打包脚本），并在服务端补齐 `ImportMarkdownRequest.icon`、`rehost-image` 可选 `source_url` 服务端空 Referer 安全拉图及生产 `CorsLayer` 扩展 `Origin` 回归测试。
- **2026-12-22（Mica Web Clipper 二期全面升级）**：① 服务端新增 `GET /clipper/authorize`（nonce CSP + `X-Frame-Options: DENY`）与 nginx 路由，打通浏览器扩展一键网页授权自动签发 PAT；② 新增知乎（还原公式与跳转链接）、CSDN（去行号/复制栏）、掘金（保留语言头）、飞书文档（docx 块规范化与虚拟滚动提示）4 个中文高频站点专项适配器；③ 新增零 `<all_urls>` 按需注入多段荧光笔划线高亮模式（Shadow DOM 胶囊 + 右键追加 + 独立「高亮」剪藏模式）；④ 在 `crates/mica-client::local_clipper` 与桌面壳 `clients/mica_rust` 新增默认关闭的 `127.0.0.1:27124` 本地离线剪藏桥接（常时 Bearer Token 鉴权 + 本地 CAS 图片落盘）；⑤ 新增 `.github/workflows/web-clipper-release.yml` 自动打包 GitHub Releases 与三商店 API 可选自动提审。
- **2026-12-22（授权页会话续期与设置并发写）**：① `GET /clipper/authorize` 在访问令牌过期时，续期请求缺少 JSON 请求体而总是 415，已登录用户被误判为未登录；补齐请求体，并与 Web 客户端共用同一把跨标签页锁，避免重复使用一次性刷新凭据；② 扩展的设置、历史与高亮改为串行读改写，后台转存图片不再把刚删除的服务器写回来（回归：`Web-Clipper/tests/storage.test.mjs`）。
