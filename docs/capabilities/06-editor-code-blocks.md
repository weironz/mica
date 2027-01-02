# 06 — 代码块与语法高亮

> **适用范围**：桌面端、Web、移动端。

## 核心不变量

1. **代码块编辑态与正文焦点互斥**：当代码块处于编辑态时，正文隐藏 IME 代理必须失焦，`Backspace`、`Delete`、`Tab`、`Enter`、方向键、`Mod+A`/`C`/`V` 全部归代码编辑器独占（除非触发明确的块级边界规则，如 `(0,0)` 按 Backspace 删除代码块）。
2. **代码编辑控件采用非受控模式（Uncontrolled）**：编辑态内绝不可用受控 `.value(...)` 在每次 `on_change` 同步写回重建编辑器内部 rope/光标，否则会导致 `Backspace`/`Delete` 失效或光标跳回开头。
3. **顶层 `overlay()` 浮层永不被下方块遮挡**：语言选择器、AI 代码助手菜单、`⋯` 更多菜单必须渲染在应用最顶层浮层，绝不可被下方的内嵌画板、表格、Mermaid 或其他兄弟块裁切遮盖。

---

## 能力与交互规格

### 视觉与懒挂载性能
- **`CAP-06-01` 原版无框暖灰卡片与默认不换行常显横向滚动条**：静息态无外框、无常驻厚重顶栏；背景使用暖灰 `#F7F6F3`（暗色 `#202020`），圆角 `6px`，常规内边距 `px=14 pt=12 pb=12`，等宽字体默认 `14.5px/22px`（基准 `base_px=16.0`，按 `mica_theme::editor_code_typography` 随编辑器字号与缩放联动：`size=(base_px-1.5).clamp(12.5,24.0)`、`line_h=(size*1.55).round()`），默认关闭自动换行（`wrap=false`）和行号（`lineNumbers=false`）；未开启自动换行时，无论桌面端还是窄屏移动端，超长代码行一律保持单行不软折断，且只要内容横向溢出，即使鼠标未悬停在代码块上，底部也自动常显独立 `10px` 高带清晰轨道与比例滑块的横向滚动条（`code-block-horizontal-scrollbar`，`ScrollbarMode::Always`，顶部 `6px` 间距与末行代码分隔，并将卡片下内边距由 `12px` 收敛为 `CODE_CARD_PAD_BOTTOM_OVERFLOW = 6px`），一眼可知右侧仍有截断内容；未溢出或开启自动换行时滚动条卸载收起为 `0px` 且卡片恢复 `12px` 下内边距，用户可在 `⋯ → 自动换行` 中按需开启。
- **`CAP-06-02` 紧凑高度零底部死行**：单行代码块仅占 1 行高度（`min_rows(1)`，`scroll_beyond_last_line = None`），绝不出现多余的空白底部死行。
- **`CAP-06-03` 大文档懒挂载**：非聚焦代码块以轻量等宽文本预览渲染，保障 141KB+ 含数十个代码块的文档毫秒级滚动；用户点击代码块或通过 `` ``` `` 输入规则创建时，即时挂载完整代码编辑器并自动聚焦。

### 工具条与弹层菜单
- **`CAP-06-04` 悬停浮现右上角外侧工具条**：仅在鼠标悬停、正在编辑、弹层打开或复制确认期间（`1600ms` 绿勾反馈）在代码块**右上角外侧上方**（通过顶层 `overlay()` 锚定 `code-block-card`，`Placement::Top` + `Align::End` + `offset(-1px)`，配合 `4px` 透明底距、卡片/工具条双端悬停续接与 `75ms` 离开防抖，滚动顶出编辑器视口上沿时自动隐藏；使用与代码块同色系浅灰底 + `1px` 细边框的扁平条）浮现工具条：`[语言 "Bash ▾" / "纯文本 ▾"]`、`[折叠/展开（>6 行）]`、`[AI 助手]`、`[复制]`、`[⋯ 更多]`；不受 `virtual_list` 相邻复用行层叠顺序影响，灰色代码卡片高度始终严格等于代码内容实际高度，且永不遮挡第一行代码。语言自动识别属于纯后台能力，不在工具栏或下拉菜单中暴露「自动识别」选项：新建或未指定语言的代码块后台运行 `mica_md::highlight::detect_code_language`，识别到明确语言即直接显示该具体语言（如 `Bash ▾`），识别不到时兜底显示 `纯文本 ▾`；粘贴无语言标记的代码块（或向空代码块粘贴代码）时即刻在入库阶段固化识别出的具体语言，手动选择「纯文本」后则锁定不再被后台覆盖。
- **`CAP-06-05` 可搜索语言选择器（顶层浮层）**：点击语言胶囊弹出可搜索语言列表（「纯文本」置顶 + 涵盖全部常用语言与 `mermaid`/`mica-board` 切换，不含「自动识别」），通过顶层 `overlay()` 锚定触发按钮，上方有画板/表格也绝不被遮挡。
- **`CAP-06-06` 更多菜单与持久化属性**：支持切换「自动换行 / 取消换行」、「显示行号 / 隐藏行号」、「添加/编辑底部居中标题」（显示在代码块下方外部）及红色「删除代码块」；`language`、`wrap`、`lineNumbers`、`title` 均持久化在块 `data` 并通过 CRDT 同步。
- **`CAP-06-07` AI 代码助手菜单**：提供「解释代码」「优化代码」「查找问题」「自定义提问」4 项预设，未配置 AI 服务商时给出清晰轻提示。

### 键盘编辑与边界退出
- **`CAP-06-08` 完整代码编辑能力**：代码块内支持自由输入、多行编辑、正常 `Backspace`/`Delete` 删字、`Tab`/`Shift+Tab` 缩进、自动缩进与括号闭合、选区复制粘贴。
- **`CAP-06-09` 空代码块或光标在最左侧 `(0, 0)` 按 `Backspace` / `Delete` 删除代码块**：当光标折叠位于代码块第 0 行第 0 列（最左侧）时按 `Backspace`，或代码块内容为空时按 `Backspace` / `Delete`，直接删除该代码块并将焦点平滑交回相邻正文块（支持 `Mod+Z` 一键撤销恢复）；当代码块非空时，`Delete` 保持代码内向前删字语义。
- **`CAP-06-10` 语法高亮单一真相源**：语言识别与高亮配色遵循主题 Token（浅/深色自动切换），粘贴误标语言的修复仅作用于粘贴不覆盖用户手动选定的语言。
- **`CAP-06-11` 相邻非正文块之间紧凑留白点击插入正文**：相邻两张非正文块（代码块↔代码块、代码块↔表格、表格↔表格，以及图片/公式/Mermaid/白板/分割线等相邻原子块，由 `mica_editor::needs_inter_block_insert_gap` 统一判定并在 `atomic_blocks::render_atomic_block` 集中渲染）之间不展示常驻「＋ 插入段落」提示文字，保持紧凑间距（`10px` 整段可点击隐形热区，指针悬停显示文本光标，且表格相邻时自动收起负外边距避免遮盖热区）；点击两块之间的空白区域即自动插入一个可立即输入的空段落并聚焦光标，两侧块保持原样，按一次撤销恢复相邻。
- **`CAP-06-12` 自定义围栏的源码回退**：当前设备未安装对应渲染器时，围栏以普通代码块打开。整块随 Markdown 导出或随其他块复制粘贴后，保留语言标识与原始文本（含末尾空行）。协作者可编辑源码并通过现有增量同步写回。HTML 导出与公开分享展示转义的源码。
  - Windows 启用与围栏匹配的只读渲染器后，该块原位呈现预览。Web 和 Android 的 v1 宿主继续使用可编辑源码。「编辑源码」切回原有代码块编辑器，「查看预览」按最新源码重绘。插件失败保留本块的源码入口，其他块可继续使用。停用或卸载后，现有围栏直接回到源码。[可安装的阅读时间线](../../examples/extensions/timeline.micaext) · [样例源码](../../examples/plugins/timeline/src/lib.rs) · [可导入的时间线页面](../../examples/extensions/timeline-preview.md)

---

## 历史踩坑与反例

- **反例 1（受控 `.value(...)` 导致 Backspace 失效）**：`nsh_base::editor()` 传入了受控 `.value(live_src.get())`，按 Backspace 时外部旧值覆盖内部编辑状态导致删除键完全无效。改用 `.default_value(...).auto_focus(true)` + `update_block_source_live` 彻底根治。
- **反例 2（画板遮挡上方代码块的语言下拉菜单）**：下拉菜单作为代码块内部 `absolute` 子元素渲染，遇到下方紧邻的 `canvas` 内嵌画板（后绘制层叠序更高）时被画板拦腰截断。必须改用顶层 `overlay().anchor(...)`。
- **反例 3（代码块内按 Backspace 误删正文）**：正文全局 `backspace` 绑定未在 `focused_code_block.is_some()` 时注销，导致代码块内按键被外层劫持。
- **反例 4（`nsh_base::editor()` 获焦后 LIFO 键位表覆盖导致空代码块 Backspace/Delete 无效）**：`nsh-core::Keymap::find_with` 采用逆序查找（后注册者优先）。`editor_view.rs` 在设置 `focused_code_block` 时先注册了 `backspace`，一帧后子组件 `nsh_base::editor()` 收到 OS Focus 触发其内部 `effect` 在队尾追加了自身的 `backspace`/`delete`，彻底遮蔽了外层删块绑定，且空代码块未绑定 `delete`。根治方案：在 `editor().on_focus`（同步 + 微任务 `spawn`）、`on_change` 与 `on_selection_change` 中递增 `code_key_rev` 重新排到键位表队尾，`on_blur` 清空避免干扰标题/语言输入，并对空代码块同时绑定 `backspace` 与 `delete`（`app_flows::regression_code_block_backspace_and_delete_after_live_focus` 覆盖全路径）。
- **反例 5（代码块内按回车光标向上跳动）**：`nsh_base::editor()` 在 `Command::Newline` 后同步调用 `show_caret()`，此时 `grow_height` 尚未完成新一帧布局，`viewport.height` 仍是旧高度（少 1 行），导致内部 `vscroll` 误判光标越界并将 `scroll_y` 向上推 1 行（文字与光标瞬间上跳 22px）。根治方案：取消 `max_rows` 内滚上限（改为随行自然增高，外层文档虚拟列表统一滚动）、`cursor_surrounding_lines(Some(0))`，并在 `on_change` 行数变化时于同帧微任务调用 `EditorApi::scroll_to_line(0)`，在帧提交前将内部 `scroll_y` 归零。
- **反例 6（代码块内连续 Backspace 严重卡顿甚至无响应，且自动识别语言不生效）**：多处叠加导致：① `render_virtual_block_row` 按 `rev_sig` 每次敲键整卡销毁重建代码块（含工具栏、3 个 `overlay()`、`text_ref` 与全部高亮子视图）；② `text_geometry::lines_usable_for_text` 拒绝删字后的过期超长布局后，单次 Backspace 在同帧内被 IME 定位与选区浮层各调用一次全量 `synthesize_wrapped_lines`，对 60+ 行代码块触发上百次同步 DirectWrite `text_measurer` 调用；③ DirectWrite `line.width` 不计尾随空格，自动缩进空行 `"    "` 上光标被画在 `x = 0`，连续 Backspace 删空格时视觉“纹丝不动”；④ 在缩进代码行后按回车再粘贴时，直接拼接在自动插入的缩进空格后导致粘贴首行莫名右移留白。根治方案：代码块去耦 `rev_sig`；`VisibleLayoutCache::resolve_lines_cached` 增加增量行复用（未改行零 `measure`）与同帧缓存，`schedule_ime_sink_pos_update` 合并节流；`measure_line_prefix` 用哨兵法准确度量尾随空白；连续双回车清理空白行缩进并在回车紧接粘贴/多行/带缩进粘贴时替换自动缩进空白。
- **反例 7（#229，外侧工具条作为 `virtual_list` 行内负 Y 子节点导致鼠标上移即消失）**：`code-block-toolbar` 曾以 `.absolute().bottom(relative(1.0)).z_index(20)` 挂载在 `code-block-card` 内部，其 `-27px..0px` 区域超出当前行上沿伸入上一行 `Cell[index - 1]`；`virtual_list` 复用池不按行号重排 DOM/子视图顺序，且局部 `z_index` 无法抬升越过兄弟 Cell，导致光标不在代码块内仅靠悬停时，鼠标向上移动到工具条瞬间命中切走触发 `on_mouse_leave` 并立刻卸载工具条。根治方案：将外侧工具条提升为顶层 `overlay()` 锚定 `code-block-card`（`Placement::Top`、`Align::End`、`offset(-1px)`），配合卡片/工具条双端悬停与 `75ms` 离开防抖（带 `row_alive` 与代际号），并在滚动顶出 `paper_page_top` 时透明且禁交互。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-06-01` 无框暖灰卡片、默认不换行横向滚动与配置 | P1 | 全端 | ✅ | `block_code.rs` + `app_flows::block_boundaries::mobile_code_block_does_not_wrap_long_lines_by_default` |
| `CAP-06-02` `min_rows(1)` 零底部死行 | P1 | 全端 | ✅ | `block_code.rs::render_code_block_view` |
| `CAP-06-03` 懒挂载编辑态与 `` ``` `` 自动聚焦 | P0 | 全端 | ✅ | `app_flows::regression_typing_backtick_caret_focus_and_code_block_backspace` |
| `CAP-06-04` / `05` 悬停工具条与顶层防遮挡语言选择 | P0 | 桌面/Web | ✅ | `app_flows::virtualized_editor_code_overlay_mermaid_lightbox_and_page_switch` + `app_flows::regression_code_block_hover_toolbar_stays_visible_when_moving_cursor_onto_toolbar` |
| `CAP-06-06` / `07` 换行/行号/标题/AI/删除/长代码块本地折叠 | P1 | 桌面/Web | ✅ | `app_flows::regression_capability_gaps_closed`（换行/行号/AI/删除 + `code-menu-title` 底部内联标题编辑并持久化 `code-block-caption`） + `budget_tests::per_block_typing_does_not_bump_structure_rev_budget` |
| `CAP-06-08` 代码块内输入与 Backspace/Delete | P0 | 全端 | ✅ | `app_flows::regression_typing_backtick_caret_focus_and_code_block_backspace` + `app_flows::regression_code_auto_lang_fast_backspace_image_caret_and_indent_buttons` + `app_flows::regression_list_tab_code_paste_and_backspace` + `text_geometry::tests::lines_usable_for_text_rejects_stale_longer_layout_after_backspace` |
| `CAP-06-09` 光标在 `(0,0)` 或空块按 Backspace/Delete 删除代码块 | P0 | 桌面/Web | ✅ | `app_flows::regression_code_block_backspace_and_delete_after_live_focus` + `app_flows::regression_fifteen_editor_ux_fixes` |
| `CAP-06-10` 语法高亮主题适配与自动语言识别 | P1 | 全端 | ✅ | `block_views::tests::resolve_code_block_language_display_detects_bash_and_hides_auto` + `app_flows::regression_code_auto_lang_fast_backspace_image_caret_and_indent_buttons` + `app_flows::regression_capability_gaps_closed` |
| `CAP-06-11` 在相邻代码块/表格等非正文块之间插入和撤销正文段落 | P1 | 桌面/Web | ✅ | `app_flows::block_boundaries::adjacent_code_blocks_accept_a_paragraph_between_them` + `app_flows::block_boundaries::code_block_and_table_accept_a_paragraph_between_them_in_both_orders` |
| `CAP-06-12` 自定义围栏源码回退 | P1 | 共享编辑内核、Windows、Web、服务端 | Windows 与 Chromium 同页联动已验，Android 真机待验 | [同页时间线回放](../../e2e/extension_timeline.mjs) · [编辑与复制](../../crates/mica-editor/tests/plugin_fences.rs) · [HTML 导出与公开分享](../../crates/api-server/src/routes/documents/export_snapshot_pg_tests.rs) |

---

## 演进记录

- **2027-01-02（修复代码块右上角外侧工具条鼠标移入消失，#229，`CAP-06-04`）**：将 `code-block-toolbar` 提升为顶层 `overlay()` 锚定 `code-block-card`（`Placement::Top` + `Align::End` + `offset(-1px)` + `4px` 底距），彻底绕开 `virtual_list` 相邻复用行层叠裁切；拆分为卡片与工具条双端悬停状态并加 `75ms` 离开防抖（带 `row_alive` 与代际号），在滚动顶出 `paper_page_top` 时自动隐藏并禁交互；新增 `app_flows::regression_code_block_hover_toolbar_stays_visible_when_moving_cursor_onto_toolbar` 覆盖非焦点态悬停→上移→点击切语言→移开收起全流程。
- **2026-12-27（相邻非正文块统一支持点击插行，#217，`CAP-06-11`）**：在 L2 `mica_editor::interaction::needs_inter_block_insert_gap` 统一判定所有无正文行尾回车的非正文块（代码块、表格、图片、分割线、公式、Mermaid、白板、内嵌数据库），将原先仅存在于 `block_code.rs` 的 `10px` 点击插行热区上收至 `atomic_blocks.rs::render_atomic_block` 统一渲染（代码块↔代码块保持 `insert-between-code-blocks`，其余相邻对使用 `insert-between-blocks`），同时在 `table_view.rs` 与 `block_code.rs` 中消除相邻时的负/冗余外边距，避免表格顶/底操作条遮挡热区；新增 `code_block_and_table_accept_a_paragraph_between_them_in_both_orders` 验证双向插入、几何非重叠与撤销恢复。
- **2026-12-26（代码块工具条迁至右上角外侧，`CAP-06-04`）**：将 `code-block-toolbar` 从代码块内侧右上角（`top: 6px, right: 8px`，长首行时遮挡代码且图标透明糊字）迁至代码块**右上角外侧上方**（`bottom: 100%` + `3px` 悬停桥接 + `right: 0` 齐平），采用与代码块同色系的扁平浅灰底 + `1px` 细边框，既保持灰色代码卡片严格贴合内容高度（零增高），又彻底消除首行代码遮挡；并在 `app_flows::virtualized_editor_code_overlay_mermaid_lightbox_and_page_switch` 补齐外侧非重叠几何断言。
- **2026-12-26（长代码块本地折叠与虚拟列表渲染预算，`CAP-06-06`）**：超过 6 行的代码块工具栏新增纯本地视图态「折叠 / 展开」切换（折叠后保留前 4 行并显示「展开全部 N 行 ▾」药丸，绝不修改 Markdown 围栏语法），并新增 `budget_tests::per_block_typing_does_not_bump_structure_rev_budget` 锁死块内输入零 `structure_rev` 抖动。

- **2026-12-20**（#212，`CAP-06-01`）：修复代码块横向溢出时底部横向滚动条紧贴末行代码的问题；通过比较 `code-block-scroll` 视口宽度与 `code-block-editor` 内容宽度动态感知横向溢出（开启自动换行或未溢出时保持 `0px` 零额外增高），溢出时在 `code-block-scroll` 内部预留 `14px` 底部留白并相应将卡片外底距由 `12px` 收敛为 `4px`，使滚动条与代码文字之间保留清晰呼吸感，扩展 `mobile_code_block_does_not_wrap_long_lines_by_default` 断言溢出与非溢出双场景。
- **2026-12-22（代码语言自动识别下沉后台、粘贴即固化与通用 HTML 属性识别，`CAP-06-04`/`05`/`10`）**：① 语言下拉菜单移除「自动识别」，以「纯文本」置顶兜底，工具栏胶囊永远只展示具体语言或「纯文本」（手动选中「纯文本」后锁定为 `plain` 不再自动改写）；② 粘贴无语言标记的代码块（或向空/未指定语言代码块粘贴代码）时在 `mica-editor` 即刻运行 `detect_code_language` 并将识别出的具体语言写入 `data.language`；③ `md-core` HTML 粘贴补齐编辑器无关的 `data-language` / `data-lang` / `data-code-language` 与命中已知语言表的 `lang` 属性（自动忽略 `en`/`zh-CN` 等自然语言），并补强 `| sh`、`bash -c`、`docker pull`/`kubectl get` 等明确 shell 命令行检测。
- **2026-12-26（补齐主流语言与 `Log` 日志语法自动识别、对齐语言下拉菜单、超长代码块底部常显横向滚动条，`CAP-06-01`/`05`/`10`）**：① `md-core` 新增 `log`（含 syslog / `dmesg` / ISO8601 日志自动识别与注释/时间/进程/Error 告警分层高亮）、`env`、`http`、`batch`、`cmake`、`scss`、`csv` 语法及 `systemd`/`service`/`properties`/`vue`/`svelte` 等别名；② `block_code.rs` 下拉菜单补齐全部已有与新增语言（含此前未露出的 `Protobuf`/`LaTeX`/`Nix`/`Perl`/`R`/`Objective-C`/`Elixir`/`Haskell`/`Groovy`/`Zig`）并用单测锁死“引擎支持的语言不得漏出下拉菜单”；③ 超长不换行代码块底部挂载 `ScrollbarMode::Always` 横向滚动条（`code-block-horizontal-scrollbar`），即使鼠标不悬停也自动显示截断提示与可拖拽滑块，未溢出或开启自动换行时收起为 `0px`；④ `mcp-server` 连接指引补充代码围栏选型建议（日志用 ```` ```log ````、命令用 ```` ```bash ```` 等）。
- **2026-12-07**（#202 / #203，`CAP-06-01` / `CAP-06-11`）：① 代码块预览态与编辑态在默认 `wrap=false` 时显式应用 `whitespace_nowrap()` 并嵌套水平滚动容器（`code-block-scroll`），彻底解决窄屏移动端超长命令行被强行折断截断的问题，新增 `375×812` 窄屏回归测试 `mobile_code_block_does_not_wrap_long_lines_by_default`；② 移除相邻代码块之间的「＋ 插入段落」提示文字，合并上下外边距并将块间间距收紧至 `10px` 全区域可点击插入空行热区，更新 `adjacent_code_blocks_accept_a_paragraph_between_them` 回归断言。
- **2026-12-04**：加入自定义围栏回退契约。反例是插件源码中包含 shell 的 shebang 时，粘贴语言识别会把围栏标签改成 `bash`；现将此修复限定在语法高亮器识别的语言。Markdown 写出同时保留闭合围栏前属于源码的换行。
- 2026-12-04 在同一个 PostgreSQL 测试工作区验证时间线。Windows 原生无头界面安装样例并显示「春季书会」。Chromium 直接编辑围栏源码，Windows 在线收到修改后显示「春季书会确认」。两端分别卸载扩展后都能读到修改后的源码。

- **2026-12-01**：为相邻代码块提供插入正文的直接入口，保留代码块内回车换行的行为（#201）。

- **2026-11-23**：沉淀顶层 `overlay()` 防遮挡、非受控编辑器修复 Backspace、懒挂载与 `(0,0)` 按 Backspace 删除代码块规则（对应 `3f033c30` / `72d84877` / `ff104b87`）。
- **2026-11-23（补齐迭代）**：补齐非聚焦预览态基于 L1 `md-core` 的 6 色语法高亮与底部居中标题内联编辑（`CAP-06-06` / `10`）。
- **2026-11-23（根因修复）**：修复 `nsh_base::editor()` 获焦后 LIFO 键位表覆盖外层 `backspace`/`delete` 导致空代码块无法按后退/删除键删除的根因，新增 `code_is_empty` + `code_key_rev`（`on_focus` 同步+微任务重排、`on_blur` 释放）并补齐 `Delete` 删空块及 4 场景真实焦点回归测试。
- **2026-11-27（代码块 Backspace 流畅度与自动语言识别修复）**：代码块外层行挂载与 `rev_sig` 解耦避免敲键整卡销毁重建，`lines_usable_for_text` 拒绝删字后的过期超长布局；新建代码块默认 `auto` 并接入 `mica_md::highlight::detect_code_language`，识别到语言后直接展示具体语言名（如 `bash ▾`）替代 `auto ▾`（`CAP-06-04`/`08`/`10`）。
- **2026-11-27（代码块增量布局复用、尾随空白光标与粘贴去重缩进修复）**：`VisibleLayoutCache::resolve_lines_cached` 对未变更行零 `measure()` 复用并做同帧缓存、`schedule_ime_sink_pos_update` 合并节流，消除长代码块 Backspace 卡顿；`measure_text_advance` 修正 DirectWrite 尾随空白光标停在 `x = 0` 的问题；代码块内自动缩进空行二次回车自动清零，紧接回车粘贴或粘贴多行/带缩进代码时替换行首自动缩进空白不再留下多余行首空白（`CAP-06-08`）。
