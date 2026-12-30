# 01 — 光标、聚焦、中文 IME 输入与基础打字

> **适用范围**：桌面端（Windows / macOS / Linux）、Web、移动端。  
> **技术栈无关契约**：无论底层使用自绘文本画布、系统原生文本代理还是 DOM `contenteditable`，均须满足本规格。

## 核心不变量

1. **坐标系统统一为 UTF-16 偏移**：光标位置 `(block_index, utf16_offset)` 与行内 marks 严格对齐，绝不在 Emoji 代理对或组合字素簇中间劈开光标。
2. **焦点归属单一权威**：任意时刻，页面标题、正文 IME 代理、代码块编辑器、表格单元格、查找栏、弹窗输入框至多只有一个持有键盘焦点；隐藏光标绝不与内嵌编辑器双光标并存。
3. **打字期间绝不重置平台输入缓冲**：严禁在每个字符提交后同步清空平台 IME 代理控件的值，防止 `WM_CHAR`/`EN_CHANGE` 或 IME 提交竞态造成字符双写或吞符号。

---

## 能力与交互规格

### 光标显示与定位
- **`CAP-01-01` 光标闪烁与失焦隐藏**：正文聚焦且选区折叠时，光标立即常亮呈现，随后以约 `530ms` 周期平滑闪烁；光标移动或打字时重置为常亮（不出现“正在打字却隐身”）；焦点离开正文（点击标题、代码块、表格、侧边栏、页边距或切窗口）时立即隐藏光标。
- **`CAP-01-02` 精确点击命中与字形校准**：点击文字任意位置时，光标落到最近的字符边界（按平台真实行宽比例校准），CJK、英文混排、等宽行内代码、Emoji 代理对均无明显偏移；点击行末右侧空白落在行尾，点击行首左侧落在偏移 0。
- **`CAP-01-03` 连续上下方向键保持视觉列**：在多行折行段落内按 `↑`/`↓` 时，维持期望视觉 `x` 坐标（`preferredX`），穿过短行到达下一长行时尽量回到原列；左右移动或点击后清除 `preferredX`。

### 中文 IME 与连续打字
- **`CAP-01-04` 连续打字零重复、零吞字符**：快速输入普通字母（如 `test`）、标点与特殊符号（特别是反引号 `` ` ``、单双引号、中文标点）时，字符逐一准确落盘，绝不出现首字双写（如 `ttest`）或反引号无响应。
- **`CAP-01-05` 中文 / CJK 组合预编辑（Composition）**：拼写中文（如微软拼音、搜狗、macOS 拼音）时，实时在光标处渲染带下划线的预编辑文本（preedit）并将原生 IME 代理锚定在光标附近；代理控件必须采用单行输入框（`multiline(false)` + 充足单行宽度 `240px`），确保 Windows 微软拼音（TSF）候选词浮窗始终紧贴输入光标而不随拼音变长逐行下移；组合期间 `Enter`/`Backspace`/`Esc` 归输入法候选窗消费，不误删正文、不误拆分段落；上屏后预编辑消失、正文一次性落盘。
- **`CAP-01-06` 跨块选中后直接中文输入**：选中跨多块内容后直接用中文 IME 拼写上屏，能完整替换跨块选区并保留新输入内容，不双写预编辑文本（对齐原版 `ProseInputSession` 语义）。

### 块级键盘结构规则
- **`CAP-01-07` `Enter` / `Shift+Enter` 行为**：
  - 普通段落/标题内按 `Enter`：在光标处拆分块；光标在非空块偏移 `0` 按 `Enter` 时，在上方插入空段落并保留下方原块格式。
  - 列表/待办/引用块非空行按 `Enter`：延续同类型与同缩进；空列表/空待办/空引用按 `Enter`：退出当前格式降级为普通段落。
  - `Shift+Enter`：块内插入硬换行（按 Mica 约定以 `\` + `\n` 存储）。
- **`CAP-01-08` `Backspace` 阶梯退化规则**：
  - 嵌套列表偏移 `0` 按 `Backspace`：先减一层缩进（`outdent`）。
  - 顶层列表/待办/引用/空标题偏移 `0` 按 `Backspace`：先剥离块样式转为普通段落，不直接与上一段合并。
  - 引用第一行偏移 `0` 按 `Backspace`：先退出引用变成普通段落，行内格式保留；引用中间的行仍与上一行合并。
  - 普通段落偏移 `0` 按 `Backspace`：与上一段落合并。上一块是表格、图片、分割线等原子块时，第一次只选中它（空行同时删掉），再按一次才删除；`Delete` 在段尾遇到下方的原子块同样如此。
- **`CAP-01-09` 页面标题与首行双向切换（回车下移 / 回退聚焦标题末尾）**：
  - 在页面标题按 `Enter`：若正文首行已有内容（或为非普通段落块），在索引 `0` 插入一个新空普通段落并将原首行下移至索引 `1`，光标落在新空行 `(0, 0)`；若文档本身为空白页（仅 1 个空段落），直接聚焦 `(0, 0)`；同时须具备单 tick 回车去重守卫，阻止 Web 端同一次 `keydown(Enter)` 冒泡到正文触发 `SplitBlock` 插入多余空行。
  - 光标位于正文首段开头时，按 `Backspace`（Windows 空输入代理也接受 `Delete`）会移除下方仍有正文的首个空行，再将光标移到**标题末尾**。首个空行既可以是独立段落，也可以由同段的 `Shift+Enter` 换行产生。后续文字和行内格式保留。若首行已有文字或整页仅剩一个空段落，则直接跳至标题末尾。
- **`CAP-01-10` 点击正文底部空白自动新建下一行**：点击正文最后一块下方的空白区域时，若末块已是空段落则直接聚焦它；若末块非空或为非文本块（表格、代码块、图片、分割线、公式等），自动在文档末尾追加一个新空段落并聚焦。
- **`CAP-01-11` 空白文档无占位提示文案**：新建空白页面直接呈现干净编辑画布，不显示「输入正文，或输入 / 唤出命令...」类冗余占位文字。

### 焦点归还
- **`CAP-01-14` 关掉弹层后接着写**：正在正文（含代码块）、页面标题、表格单元格或分屏里写字时，打开再关闭搜索、命令面板、设置、⋯ 菜单、版本历史等弹层，或点击收藏、复制链接、复制路径、阅读模式、侧栏与右侧栏开关之后，焦点回到原来的输入处，光标位置不变，直接打字即可。以下情况不归还：正文已没有光标（如点了左右页边，选区随之取消）、已换到别的页面、仍有别的弹层打开、处于阅读模式、上次是触屏点入（否则会弹出软键盘）。

### Markdown 即时输入规则（Input Rules）
- **`CAP-01-12` 行首块级输入规则**：行首输入 `# `..`###### ` 转 H1–H6；`- ` / `* ` / `+ ` 转无序列表；`1. ` 转有序列表；`[] ` / `[ ] ` / `[x] ` 转待办；`> ` 转引用；`---` / `***` 转分割线；`` ``` ``（含可选语言名）自动转换为代码块并将焦点直接移入代码块编辑器；`$$` 转块级公式。
- **`CAP-01-13` 行内配对输入规则**：输入 `**text**`、`*text*`、`~~text~~`、`` `code` `` 闭合触发后即时转为对应行内 mark，不残留原始语法符号。

---

## 历史踩坑与反例（切勿重犯）

- **反例 1（`ttest` 与吞反引号）**：在 `selection_sig` 的响应式副作用中每次输入都清空隐藏 `input()` 的 `value`，与 Windows `WM_CHAR`/`EN_CHANGE` 竞争，导致连续键入产生 `ttest` 并且 `` ` `` 被吞掉。应允许缓冲自然累积至 `SINK_LIMIT`（如 64B），仅在点击跳光标、结构按键、粘贴或失焦时清空。
- **反例 2（切页残留焦点锁死正文快捷键）**：从含聚焦代码块的页面切换到另一页面后，未清理旧 `block_id` 的 `focused_code_block`，导致新页面上 `Ctrl+A` 等全部正文快捷键失效。结构变更时必须按当前存活 `block_id` 裁剪焦点状态。
- **反例 3（光标滞后一帧）**：输入字符后先算光标位置，下一帧平台 `TextLayout` 回调才更新行宽，导致光标停在 `ttes|t`。必须在 `TextLayout` 回调行几何变化时主动通知光标层重绘。
- **反例 4（微软拼音候选框随拼音变长不断下移）**：`mica-editor-ime-sink` 若设为 `1px` 宽 `multiline(true)` 输入框，Windows TSF 会按单个字母竖向折行撑高代理控件，导致系统输入法候选框每打一个拼音字母就向下漂移一行。必须保持单行足够宽度（`240px`，`multiline(false)` + `SubmitBehavior::Submit`）。
- **反例 5（浏览器 Web 端在标题末尾回车跳转正文多出一个空行）**：标题 `on_submit` 将焦点切入 `mica-editor-ime-sink` 后，浏览器在同一事件帧继续向新聚焦输入控件派发 `Enter` 键事件，触发 `SplitBlock` 在第 0 行多插空段落。必须通过 `title_enter_dedup` 单 tick 去重守卫拦截同帧重复回车。
- **反例 6（富文本行内代码/高亮/粗体段落走原始 `EventKind::TextLayout` + 单字体近似导致漏选、光标停在字中间、回车拆错词）**：`nsh` 为带水平内边距的行内 span（如行内代码 `.px(3px)`、高亮 `.px(2px)`）在排版串中插入合成占位符，且混合等宽/粗体字体宽度与纯正文字体不同；若仅在含公式段落才用 `Text::on_text_layout`（`TextGeometry`），其余普通富文本段落就会退回单字体 `measure_line_prefix` 近似，造成末尾文字漏选、无法点到行尾、光标落在汉字正中、视觉光标与逻辑拆分点错位（如在 `Spine。` 后回车却把 `Spine。` 移到下一行）。必须对全部正文块与表格单元格统一挂载 `Text::on_text_layout`（带 `text_hash` 新鲜度校验），直接复用平台 `TextGeometry::{hit_test, caret_rect, range_rects, lines}`。
- **反例 7（Android 软键盘在单行 IME 代理按回车无响应，#213）**：`mica-editor-ime-sink` 为单行代理（`multiline(false)` + `SubmitBehavior::Submit`）。Android 软键盘回车走 `InputBox.onEditorAction` / `commitText("\n")`，仅派发 `EventKind::KeyPress("Enter")` 与 `EventKind::SubmitEditing`（`on_submit`），不触发桌面硬件 `KeyDown("enter")` 全局快捷键。若 IME 代理未在 `.on_key_press("Enter")` 与 `.on_submit` 接入 `EditorKeyAction::Enter`（并配单 tick `enter_dispatched_this_tick` 去重守卫防止桌面/Android 同帧双触发），移动端正文回车将完全无效。
- **反例 8（正文/代码块 IME 预编辑采用绝对定位浮层导致行中打字与已有文字重影）**：`prose.rs` 与 `block_code.rs` 若在光标层用 `position: absolute` 独立绘制 `mica-ime-preedit`（且位于正文文本图层之下），在已有文字中间输入中文拼音未上屏前，后续正文不会向右退让，导致拼音预编辑与正文文字直接重叠重影。必须像表格单元格一样通过块级 `computed` `local_preedit` 将预编辑文本直接插入行内 `Text` 排版流（`build_inline_runs` / `render_highlighted_code_text`），并在预编辑活跃期间跳过 `TextGeometry` / `TextLayout` 缓存覆写，保证后续文字自然右移折行、零重影且非活跃块零重绘。

- **反例 9（关掉弹层后输入法“突然失效”）**：点按钮、点空白或在输入框里按 Esc，各平台都会让输入框失焦，且不会自动归还。之后打字没有去处；Windows 只在输入框有焦点时启用输入法，于是候选窗也出不来，要点一下正文才恢复。弹层与按钮须通过 `focus_return::FocusReturn` 归还焦点。归还要等到下一帧：到期的定时器会在同一次按键处理里执行，而 Esc 的失焦发生在快捷键关闭弹层之后，会把刚归还的焦点再次拿走。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-01-01` 光标闪烁与失焦隐藏 | P0 | 桌面/Web | ✅ | `app_flows::regression_typing_backtick_caret_focus_and_code_block_backspace` |
| `CAP-01-02` 点击命中与字形校准 | P0 | 全端 | ✅ | `text_geometry::tests::caret_selection_and_hit_test_work_for_cjk_ascii_and_emoji_surrogates` |
| `CAP-01-03` 连续上下方向键保持列 | P1 | 桌面/Web | ✅ | `editor_positioning::move_caret_vertical_preserving_x`（跨行+跨块保持 `preferred_x`）+ `text_geometry::tests::multi_line_vertical_navigation_and_selection_span_lines` |
| `CAP-01-04` 连续打字与反引号不丢失 | P0 | 桌面/Web | ✅ | `app_flows::regression_typing_backtick_caret_focus_and_code_block_backspace` |
| `CAP-01-05` CJK IME 预编辑与上屏 | P0 | 全端 | ✅ | `editor_positioning::schedule_ime_sink_pos_update` + `mica-editor::ime_update_handles_cjk_composition_commit_and_input_rules` + `block_views::inline_runs::tests::build_inline_runs_inserts_ime_preedit_inline_and_pushes_trailing_text` + `app_flows::regression_ime_sink_single_line_width_and_title_enter_no_extra_blank_line` + `app_flows::regression_ime_preedit_flows_inline_without_ghosting_over_existing_prose` |
| `CAP-01-06` 跨块选中后直接中文输入 | P1 | 桌面/Web | ✅ | `mica-editor` 内核测试 + 2026-11-28 实机跨块选区中文 IME 原位替换验收通过 |
| `CAP-01-07` Enter / Shift+Enter 规则 | P0 | 全端 | ✅ | `mica-editor::insert_text_split_and_backspace_merge_with_undo_redo` |
| `CAP-01-08` Backspace 阶梯退化 | P0 | 全端 | ✅ | `mica-editor::list_indent_outdent_and_todo_toggle` + `mica-editor::backspace_and_delete_next_to_an_atomic_block_never_drop_it_on_first_press` |
| `CAP-01-09` 标题回车下移与首行回退标题 | P1 | 桌面/Web | ✅ | `editor_keys.rs::try_backspace_to_title`、`app_flows::regression_ime_sink_single_line_width_and_title_enter_no_extra_blank_line`、`app_flows::block_boundaries::leading_empty_body_paragraph_is_removed_by_backspace` |
| `CAP-01-10` 底部点击自动新建空行 | P0 | 全端 | ✅ | `app_flows::regression_fifteen_editor_ux_fixes` |
| `CAP-01-11` 无冗余空页占位提示 | P1 | 全端 | ✅ | `app_flows::regression_fifteen_editor_ux_fixes` |
| `CAP-01-12` / `13` Markdown 输入规则 | P0 | 全端 | ✅ | `mica-editor::input_rules_match_headings_lists_quotes_code_and_inline_marks` |
| `CAP-01-14` 关掉弹层后接着写 | P0 | 桌面/Web | ✅ | `app_flows::input_keys::regression_the_caret_comes_back_after_a_dialog_closes` + `e2e/focus_return.mjs`；Windows 输入法尚未实机验证 |

---

## 演进记录

- **2026-12-30（关掉弹层后输入法“突然失效”，`CAP-01-14`）**：弹层、页头按钮和侧栏开关用过之后，焦点回到原来写字的地方。

- **2026-12-01**：补齐同一段落以硬换行开头时的退格行为，添加独立空段、段内空行与撤销回归用例（#196）。

- **2026-11-23**：基于 `main:clients/mica_flutter/lib/editor/` 与 `clients/mica_rust`（`ff104b87`）初版沉淀，纳入首行回退标题、底部新建行、移除占位提示、修复 `ttest`/吞反引号及光标闪烁规则。
- **2026-11-23（补齐迭代）**：新增 `editor_positioning.rs`，补齐跨块 `preferred_x` 垂直方向键保持列（`CAP-01-03`）与隐藏原生 IME 代理实时跟随光标定位（`CAP-01-05`）。
- **2026-11-28**：真机实测 `CAP-01-06`（跨块选区中文 IME 预编辑与原位替换、保留段首格式及 `Ctrl+Z` 整体撤销）通过，验收状态升级为 `✅`。
- **2026-11-28（IME 候选框定位与标题回车衔接）**：将 `mica-editor-ime-sink` 收口为单行代理（`multiline(false)` + `submit_behavior(Submit)`，充足单行宽度 `240px`），避免 Windows 微软拼音（TSF）在 `1px` 宽多行控件下按字符竖向折行导致候选框随输入逐字下移；同时为标题回车跳转正文加入单 tick 回车去重守卫，阻止浏览器 Web 端同一次 `keydown(Enter)` 冒泡到正文再触发 `SplitBlock` 插入多余空行。
- **2026-12-13（`CAP-01-09` 标题回车拆分首行正文、首行行首 Backspace 合并回标题 & 阅读模式全面增强）**：① 标题输入框接入实时 `on_selection_change` UTF-16 选区追踪，在标题中段/行首按 `Enter` 自动保留光标前内容作为标题，并将光标后内容以不带格式的纯正文段落（`EditorCommand::PrependParagraphWithText`）插至正文第一行且光标落于 `(0, 0)`；② 正文第一行行首 `(0, 0)` 按 `Backspace` 时，普通段落自动将首行纯文本追加至标题名称末尾并移除该首行（`EditorCommand::ConsumeLeadingTextForTitle`），光标精确落于拼接边界（带格式的标题/引用首块首次退格先退化为普通段落，再退格合并入标题），与标题回车形成无损互逆闭环；③ 阅读模式补齐页头直达切换按钮（`ed-reading-mode-btn` / `exit-reading-mode`）、跨平台快捷键 `Ctrl + Alt + R`、全局命令面板（`cmd-reading-mode`）、应用菜单「视图 → 切换阅读模式」以及表格增删柄/单元格输入与内嵌白板编辑按钮的只读锁护；已通过 `mica-editor` 单元测试与 `app_flows`（`first_line_backspace_appends_to_title_and_title_enter_splits_back_as_plain_text`、`reading_mode_locks_and_unlocks_from_the_page_menu`）回归验证。
- **2026-12-21（全正文块与表格单元格统一接入原生 `nsh_core::TextGeometry`）**：将 `VisibleLayoutCache` 与 `prose.rs` / `table_view.rs` / `editor_positioning.rs` / `editor_view.rs` / `touch_selection.rs` 全部升级为统一通过 `Text::on_text_layout` 缓存带 `text_hash` 新鲜度校验的原生 `TextGeometry`（含跨合成 span padding 占位符的 UTF-16 自动映射与精确字形簇几何），根治含多个行内代码胶囊与粗体段落中的选区漏字、无法点到行尾、光标停在汉字正中以及回车拆行错位问题；新增 `app_flows::regression_inline_code_and_bold_caret_selection_hit_test_and_split` 回归测试（`CAP-01-02`/`03`/`07`）。
- **2026-12-22（#213 Android 移动端正文软键盘回车修复，`CAP-01-07`）**：在 `editor_view.rs` 与 `secondary_editor.rs` 的隐藏单行 IME 代理 `mica-editor-ime-sink` 上补齐 `.on_key_press("Enter")`（不再受 `st.text.is_empty()` 限制）与 `.on_submit` 处理器，经 `EditorKeyAction::Enter` 同时支持正文换行拆块与 `/` 斜杠菜单确认，并加入单 tick `enter_dispatched_this_tick` 去重守卫防止桌面端 `on_key_with("enter")` 与 `on_key_press`/`on_submit` 双触发；新增 `Os::Android` + `Idiom::Phone` 回归测试 `app_flows::regression_issue_213_android_soft_keyboard_enter_splits_paragraph_and_confirms_slash_menu`。
- **2026-12-22（正文与代码块 IME 预编辑行内排版修复重影，`CAP-01-05`）**：移除 `prose.rs` 与 `block_code.rs` 光标层中导致行中打字与后续正文重影的绝对定位 `mica-ime-preedit` 浮层，改为按块级 `computed` `local_preedit` 将预编辑文本直接插入行内排版流（`build_inline_runs` 与 `render_highlighted_code_text`，预编辑期间隐藏空代码块占位提示与闪烁光标并冻结 `TextGeometry` 缓存），确保未上屏拼音将后续文字自然右推折行、无重影且非活跃块零重绘；同步新增单元测试与无头端到端回归 `app_flows::regression_ime_preedit_flows_inline_without_ghosting_over_existing_prose`。
- **2026-12-29（#224，引用首行退格删掉上方表格，`CAP-01-08`）**：引用的样式在 `data.quote` 上，退格的「先剥离样式」没有识别它，直接走到「上一块是原子块就删除」。改为引用首行先变正文；非空行旁的原子块第一次只选中。
