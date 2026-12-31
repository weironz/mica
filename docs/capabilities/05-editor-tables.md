# 05 — 表格编辑、列宽自适应与多单元格选择

> **适用范围**：桌面端、Web、移动端。

## 核心不变量

1. **单元格使用与段落同源的 `text + marks` 模型**：表格在块模型中为单一 `table` 块，每个单元格在内存中保存纯文本与 UTF-16 行内 marks，通过 `mica_md::decode_cell` / `encode_cell` 与 GFM Markdown 双向无损编解码。
2. **列宽比例驱动上下行严格对齐**：同一列在表头与所有数据行中的计算宽度必须完全一致，绝不出现竖线错位。
3. **表格嵌套焦点与正文隔离**：编辑单元格或选中多格区域时，正文隐藏 IME 代理失焦，键盘按键归表格独占。

---

## 能力与交互规格

### 列宽与布局
- **`CAP-05-01` 基于真实内容 `max-content` 封顶的自适应列宽**：
  - 未手动拖拽列宽时，先结合单元格字符宽度（区分 CJK、ASCII 窄/宽字形、表头/加粗与行内代码胶囊左右内边距）估算每列真实的单行像素需求 `max_content_px`，再按当前可用页宽执行类 CSS `table-layout: auto` 水位分配（`distribute_adaptive_col_pixels`）：
    - 当存在需要折行的长列时，单行需求不超过均分额度的短列（如「项目」「时间」「事件 / 阶段」）直接**封顶在自身 `max_content_px` 附近**（绝不随宽屏页宽按固定百分比被拉出大片空白），剩余全部宽度优先分配给长内容列以减少折行；
    - 当全表均可单行放下时，短列仅获得极小呼吸留白，多余页宽主要分配给长内容列（对称/空表则保持均衡）。
  - 若用户在 `model.widths` 中保存了自定义列宽比例，优先尊重用户调整值；点表角「自适应列宽」可一键恢复上述自适应计算。
- **`CAP-05-02` 自适应页宽与超宽横向滚动**：常规列数表格（`table_width == 1.0` 且 `col_count * 100px <= avail`）默认自适应贴合页面宽度并隐藏横向滚动条；当列数过多导致最小可读总宽超出页面宽度，或用户向右拖拽最右侧边缘/把中间列拖超相邻列最小宽（`table_width > 1.0`，最高 `4.0` 倍页宽）时，实时开启独立横向滚动并在表格底部展示高辨识度的圆角轨道与比例自适应滑块滚动条，向左拖回页宽内后自动隐藏。
  - 手指上下滑动经过列分隔线时优先让外层页面垂直滚动，绝不误触列宽拖拽或锁死滚动；仅当水平位移明显超过阈值（`PanActivation::horizontal` + Web `touch-action: pan-y`）时才进入列宽拖拽预览，松手后保存并可在同一张表上连续再次拖动。提交列宽会重建表格视图，松手回调须先结束本次拖动，再提交文档。
- **`CAP-05-03` 单元格所见即所得无跳变编辑与 `<br>` 多行换行**：展示态与点击聚焦编辑态共享同一套自动换行富文本渲染（含加粗、斜体、行内代码、删除线、链接、表头加粗与灰底色），仅叠加闪烁光标、浅蓝选区高亮与透明光标锚定 IME 代理；点击多行或表头单元格绝不塌陷为单行、绝不截断、绝不出现白底框或丢粗体，编辑文本时自动偏移保留已有行内 marks。GFM 表格中的 `<br>` / `<br/>` / `<br />` 行内 HTML 换行标签（行内代码 `` `<br>` `` 除外）在 `md-core` 编解码层统一归一为真实 `\n` 多行渲染并精确偏移周边 marks，导出 Markdown 时往返为 `<br>`、导出/粘贴 HTML 时保留 `<br />` / `<br>`，存量文档加载即生效。
  - 手机轻点单元格定位光标并进入编辑。双击同一处，拉丁字母连续词整词选中，连续中文按正文规则选取 1–2 个字；可见高亮与原生输入框中可编辑的选区一致。从正在编辑的单元格向上慢滑可滚动页面并收起单元格输入。

### 单元格编辑与多格选择
- **`CAP-05-04` 自由上下左右拖动选择多个单元格**：
  - 在任意单元格按下鼠标左键并向上、下、左、右任意方向拖动跨越到其他单元格时，自动退出单格输入态并实时高亮矩形选区 `[r0..=r1, c0..=c1]`（覆盖 `selection_bg` 背景）。
  - 当继续向上拖出表格顶部或向下拖出表格底部进入相邻块（含标题页头与页尾）时，自动清空表内多格态并无缝升级为跨块文档选区（锚定在表格块并继续向周围标题/正文/代码块扩选），绝不卡死在表格边界。
  - 单纯点击（不跨格拖动）则进入该单元格的实时编辑态；支持从已聚焦的单元格直接拖出跨格多选。
- **`CAP-05-05` 多单元格批量操作与三段式 `Mod+A` 渐进全选**：选中矩形多格区域后，支持 `Mod+C`（通过 `TableModel::copy_area` 输出 TSV + HTML + Markdown，可直接粘贴进 Excel/飞书或 Mica 其他表格）、`Mod+X`（复制并清空选中格）、`Delete`/`Backspace`（批量清空选中格内容）、`Esc`（取消多格选区）；在表格内连续按 `Mod+A` 遵循三段渐进升级：**第 1 次**选中当前单元格内全部文字（空单元格直接跳至整表）→ **第 2 次**（或局部多格选区时）扩选整张表格 → **第 3 次**退出表内态并将选区升级为全文内容（交还正文焦点，可直接 `Mod+C`/`Delete`）。
- **`CAP-05-06` 单元格键盘导航与实时编辑**：
  - 编辑单个单元格时输入实时同步到 CRDT，不触发整表卸载重建丢焦。
  - 支持 `Enter` / `Tab` / `Shift+Tab` 在单元格间顺序切换，末行末格按 `Tab`、末行任意格按 `Enter` 自动追加新行并聚焦首列；到达边界可顺滑退出到上下相邻正文块。
- **`CAP-05-07` 表格结构操作与全高列宽拖拽**：
  - 表格左上角提供整表锚点菜单（整表左/中/右对齐、自适应列宽、复制表格、删除表格）；每列顶部与每行左侧紧贴外沿提供行/列锚点胶囊，点击整行/整列高亮并弹出顶层 `overlay()` 菜单（上/下/左/右移动、前/后插入、列对齐、清空、删除）。
  - 表格右侧与底部紧贴网格外沿提供 `+` 扩展列/扩展行横竖条，不遮挡表头文字。
  - 所有列分隔线及表格最右外边界在**整张表全高（覆盖全部数据行而非仅首行）**均可悬停高亮并左右拖拽调整列宽/表宽：**拖动过程中单元格宽度、文字折行、表头列胶囊与横向滚动条 60fps 实时跟随变化**，松手时通过单次原子 `TableOp::SetLayout` 持久化（支持单步撤销）。
- **`CAP-05-08` 单元格内的格式、对齐与撤销都作用于表格**：
  - 光标在单元格内或选中多格时，格式按钮和快捷键（加粗、斜体、删除线、高亮、行内代码）作用于所选文字或所选单元格，按钮高亮反映当前格式，单元格不失焦。
  - 此时格式栏的「正文 / 标题」一组换成左、中、右对齐三个按钮，作用于所在列或所选各列；光标离开表格后换回。
  - `Mod+Z` / `Mod+Y` 走文档历史：同一单元格的连续输入合并为一步，新增的行、对齐与格式各为一步。撤销掉焦点所在的行后，焦点移到最后一行。
- **`CAP-05-09` 单元格内 `Home` / `End` 按逻辑行移动**：`Home` / `End` 把光标移到当前逻辑行（以 `Shift+Enter` 换行为界，自动折行不算）的开头 / 结尾，重复按不越行；加 `Shift` 则从选区不动的一端扩选到行首 / 行尾，之后的 `Shift+←` / `Shift+→`（及 `Ctrl` 按词）继续移动刚才移动的那一端。输入法组字期间不处理。
- **`CAP-05-10` 同步文档到达时继续编辑同一单元格**：打开云端页面先显示缓存，随后换成同步来的文档。两者内容相同时，正在编辑的单元格、其中的光标或文字选区，以及已选中的多格区域都保持不变；表格文字已不同时，退出该单元格。

---

## 历史踩坑与反例

- **反例 1（所有列 `.flex_1()` 均分）**：2 列表格第一列只有 2–4 个字（「项」「版本」「日期」），却硬占 50% 宽度，留下大片难看空白，同时右侧长内容被迫折成四五层。
- **反例 2（单元格彼此孤立无法框选）**：每个单元格仅放一个独立 `button()` + `input()`，拖动鼠标被困在单个单元格内，无法向上下左右框选多个单元格。
- **反例 3（跨格拖动与跨块拖动冲突 / 卡死表格边界）**：外层 `virtual_list` 行上的跨块文本拖选若直接忽略 `table_drag_anchor`，会劫持表内跨格拖拽；反之若一刀切 `return`，则从表格中间向上拖到顶部或向下拖到底部时会卡死在表格边界无法继续选到周围正文。正确判定为：指针仍在同一表格块内时放行表内多格选择；一旦指针越出表格进入不同块（或页头/页尾），立即将 `table_drag_anchor` 升级为锚定在表格块的 `drag_anchor` 跨块选区。

- **反例 4（点击单元格切换成单行白底 `input()`）**：聚焦单元格时把换行富文本替换成单行不透明输入框，导致多行文字瞬间塌陷截断、表头出现白底且丢失粗体与行内格式。必须保持单一富文本展示层，仅叠加光标/选区与透明 IME 代理。
- **反例 5（列宽拖拽条仅挂在首行表头）**：把 `ColResize` 句柄只放在 `r == 0` 的单元格内，用户在第 2..N 行悬停竖线时既无箭头提示也不能拖动调宽。列分隔线拖拽层必须覆盖表格网格全高（`top_0..bottom_0`）。
- **反例 6（单元格点击与格内拖选始终跳到尾部）**：① `cell_box.on_press_down`/`on_mouse_move` 把窗口级 `e.page_position` 传入 `hit_offset` 后却减去 `text_box.on_layout` 的父级局部坐标 `frame.origin`，导致算出的 `lx/ly` 远超格宽并恒落到 `max_off`；② 鼠标抬起时触发的 `on_press` 又无条件将 `desired_sel`/`visual_sel` 覆写回 `(end, end)` 冲掉格内选区；③ 缺少 `TextLayout` 折行兜底与聚焦时 `set_selection` 同步。根治方案：统一用 `cell_box` 局部坐标 `e.position` 命中、接入 `synthesize_wrapped_lines` 兜底、支持双击选词与三击全选、指针按下后拦截 `on_press` 尾部覆写，并在透明 IME 代理 `on_focus` 时同步 `desired_sel`。
- **反例 7（自适应列宽按截断权重算纯百分比，导致宽屏页短列空出 150px+ 死白）**：原 `compute_adaptive_table_layout` 把每列长度强行 `clamp(4.0, 64.0)` 并 `.powf(0.85)` 压缩后再算纯比例 `shares`，渲染时直接 `avail * share`；在 1300px+ 宽屏页面下，2 列键值表第一列和 3 列时间线前两列会被硬拉到 260–360px，留下大片空白并挤压长描述列。必须改为按真实 `max_content_px`（含行内代码胶囊内边距）结合实时 `avail` 做水位封顶分配，短列锁在单行内容宽附近，剩余空间全给长列。
- **反例 8（单元格内的按键留给输入框自己处理）**：输入框自带的撤销只知道本格的打字，撤不回 `Enter` 新增的行；格式命令落到表格块上则什么也不改。单元格激活时，撤销、重做和格式必须由表格层接管。
- **反例 9（单元格 `Home` / `End` 只移动一个字符）**：单元格的输入代理是 `1px` 宽的多行框，每个字符被软换行成单独一行，平台自带的 `Home` / `End` 只在视觉行内移动。单元格要支持 `Shift+Enter`，不能像正文代理那样改成单行；代理也不宜加宽，否则候选框会偏离光标。必须由单元格按逻辑行自己计算。平台的 `set_selection` 不带方向，因此还要自行记住选区不动的一端，否则 `Shift+Home` 后再按 `Shift+→` 会移动错误的一端。
- **反例 10（刚打开页面就点进单元格，约 200ms 后焦点跳回正文）**：同步文档替换缓存时，所有块换成服务端的 ID。重新渲染的表格按旧 ID 找不到自己，便当作表格已被删除，清空单元格焦点并把焦点交给正文输入代理。替换时必须先按新旧 ID 对应关系迁移单元格焦点与选区，再判断表格是否还在。表格重绘与编辑器的清理 effect 先后不定，两处都要先迁移。

---

## 刻意不做的能力边界（Non-Goals）

- **不支持手工拖拽调整表格行高（Row Height）**：
  - **同类产品对照**：Typora、Obsidian、Notion、飞书普通文档表格均不提供手工拖行高；少数支持行高拖拽的笔记产品（如基于 Tiptap HTML 富文本 + 类 Office 同步路线的 `nowen-note`）是将 `<tr style="height: ...">` 写入 HTML 富文本样式。
  - **Mica 刻意不做的原因**：
    1. **Markdown round-trip 不变量**：GFM 表格语法不存在行高属性，手工拉高空白行在导出标准 Markdown、MCP 读写或其他 Markdown 编辑器打开时必然丢失或被迫污染源码；
    2. **手势与交互冲突**：表格已承载全高列宽拖拽、行/列锚点胶囊、跨单元格自由框选与移动端垂直滚屏，在每条横线上叠加 `RowResize` 拖拽热区极易导致点击单元格末行、跨行框选或手机上下滑动误触；
    3. **响应式断行割裂**：桌面端拖出的固定像素行高在窄屏/移动端内容自动折行后会截断或被迫失效，跨端表现不一致；
    4. **更合理的既有解法**：行高由单元格内容与固定舒适内边距自动撑开最符合文档阅读直觉；需要多行或留白可直接使用单元格换行（`<br>`）；若未来确有整体紧凑度诉求，也应优先考虑整表密度预设（紧凑/标准），而非逐行手工拖像素高。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-05-01` 内容自适应列宽 | P0 | 全端 | ✅ | `table_view::tests::adaptive_table_column_widths_give_long_content_more_space` + `table_view::tests::wide_page_adaptive_table_caps_narrow_columns_to_max_content_without_dead_whitespace` + `app_flows::tables::regression_wide_page_table_keeps_narrow_first_column_compact_without_dead_whitespace` |
| `CAP-05-02` 自适应页宽与超宽横向滚动 | P0 | 全端 | ✅ | `table_view::tests::wide_five_column_table_fits_page_width_by_default_and_overflows_only_after_drag` + `app_flows::regression_table_default_fits_page_live_column_drag_and_right_edge_resize` + `app_flows::regression_wide_many_column_table_auto_overflows_with_bottom_scrollbar` |
| `CAP-05-03` 单元格所见即所得无跳变编辑、`<br>` 换行与 marks 保留 | P0 | 全端 | ✅ | `mica-md::table_cell_br_tags_decode_to_newlines_and_round_trip_without_affecting_code_spans` + `table_view::tests::splice_cell_marks_preserves_and_shifts_bold_marks_across_edits` + `app_flows::regression_table_wysiwyg_chrome_handles_expand_bars_and_hscroll` + `app_flows::regression_table_br_renders_multiline_and_progressive_ctrl_a_reaches_full_document` |
| `CAP-05-04` 自由上下左右拖选多单元格 | P0 | 桌面/Web | ✅ | `table_view.rs::render_table_cell` |
| `CAP-05-05` 多格复制/剪切/清空与三段式 `Mod+A` | P0 | 桌面/Web | ✅ | `mica-editor::table_model_crud_alignment_navigation_and_area_copy` + `editor_view.rs` + `app_flows::regression_table_br_renders_multiline_and_progressive_ctrl_a_reaches_full_document` |
| `CAP-05-06` 单元格编辑与 Tab/Enter 导航 | P0 | 全端 | ✅ | `mica-editor::table_ops_through_editor_session_and_undo` + `app_flows::regression_capability_gaps_closed` |
| `CAP-05-07` 全高实时列宽/右缘拖拽与左上锚点/右下扩展条 | P1 | 全端 | ✅ | `table_view::tests::compute_live_column_drag_handles_inner_dividers_overflow_and_right_edge` + `mica-editor::table_layout_supports_overflow_width_and_atomic_undo` + `app_flows::regression_table_default_fits_page_live_column_drag_and_right_edge_resize` |
| `CAP-05-08` 单元格格式、对齐按钮与撤销 | P0 | 全端 | ✅ | `mica-editor::table_text_marks_toggle_over_a_text_range_and_over_cells` + `mica-editor::undo_reverts_cell_typing_as_one_step_and_an_added_row_as_another` + `app_flows::regression_table_cell_formatting_alignment_and_undo_act_on_the_table` |
| `CAP-05-09` 单元格内 `Home` / `End` | P0 | 桌面/Web | ✅ | `table_cell_keys::tests::line_edges_stop_at_hard_breaks_and_count_utf16` + `app_flows::tables::regression_table_cell_home_end_reach_the_logical_line_edges` + `e2e/input_keys.mjs`（Chromium；Windows RichEdit 未实机验证） |
| `CAP-05-10` 同步文档到达时继续编辑同一单元格 | P0 | 全端 | ✅ | `app_flows::sync_focus::regression_table_cell_keeps_the_caret_when_the_synced_document_arrives` + `app_flows::sync_focus::regression_selected_table_cells_stay_selected_when_the_synced_document_arrives` + `e2e/input_keys.mjs`（Chromium，CPU 限速 6 倍） |

---

## 演进记录

- **2026-11-23**：沉淀内容自适应列宽、自由上下左右多单元格拖选与批量复制/清空规格（对应 `ff104b87`）。
- **2026-11-23（补齐迭代）**：补齐单元格键盘导航（`Tab`/`Shift+Tab`/`Up`/`Down`/`Escape` 走 `TableModel::navigate`）、悬停条 `− 行`/`− 列`/`对齐` 切换与表头列分隔线拖拽调宽（`CAP-05-06` / `07`）。
- **2026-11-24（全面对齐）**：独立拆出 `clients/mica_rust/src/table_view.rs`，统一所见即所得无跳变单元格编辑与行内 marks 保留、整表全高列宽/表宽拖拽、自适应横向滚动条，以及对齐旧版 Mica 的左上整表/行/列锚点菜单与右/底 `+` 扩展条。
- **2026-11-27（单元格中间定位光标与格内拖选修复）**：修复 `table_view.rs` 命中坐标混用 `page_position` 与父级局部 `frame.origin` 及 `on_press` 松手将选区强行拉回尾部的问题，补齐双击选词、三击全选、`TextLayout` 折行兜底与 `on_focus` 选区同步，并新增无头回归测试 `regression_table_cell_mid_click_places_caret_in_middle_and_drag_selects_substring`。
- **2026-11-27（默认贴合页宽、实时列宽跟随与最右边缘拖拽）**：① 移除 4+/5+ 列表格默认撑超页面宽度的强行扩展，默认一律按 `avail` 贴合页面宽度；② 扩展 `TableModel::table_width` 支持 `0.15..=4.0` 倍率并新增单步原子 `TableOp::SetLayout`，根治旧版像素值与 `clamp(0.15, 1.0)` 错配导致最右边缘拖拽完全无效的缺陷；③ 将 `resize_layer` 移至 `middle_row` 并预留 4px 右缘命中区，结合 `live_col_pxs` 响应式信号实现拖动中 60fps 实时重排内容与横向滚动条显隐，补齐单元及 `drag_and_hold` 端到端回归测试。
- **2026-12-01**（#197）移动 Web 提交列宽后可继续编辑。浏览器回归使用真实触摸事件连续调宽、调窄同一分隔线，并检查列宽和运行时异常。
- **2026-12-02** 移动 Web 的单元格沿用正文触摸连击计数。窄屏浏览器回归分别检查英文词和中文词的可见高亮、原生输入焦点和 UTF-16 选区。
- **2026-12-07**（#205，`CAP-05-02`）列数过多或窄屏下按最小可读列宽（`100px/列`）自动触发超宽横向滚动，同时抬高中间列分隔线拖拽最小列宽下限并在表格底部提供带清晰浅/深色轨道与圆角比例滑块的横向滚动条；新增 10 列表格无头回归测试 `regression_wide_many_column_table_auto_overflows_with_bottom_scrollbar`。
- **2026-12-10**（#207，`CAP-05-02` / `07`）表格全高列分隔线拖拽由按下即独占（`TouchClaim::on_start()`）改为水平激活门控（`TouchClaim::on_pan(PanActivation::horizontal(10px, 6px))`，Web 端自动附带 `touch-action: pan-y`），并记录按下初始 `page.x` 消除激活死区偏移；上下滑动遇到表格中线时原生优先垂直滚屏不再误触调宽，水平拖动仍实时跟手。新增移动端无头回归测试 `regression_vertical_scroll_over_table_divider_never_triggers_column_resize` 及浏览器测试覆盖。
- **2026-12-22（表格 `<br>` 多行换行解码与表格内三段式 `Mod+A` 渐进全选，`CAP-05-03` / `05`）**：① 在 `crates/md-core/src/serialize/export_md.rs` 的 `encode_table_cell` 与 `decode_table_cell` 中将行内 HTML `<br>` / `<br/>` / `<br />` 标记统一归一为 `\n` 并精确偏移 UTF-16 marks（保留行内代码 `` `<br>` `` 原文），同步补齐 HTML 导出/剪贴板 `<br />` / `<br>` 渲染与 HTML 表格粘贴保留 `<br>`，使存量与新建表格均正确多行展示且无损往返；② 在 `table_view.rs` 与 `editor_view.rs` 补齐表格内三段式 `Mod+A`（单元格内全选 → 整表全选 → 退出表格选中全文并交还正文焦点）；新增 `mica-md::table_cell_br_tags_decode_to_newlines_and_round_trip_without_affecting_code_spans` 与 `app_flows::regression_table_br_renders_multiline_and_progressive_ctrl_a_reaches_full_document` 回归测试。
- **2026-12-22（表格极轻暖灰斑马纹层次，`CAP-05-03`）**：在 `mica_theme.rs` 新增 `table_header_bg`（浅 `#F4F4F1` / 深 `#232323`）与 `table_stripe_bg`（浅 `#FAFAF8` / 深 `#1D1D1D`，自定义主题插件按 `surface_base`/`table_header_bg` 45% 自动混色派生），应用于 `table_view.rs` 偶数数据行、HTML/打印导出（`transfer.rs`）与公开分享页 CSS（`crates/markdown/src/lib.rs`），提升长表与多行参数表的横向可读性且不压低行内代码胶囊和蓝色选区对比度。
- **2026-12-26（宽页表格 `max-content` 封顶自适应列宽优化 & 记录不做行高拖拽的边界决策，`CAP-05-01`）**：① `table_view.rs` 引入 `visual_cell_content_px`（区分 CJK、ASCII 窄/宽字符、加粗与行内代码胶囊内边距）与 `distribute_adaptive_col_pixels`（类 CSS `table-layout: auto` 水位封顶分配），并在 `live_col_pxs` 中对未自定义列宽的默认表格直接按实时 `base_grid_w` 动态分配，根治宽屏下 2 列键值表与 3 列时间线表短列拉出 150px+ 死白的问题，新增单元测试与全宽页 `app_flows` 回归测试；② 在能力规格中明确记录「刻意不支持手工拖拽表格行高（Row Height）」的架构与交互边界依据。
- **2026-12-29（#219 / #221 / #226，`CAP-05-08`）**：单元格内格式按钮、快捷键和撤销此前都不生效；对齐只藏在左上角和列顶的菜单里。改为作用于表格，并在格式栏给出对齐按钮。另修：在末行非末列按 `Enter` 不新增行、光标消失（`CAP-05-06`）。
- **2026-12-30（`CAP-05-09`）**：单元格内 `Home` / `End` 及 `Shift` 组合此前只移动一个字符（反例 9）。改由 `table_cell_keys.rs` 按逻辑行处理，输入代理的尺寸与位置不变。
- **2026-12-30（`CAP-05-10`）**：打开云端页面后立刻点进单元格，焦点不再被随后到达的同步文档带回正文（反例 10）。
- **2026-12-31（`CAP-05-10`）**：在单元格里连续打字时同步文档恰好到达，后面的字可能插到前一个字之前（`oneXYZ` 变成 `oneYZX`）。输入框先报文字、后报光标，单元格在两者之间重建用的是旧光标；改为文字变化时一并算出光标（`table_cell_keys::caret_after_edit`）。
