# 03 — 剪贴板、富文本复制粘贴与格式保真

> **适用范围**：桌面端（Windows / macOS / Linux）、Web、移动端。

## 核心不变量

1. **同一套 Markdown 引擎是粘贴与复制的唯一语法来源**：HTML → Markdown 转换、Markdown 解析、规范化序列化全部经由 `crates/md-core`，UI 层不自造正则语法解析器。
2. **双通道富剪贴板写入**：在 Mica 内复制/剪切文档内容时，同时写入 `text/plain` 通道与语义 HTML 通道（Windows 按 `CF_HTML` 封包）：单行文本选区（及单格 1×1 表格）的 `text/plain` 写入纯文本以对齐 Typora/Notion（粘到纯文本编辑器不带 `##`/`-`/`**` 源码噪音），多行/跨块选区的 `text/plain` 保留 Markdown 源码；两条路径都在 `text/html` 保留完整语义 HTML，既保证同应用及 Word / 飞书 / 邮件 / Notion 粘贴保留富文本样式，又兼顾纯文本编辑器体验。
3. **粘贴修复启发式只作用于粘贴**：针对 LLM（ChatGPT/Claude）双围栏与误标语言的自动修复仅在粘贴时运行，绝不修改已存储文档、文件导入或导出结果。

---

## 能力与交互规格

### 复制与剪切

- 正文右键菜单的复制、剪切应在菜单关闭时将键盘焦点交还编辑器。单次剪切后直接按 `Mod+Z` 应恢复原文。
- **`CAP-03-01` 同应用复制/剪切粘贴 100% 保留 Markdown 结构（含单行纯文本对齐与单代码块去围栏）**：在页面内选中任意单块或多块（含标题、加粗/斜体/高亮/行内代码/删除线/链接/行内公式/脚注、嵌套列表、待办勾选状态、引用与 GFM Callout、表格、带语言标签的代码块、Mermaid、公式、内嵌白板），执行 `Mod+C` / `Mod+X` 后粘贴到同页面或其他页面，所有块类型与行内格式通过 `text/html`（`CF_HTML`）与 Markdown 通道完整保留；**特例**：
  - 当选区完全位于单个非原子文本块内且仅占单行（不含换行 `\n`）或为表格 1×1 单格时，`text/plain` 通道输出剥离语法的纯文本（粘到 Notepad++ / 终端 / 搜索框不带 `##`、`-`、`**` 等源码），`text/html` 通道仍保留完整语义 HTML（含 `<mark>`、`data-mica-math`、`data-mica-footnote` 等），多行/跨块选区则继续在 `text/plain` 保留 Markdown 源码；
  - 当选区完全位于单个代码块内部时，无论单行还是多行，复制/剪切仅输出纯代码文本（不附带 ```` ```lang ... ``` ```` Markdown 围栏语法或 `<pre><code>` HTML），便于直接粘贴到终端或 IDE；跨块选区仍完整保留带围栏的 Markdown 与 HTML。
- **`CAP-03-02` 整页复制 Markdown**：页面右上角 `⋯` 菜单「复制页面内容」将整页导出为规范 Markdown 写入剪贴板，并给出状态提示。
- **`CAP-03-03` 跨应用导出 HTML 兼容**：复制内容粘贴到外部富文本编辑器（Word、飞书、浏览器编辑器）时，通过 `HtmlProfile::Clipboard` 输出干净语义 HTML。

### 跨应用粘贴（含 v0.14.11 / 浏览器 / Word / Excel）
- **`CAP-03-04` Windows `CF_HTML` 精确字节偏移切片**：读取 Windows 剪贴板 `"HTML Format"` 时，必须按头部 `StartFragment:` / `EndFragment:` 的 **UTF-8 字节偏移**精确切片（辅以 `<!--StartFragment-->`..`<!--EndFragment-->` 兜底），严禁将周围页面上下文一并粘贴；若头部损坏则安全降级回纯文本。
- **`CAP-03-05` 从 v0.14.11（Flutter）及其他应用粘贴保留渲染效果**：从 v0.14.11、Chrome/Edge、Notion、飞书、Word 复制富文本粘贴进 Mica 时，能完整还原标题、加粗、斜体、链接、引用、列表、代码块与表格，不退化为纯文本。
- **`CAP-03-06` 表格与预览位图优先级仲裁**：从 Excel / Google Sheets 复制表格时，剪贴板往往同时携带 `<table>` HTML 与预览位图；若 HTML 包含真实数据 `<table>` 且不含 `<img>`，必须优先粘贴为 GFM 表格而非图片；反之若 HTML 只是布局表包裹 `<img>`（如 Word 复制一张图），则优先粘贴为图片。
- **`CAP-03-13` 块内换行复制粘贴后仍是换行**：段落、列表项、待办、引用、一二级标题、脚注里的换行，在 Mica 内复制粘贴后每一行仍各占一行，用 `Shift+Enter` 打的换行和粘贴进来的裸换行都一样，也不会多出反斜杠。粘到 Word 等应用同样分行；从网页、Word 粘贴进来的 `<br>` 也保留为换行。只含一个块的多行内容粘在一行中间时并入该行，不另起新块。限制：三级及以下标题在 Markdown 里没有多行写法，换行变成空格；内容首尾多余的换行会去掉。
- **`CAP-03-07` 纯文本无格式粘贴（`Mod+Shift+V`）**：强制以字面纯文本插入，不触发 Markdown 或 HTML 富文本解析；在代码块内部粘贴时亦始终按原样保留换行与缩进，不拆出新块。

### 智能粘贴识别与图片粘贴
- **`CAP-03-08` 剪贴板图片直接粘贴**：
  - 粘贴系统截图（Windows 截图工具/QQ/微信截图，优先读 `"PNG"` 格式保留透明通道，回退 `CF_DIB` 位图）或网页“复制图片”时，自动落盘（桌面写入本机附件目录生成 `file:///` URI，Web 使用 data/blob 或云端上传）并插入图片块。
  - 从文件管理器复制本地图片文件（`.png`/`.jpg`/`.jpeg`/`.gif`/`.webp`/`.bmp`/`.svg`）后 `Mod+V`，自动识别并插入图片块。
- **`CAP-03-09` 裸 URL / 图片 URL / 公式行智能粘贴**：
  - 选中文本后粘贴裸 `http(s)://` URL：直接为选中文字添加超链接（Notion 风格）；无选区时插入可点击链接。
  - 粘贴裸图片 URL：直接插入图片块。
  - 粘贴单行 `$$...$$` 或 `\[...\]`：直接插入块级数学公式。
- **`CAP-03-10` LLM 粘贴双围栏与误标语言修复**：粘贴来自聊天窗口的嵌套双围栏（如外层 `` ``` `` 包着 `` ```mermaid ``）自动解包；强语法特征明显与错误标签矛盾的代码块（如 Python 被标为 `bash`）自动纠正语言标签。
- **`CAP-03-11` 分屏与独立窗口的粘贴和主编辑器一致**：多段文字、标题、列表、表格、图片走同一处理。图片落在粘贴时所在的那一页；上传期间主栏翻到别的页面不受影响，分屏自己换页则不会把图插进新的一页。图片保存时带上文件引用（加密图片还带文件密钥），重新打开页面仍能显示，也不会被当成无用文件清理。
- **`CAP-03-12` 剪切、复制后再粘贴的图片仍是原来的文件**：粘贴后的图片沿用原图的文件引用，加密图片还沿用文件密钥，刷新后仍能打开，也不会被当成无用文件清理。系统剪贴板只写图片链接，不写文件密钥；密钥只留在本次会话的内存里，锁定工作区或切换账号时清除。加密图片粘贴到别的工作区时，把已解密的内容另存为那个工作区的文件。限制：加密图片剪切后若刷新或重启应用再粘贴，密钥已不在，图片打不开，此时用撤销或历史版本找回。

---

## 历史踩坑与反例

- Windows 上，菜单按钮可以在执行剪切后取走键盘焦点。仅通过点击工具栏的撤销验收，会遗漏紧接着按 `Ctrl+Z` 无响应的问题。
- **反例 1（`nsh-platform-windows v0.6.1` 未读 `CF_HTML`）**：底层框架在 `Ctrl+V` 时只填充了 `PasteEvent.text`、`files`、`uris`，`PasteEvent.html` 永远为空，导致从 v0.14.11、浏览器、Word 粘贴全部丢失格式。已在 [clipboard_platform.rs](../../clients/mica_rust/src/clipboard_platform.rs) 通过 Win32 FFI 补读 `"HTML Format"`。
- **反例 2（复制写 `plain` 丢失 Markdown）**：`Copy` 时将剥离语法的 `payload.plain` 写入纯文本通道，遇到只读纯文本通道的场景就会把全部 Markdown 结构丢光。
- **反例 3（忽略 `PasteEvent.files` / `uris`）**：只判断 `!p.text.is_empty() || !p.html.is_empty()`，导致纯图片截图 `Ctrl+V` 彻底无响应。
- **反例 4（Gemini Web `CF_HTML` 内嵌 `<html><body><div>` 纯正文段落被拍成单段）**：Chrome 封包 Gemini Web “复制”按钮的 `text/html` 时，在 `<!--StartFragment-->` 内嵌套了完整 `<html><head></head><body><div class="markdown"><div dir="ltr">...</div><br>...` 且全文不含 `<p>`/标题/列表/代码块；`crates/md-core/src/html/paste.rs` 原未把 `"html"`/`"body"` 列为透明容器且 `_ =>` 的 `BLOCKS` 白名单漏掉 `"div"`，导致 `<html>` 退化为 `self.inline(node)` 将整篇所有段落压成单段、`<br>` 全部变成空格。已在 `md-core` 补齐 `"html" | "body"` 透明容器递归、`STRUCTURAL_BLOCKS`（含 `div`/`hr`/语义区块）与含块级子节点的行内包装解包。
- **反例 5（ChatGPT Web `data-math-source` 公式粘贴退化为转义纯文本 `\\\[ ... \\\]`）**：ChatGPT Web 剪贴板 `CF_HTML` 使用 `<span data-math-source="..." data-math-display="true">\[...\]</span>` 承载块级/行内 LaTeX；`crates/md-core/src/html/paste.rs` 原仅识别 Gemini `data-math` 与 KaTeX/MathML `<annotation>`，导致 `\[ ... \]` 落入 `escape_md_inline` 被全部反斜杠转义成普通段落文本。已在 `md-core` 统一识别 `data-math-source` / `data-math-display` / `.katex-display` / `.math-block` 并区分块级 `$$...$$` 与行内 `\(...\)`，同时在 `editor_bridge.rs` 修复含 `>` 的带引号 HTML 属性切分。
- **反例 6（隐藏的单行输入代理自行插入粘贴内容）**：没有接 `on_paste` 时，多段内容被单行输入框压成一行；只接 `on_paste` 而不设 `PasteBehavior::Report`，浏览器又会把原始文本多插一遍。两者必须一起设。
- **反例 7（经 Markdown 副本保存丢掉图片引用）**：分屏按 Markdown 副本保存，而 Markdown 里只写得下图片地址。副本若只写出文件名，页面里就只剩 `image.png`：刷新后图片消失，文件 30 天后被清理。副本须写完整链接，保存时另带图片的块数据（`PageEdit.images`）。
- **反例 8（粘贴只剩图片链接）**：剪贴板里的 Markdown 和 HTML 只有图片地址，粘贴后的图片块没有 `file_id`，当场看着正常，30 天后文件被清理；加密图片丢了密钥，刷新后就打不开。只看粘贴当下的画面发现不了，要核对保存后的块数据并重新打开页面。

- **反例 9（HTML 里留着裸换行）**：编辑器把块内换行显示为分行，但 HTML 源码里的换行只等于一个空格。复制时直接写出块文本，粘贴又优先读 HTML，几行就并成一行，硬换行还露出 `\`。块内换行必须写成 `<br>`；裸换行加 `data-mica-soft` 标记，粘回时才不会变成硬换行。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-03-01` 同应用复制/剪切粘贴无损（含单行纯文本对齐与单代码块纯代码复制） | P0 | 全端 | ✅ | `editor_bridge::tests::markdown_and_html_paste_round_trip_headings_quotes_lists_tables_and_images` + `editor_bridge::tests::single_line_copy_is_plain_in_text_flavor_and_round_trips_rich_html_in_mica` + `mica-editor::single_line_copy_prefers_plain_text_while_multiline_keeps_markdown` + `mica-editor::copy_inside_single_code_block_outputs_plain_code_without_markdown_fences` + `app_flows::regression_fifteen_editor_ux_fixes` |
| `CAP-03-02` 整页复制 Markdown | P1 | 全端 | ✅ | `editor_overlays.rs::page-menu-copy-md` |
| `CAP-03-03` 跨应用导出 HTML | P1 | 桌面/Web | ✅ | `mica-editor::paste_markdown_copy_cut_and_set_link` |
| `CAP-03-04` Windows `CF_HTML` 字节偏移切片 | P0 | Windows | ✅ | `clipboard_platform::tests::extract_cf_html_fragment_slices_exact_utf8_byte_offsets` |
| `CAP-03-05` v0.14.11 / 浏览器富文本粘贴 | P0 | 桌面/Web | ✅ | `app_flows::regression_fifteen_editor_ux_fixes` + `mica-md::embedded_html_body_div_paragraphs_and_inline_block_wrappers_keep_breaks` + `mica-md::chatgpt_data_math_source_and_katex_display_emit_math_blocks` + `editor_bridge::tests::gemini_web_cf_html_embedded_document_preserves_div_paragraph_breaks` + `editor_bridge::tests::chatgpt_web_cf_html_math_source_pastes_as_math_block_and_renders_cjk_svg` |
| `CAP-03-06` 表格 vs 图片剪贴板仲裁 | P1 | 桌面/Web | ✅ | `clipboard_platform::tests::clipboard_html_table_vs_image_discrimination` |
| `CAP-03-07` `Mod+Shift+V` 纯文本粘贴 | P1 | 桌面/Web | ✅ | `editor_keys.rs::EditorKeyAction::PastePlain`（`mod+shift+v` 绑定 `paste_clipboard(..., true)`） |
| `CAP-03-08` 剪贴板截图与图片文件粘贴 | P0 | 桌面/Web | ✅ | `app_flows::regression_fifteen_editor_ux_fixes` + `clipboard_platform::tests` |
| `CAP-03-09` 裸 URL / 图片 URL / 公式粘贴 | P1 | 全端 | ✅ | `mica-editor::paste_heuristics_detect_urls_formulas_and_fence_repairs` |
| `CAP-03-10` LLM 双围栏与语言修复 | P2 | 全端 | ✅ | `mica-editor::paste_heuristics_detect_urls_formulas_and_fence_repairs` |
| `CAP-03-11` 分屏与独立窗口粘贴 | P0 | 全端 | ✅ | `app_flows::input_keys` + `e2e/input_keys.mjs` |
| `CAP-03-13` 块内换行 | P0 | 全端 | ✅ | `editor_bridge::tests::copied_line_breaks_are_still_there_after_pasting` + `mica-md::line_breaks_survive_as_line_breaks` + `e2e/input_keys.mjs` |
| `CAP-03-12` 图片剪切、复制后粘贴 | P0 | 全端 | ✅ | `image_blocks::tests::cut_and_pasted_images_keep_their_file_and_key` + `blob_gc` PG 测试 + `e2e/input_keys.mjs` + `e2e/e2ee_workspace.mjs` |

---

## 演进记录

- **2026-11-30（右键剪切后的键盘焦点，`CAP-03-01`）**：右键复制或剪切后，菜单关闭时焦点回到正文。剪切后可立即按 `Mod+Z` 恢复原选区内容，省去再次点击正文的步骤。
- **2026-11-23**：完整沉淀剪贴板双通道、`CF_HTML` 字节偏移切片、v0.14.11 互操作、截图/文件图片粘贴与表格/图片仲裁规则（对应 `ff104b87`）。
- **2026-11-23（补齐迭代）**：在 `editor_view.rs` 补齐 `Mod+Shift+V` 纯文本字面粘贴快捷键绑定（`CAP-03-07`）。
- **2026-11-27（单代码块复制去围栏修复）**：在 `crates/mica-editor/src/paste.rs` 的 `build_clipboard_payload` 中对单代码块内部文本选区仅写入 `plain` 通道（清空 `markdown`/`html`），避免复制代码时携带 ```` ```lang ... ``` ```` 围栏语法；跨块复制仍保留围栏与富文本（`CAP-03-01`）。
- **2026-12-19（Gemini Web 富文本纯 `<div>` 段落粘贴保留换行，`CAP-03-05`）**：在 `crates/md-core/src/html/paste.rs` 中将 `"html"`/`"body"` 纳入透明容器递归、补齐 `STRUCTURAL_BLOCKS`（含 `div`/`hr`/`section`/`article` 等）并避免含块级子元素的 `<span>` 等行内包装退化为纯行内拍扁，根治 Gemini Web 复制纯正文（`CF_HTML` 内嵌 `<html><body><div dir="ltr">...</div><br>`）时所有段落合并为单行的问题。
- **2026-12-19（ChatGPT Web `data-math-source` 块级/行内公式粘贴修复，`CAP-03-05`）**：在 `crates/md-core/src/html/paste.rs` 识别 `data-math-source`（含 `data-math-display="true"`）、`.math-block` 与 `.katex-display`/`<math display="block">`，按块级 `$$...$$` / 行内 `\(...\)` 准确还原并补齐 `editor_bridge.rs` 带引号属性内 `>` 的 HTML 标签闭合解析与 CJK RaTeX SVG 渲染回归测试。
- **2026-12-19（NSH v0.10.1 剪贴板图片写入精简，`CAP-03-08`）**：升级至 `nsh v0.10.1` 后，`nsh_core::element::set_clipboard_image` 已在 Windows 原生同时写入 `"PNG"` 与白底合成 `CF_DIB`；移除 `clipboard_platform.rs` 中 ~140 行冗余 Win32 `CF_DIB` FFI 写入代码（仅保留右键菜单粘贴所需的 `read_windows_cf_html`）。
- **2026-12-22（HTML `<pre>` 通用代码语言属性保留与粘贴即刻识别固化，`CAP-03-05`/`10`）**：`crates/md-core/src/html/paste.rs` 的 `pre_code_language` 在 `class="language-*"` / `lang-*` 之外补充读取 `<pre>`/`<code>` 上的通用 `data-language`/`data-lang`/`data-code-language` 以及命中已知代码语言表的 `lang` 属性（忽略 `en`/`zh-CN` 等自然语言）；`crates/mica-editor` 在粘贴无语言标记的代码块或向未指定语言代码块粘贴代码时，即刻固化 `detect_code_language` 识别出的具体语言。
- **2026-12-22（单行复制 `text/plain` 去 Markdown 源码对齐 Typora/Notion，`CAP-03-01`）**：在 `crates/mica-editor` 的 `ClipboardPayload` 引入 `prefer_plain_text` 与 `text_flavor()`：单行非原子文本块选区与 1×1 表格单格写入 `text/plain = plain`（多行/跨块/原子块保留 Markdown 源码），同时 `text/html` 保留完整语义 HTML；并在 `clients/mica_rust/src/editor_bridge.rs::has_semantic_html_tags` 补齐 `<mark>`、`data-mica-math`、`data-mica-footnote`、`data-mica-fndef`，保证单行复制粘回 Mica 时通过 HTML 通道 100% 还原格式。
- **2026-12-23（分屏粘贴丢失段落，`CAP-03-11`）**：分屏编辑器没有粘贴处理，多段内容挤成一行、图片粘不进去；改为与主编辑器共用 `handle_clipboard_paste`，图片上传按分屏自己的页面判断归属。
- **2026-12-23（分屏粘贴的图片只存下文件名，`CAP-03-11`）**：0.15.20 起分屏能粘贴图片，但保存时丢了文件引用，刷新后图片不见。改为导出完整链接并随修改带上图片块数据；`e2e/input_keys.mjs` 核对服务器上的块含 `file_id`，`e2e/e2ee_workspace.mjs` 核对加密页面。
- **2026-12-23（图片剪切粘贴后丢文件引用与密钥，`CAP-03-12`）**：普通页面和加密页面都受影响。粘贴时按链接找回原图的块数据；服务端识别文件引用时也认图片链接，迁移 `0048` 让已有页面重新统计，以前粘贴过、文件还在的图片因此不会再被清理。以前在加密页面里丢了密钥的图片无法自动恢复，可用历史版本找回。
- **2026-12-23（整页剪切再粘贴多出空标题，`CAP-03-01`）**：剪切后留下的空块沿用首块类型，而粘贴只复用空的普通段落，于是开头多出一个空标题或空列表项。改为类型相同也复用（回归：`cutting_a_whole_page_and_pasting_it_back_restores_it`）。
- **2026-12-24（粘贴后几行并成一行，#215，`CAP-03-13`）**：剪贴板 HTML 没有把块内换行写成 `<br>`，粘贴时 `<br>` 也被当成空格。两侧一并修正。
- **2026-12-26（富文本/Markdown 粘贴外链图片自动转存本地，`CAP-03-08`/`09`）**：开启「转存网络图片」时，除单行裸 URL 外，粘贴含 `<img src="https://...">` 或 `![](https://...)` 的富文本/多行 Markdown 亦自动识别本次新粘入的外链图片块（跳过已有块、同工作区 Mica Blob 链接并限流每批 20 张）并在后台调用 `rehost_external_image_block` 转存（回归：`image_blocks::tests::collect_new_external_image_blocks_filters_existing_own_blobs_and_caps_batch`）。
