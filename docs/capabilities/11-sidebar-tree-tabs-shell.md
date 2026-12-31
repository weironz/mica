# 11 — 应用外壳、多标签页、目录树与拖拽排序

> **适用范围**：桌面端、Web、移动端（抽屉适配见 `16`）。

## 核心不变量

1. **`folder` 是唯一容器，`page` 是叶子**：无论 UI 拖拽、右键菜单、API 还是本地 SQLite，`parent_view_id` 只能指向同工作区未删除的 `folder`，严禁 page 挂子节点或形成父子环；权威判定统一归属 `mica_core::tree_rules` 与数据库触发器（UI 预检只做交互提示）。
2. **单事务重排与排序步进**：树拖拽移动与同级排序通过 `reorder_views`（10 位补零步进 10）单事务提交，不产生乱序或重号。
3. **标签页与单标签历史隔离**：每个标签页维护独立前进/后退栈，点击侧栏页面默认在当前激活标签页内导航而非泛滥新开标签。

---

## 能力与交互规格

### 应用顶栏、应用菜单与多标签页
- **`CAP-11-01` 无边框 34px 统一顶栏（仅桌面端）、桌面应用图标与 M 应用菜单**：桌面端采用隐藏系统原生标题栏的无边框 34px 顶栏，左上角为 M 图标级联菜单（`文件`/`视图`/`历史`/`帮助` + 关于弹窗与[桌面端]检查更新）与左侧边栏折叠按钮，右上角（Windows 系统控制按钮左侧）对称放置右侧边栏（大纲/评论）折叠按钮 `toggle-right-panel-btn`，避开 Windows/macOS 系统窗口控制按钮区；**Web 端去除 34px 顶部标签页栏**（避免与浏览器自身标签栏形成嵌套），左侧边栏折叠按钮置于侧栏顶行（收起或窄屏时置于编辑器页头/主区左上角），右侧边栏开关置于编辑器页头右侧。Windows 可执行文件内嵌多尺寸（16–256px）整数资源 ID `1`（`RT_GROUP_ICON`）图标，保证任务栏、Alt+Tab、快捷方式与安装程序一致显示 Mica 标志。
- **`CAP-11-02` 浏览器式多标签页（桌面端）**：支持单标签上限 50 步前进/后退历史、标签最大宽 `200px` 弹性省略（`flex_shrink(1)` + `min_w(0)` + `overflow_hidden` + 末尾 `…` 与悬停 Tooltip 看全称，绝不溢出遮挡 `+` 按钮）、关闭 `×` 仅悬停或激活显示且单标签时隐藏、关闭后聚焦右邻、`+` 弹出带全屏透明背景蒙层的「新建页面 / 打开已有页面…」（点击菜单外任意位置或按 `Esc` 自动关闭）、重启持久恢复 `openTabs`、快捷键 `Mod+N`/`Mod+T`/`Mod+W`/`Mod+Tab`/`Mod+Shift+Tab`。
  - 页面移入回收站时，立即关闭显示该页的所有标签，并从其他标签的前进、后退历史移除该页。删除当前页后显示右邻标签，没有右邻则显示左邻。删掉最后一个打开的页面时卸载正文编辑器并显示起始页。
  - 从侧栏删除单页、批量删除、删除含已打开页面的文件夹，以及收到其他客户端的删除通知，均遵守同一规则。

### 侧边栏目录树与多选

- **`CAP-11-11` Windows 扩展视图。** 已启用的视图可以从工作区侧栏打开为独立标签或折叠面板。宿主管理按钮、键盘焦点、可访问名称和虚拟列表。标签与整数导航字段按账号、工作区保存，安装实例变化时重新初始化导航字段。缺失标签提供关闭入口。目录授权撤回后，正在显示的摘要会退出视图。单个视图超过组件或执行限额时，仅该视图显示错误。
- **`CAP-11-12` 正文文件夹概览页拟物文件夹卡片与 2D 弹簧网格拖拽**：双击侧栏文件夹或点击面包屑进入工作区/文件夹概览页（`overview-pane`），顶部面包屑根级展示当前工作区名称（与正文页头面包屑一致，仅在工作区名为空时回退「全部页面」）、支持点击上级路径快速返回、右侧提供「复制路径」按钮（`overview-copy-path-btn`，含空文件夹也可一键复制 `<工作区>/<文件夹>/...` 路径），且**末级为文件夹时支持单击原地内联重命名**（`overview-breadcrumb-current` → `overview-breadcrumb-rename-input`，Enter/失焦提交并同步侧栏与云端，Esc 取消，工作区根级不可编辑）；支持「卡片视图 / 列表视图」切换；卡片视图采用 1–4 列响应式竖版网格（`overview-card-grid`）：
  - **拟物文件夹卡片**：4 层纯 2D Canvas + 原生 UI 线程阻尼弹簧结构（顶部 40% 折耳背板渐变 → 最多 3 张堆叠纸片，后两张轻微偏转并绘制确定性骨架灰线、首张保持 0° 直接渲染首个子文档的真实标题与紧凑实景缩略内容 `folder-peek-thumb-body` → 半透明 S 形贝塞尔前盖 `0.78→0.97` 双段渐变与 `1.5px` 顶部白高光边 → 底部标题与 `{N} 项` 计数），无平台私有毛玻璃 Shader，桌面与 Web 视觉一致；支持悬停扇形探纸与前盖前倾（`open`）、按压微沉回弹（`dip`）、卡片悬停开口迎接（`mouth`）与入袋下沉回弹。
  - **竖版实景缩略图文档卡片**：在 L2（`mica_client::doc_preview`）基于 `MicaDoc::to_blocks()` 直接提取有界前 12 块 / 600 字预览摘要并按 `(origin, doc_id, updated_at_ms)` 内存缓存（`DocPreviewCache`，上限 256 项，避免整篇大文档解码与反复读库），由 L3 只读缩略渲染器（`doc_thumb_view.rs`）以可读小字号（正文 `9px` 兜底，标题/待办勾选框/引用与 GFM Callout/代码块/迷你边框表格/图片/公式/图表/白板/分割线全支持）渲染真实内容（`doc-thumb-body`）；空白页或尚未缓存的云端页平滑回退至极简骨架灰线，绝不阻塞主线程。
  - **2D 弹簧网格拖拽排序与拖入文件夹**：4px 拖拽阈值防误触；原位展示圆角浅灰占位槽（`overview-drag-slot`），其余卡片按 2D 置换偏移通过原生 `translate_x`/`translate_y` + `ease_spring` 平滑让座，命中计算带空槽滞回防抖动；拖拽文档卡收缩为白色小纸片浮标（`overview-drag-ghost-doc`），拖拽文件夹卡显示紧凑文件夹浮卡（`overview-drag-ghost-folder`）；悬停在文件夹卡片中部口袋松手移入该文件夹，悬停在其他卡片左右半区或文件夹边缘松手重排同级顺序，统一经 `can_move_into_folder` / `TreeDropPlanner` 与 `on_reorder_views` 单一权威路径提交（防自放与父子环），按 `Esc` 立即取消。
- **边界反例。** 日历中已经出现的笔记移出授权目录后，再次点击仍需重新查询并验证打开权限。云端工作区的设备缓存会显示缓存范围。切换工作区和关闭面板都会终止旧挂载的回调。[视图 ABI](../../contracts/plugins/v1/runtime.md)
- **`CAP-11-03` 可调宽侧边栏与定位创建**：默认宽 `280px`、支持 `220..480px` 拖拽并持久化；行高 `30px`、层级缩进 `depth * 16px`、固定展开箭头列、Emoji/类型图标、悬停操作条；支持定位创建（选中文件夹时创建在其内部末尾并自动展开、选中/激活页面时作为同级直接插入该页面下一行、点击树下方空白区进入根目录定位后在工作区根目录末尾创建，新建页与新建文件夹统一遵循此规则；点击具体文件夹行内 `+`/`folder+` 或右键「新建子页/子文件夹」时创建在该文件夹内，若当前定位页直属于该文件夹则直接插在该页下一行，否则追加到该文件夹末尾）与重命名（含 `F2`）；**新建空白页面后光标直接聚焦至新页面标题输入框（`page-title-input`）以便直接键入标题，新建文件夹后侧栏目录行立即进入内联重命名编辑态并自动滚动到可视区（Enter/失焦提交、Esc 取消）**。
- **`CAP-11-15` 新建页面、文件夹总有回应**：侧栏「页面」一栏折叠时，点「新建页面 / 新建文件夹」会先展开它；超过约半秒没完成时显示「正在新建…」直到有结果；没建成时在窗口底部提示原因（没有编辑权限、连不上服务器、加密工作区未解锁）。
- **`CAP-11-04` 完整上下文右键菜单**：
  - 单页：新标签打开、复制路径、重命名、设置图标、创建副本（云端工作区走 `POST /api/workspaces/{ws}/views/{view}/clone` 由服务端持久化后再刷新目录树并自动打开副本，绝不仅写本地缓存导致下次同步消失）、移动/复制到工作区、删除。
  - 文件夹：新建子页/子文件夹、复制路径（空文件夹亦可用）、重命名、设置图标、创建副本、展开/收起子项、Mica 备份、导出 Markdown、导入文件/文件夹、移动/复制到工作区、删除。
  - 多选：批量移动/复制到工作区、批量删除确认。
  - **菜单出现在点击处，并完整留在窗口内**：侧栏、总览页卡片 / 列表行、图片和工作区行的菜单都按实际高度定位；下方放不下就向上移，比窗口还高时在菜单内滚动，最后一项（通常是「删除」）始终点得到。
- **`CAP-11-05` 30 / 40 / 30（文件夹）与 50 / 50（页面）弹簧开槽拖拽排序、悬停扫光展开与边缘自动滚动**：落点区按目标行类型区分（`tree_dnd::TreeDropPlanner::drop_zone_for_row`）：文件夹行按高度 `30%`（之前 `Before`）/ `40%`（放入 `Into`）/ `30%`（之后 `After`）划分；叶子页面行不支持 `Into`，直接按 `50%`（之前 `Before`）/ `50%`（之后 `After`）对半划分，消除中部 `40%` 阻断死区（非法拖入如自放或父子环在行边界 `0px` 内保留警告反馈，不在首端探出会被裁剪成半圆弯钩的跨界圆环）；合法排序拖拽时，被拖行（含已展开文件夹的可见子树）隐去，其余兄弟行通过 NSH 原生 UI 线程阻尼弹簧（`translate_y` + `ease_spring`）平滑让位，空槽处由弹簧跟随的圆角浅灰占位槽（`sidebar-drag-slot`）标示落点与缩进层级，命中计算采用带空槽滞回的视觉坐标避免移位抖动；拖入或移至文件夹内部时，目标文件夹及其可见子树外包圆角浅底接收容器（`sidebar-drag-receiving-zone`），悬停在折叠文件夹上 450ms 时扫过进度光带（`sidebar-drag-dwell-wash`）并自动展开；在 `after` 区域横向左拖可按祖先层级弹出（`reparent_level_for`）；支持底部空白区根拖放与高阴影圆角单卡/多选堆叠浮卡；拖拽光标靠近或越过目录树视口上下边缘（`44px` 触发带）时以 60fps 平滑渐进自动滚动列表并实时刷新落点，松手 / `Esc` / 移出侧栏立即停止计时器并卸载浮层。
- **`CAP-11-06` 目录树多选**：`Shift+Click` 同父范围连选、`Mod+Click` 独立切换、`Esc` 清空、折叠父节点自动裁剪不可见选中项；批量拖拽/删除前自动执行 `independent_selection` 去重子孙节点。

### 收藏、Emoji 图标与子树回收站
- **`CAP-11-07` 收藏区**：按收藏先后顺序持久化，独立限高滚动，显示页面自身 Emoji/文档图标，支持右键取消收藏。
- **`CAP-11-08` Emoji 图标选择器**：支持中英双语搜索（Enter 选首项）、7 分类网格与移除图标，目录树、收藏区、回收站统一渲染。
- **`CAP-11-09` 子树聚合回收站**：删文件夹时聚合为子树根条目（展示原路径、所含子文件夹/子页数、删除时间），支持一键恢复整棵子树、确认永久删除与清空回收站；入口统一收口于设置页（不冗余占用主侧栏底部常态高度，按用户偏好控制显隐）。
- **`CAP-11-10` 侧边栏左下角可用更新提示按钮（仅桌面端）**：仅在桌面端启动检查或手动检查发现可用新版本（或更新下载/校验进行中）时，在左侧边栏底部页脚设置按钮左侧显式显示圆形上箭头更新按钮（`sidebar-update-btn`，悬浮提示具体目标版本号，忙碌时切换为刷新图标；无新版本及 Web 端默认隐藏，避免常驻噪点），点击直达更新弹窗安装。
- **`CAP-11-13` 分屏、独立窗口与新建页面不丢内容**：
  - 分屏与独立窗口里的编辑（勾选待办、源码、富文本）只把「改动前后的差异」合并进页面的最新版本，绝不整篇覆盖：别人同时写的内容保留；两边改了同一段文字时，两份都留下。
  - 同一页也开在主栏时，差异直接并入主栏的实时文档，主栏保持同步。
  - 加密工作区的页面同样能保存，内容在本机合并并加密后才发出。
  - 没能保存到云端时明确提示，该页下次编辑时一并重试。
  - 分屏与独立窗口的富文本编辑和主编辑器用同一张按键表：移动、选择、删除、缩进、格式、撤销 / 重做、复制 / 剪切都能用键盘完成；按键只作用于有焦点的那一栏。
  - 页面列表加载期间新建（或改动）的页面留在侧栏并保持打开，随后重新拉取列表。
- **`CAP-11-14` 表格、看板、画廊与页内数据库块显示页面的真实属性**：
  - 点开单元格即可直接输入，`Enter` 保存，`Esc` 放弃修改。
  - 云端工作区里没在这台设备打开过的页面，同样显示它在服务器上的状态、日期、标签和自定义属性；关联列里的目标页面也一样。
  - 修改属性立即显示，保存结束后再与服务器核对；保存失败时提示并显示服务器上的值。
  - 有未同步编辑、正在编辑或读取之后又改过的页面，以本机内容为准。读来的内容只用于显示，不写进本机页面库。
  - 正在输入的单元格不会因为内容到达而重绘丢焦点。
  - 边界：加密工作区的内容服务器读不到，只显示这台设备打开过的页面；离线时显示本机已有内容。

---

## 历史踩坑与反例

- **反例 1（page 当成容器或产生环）**：仅靠前端 UI 阻止还不够，必须在本地存储与服务端写锁内由 `mica_core::tree_rules` 最终兜底。
- **反例 2（多选同时选了父文件夹和子页面导致重复操作）**：未先做 `independent_selection` 去重，批量移动或删除时二次操作已移除的子节点报错。
- **反例 3（Windows 桌面端任务栏显示默认空白窗口图标）**：`nsh-platform-windows` 在注册 `WNDCLASSEXW` 时按整数资源 ID `1`（`MAKEINTRESOURCEW(1)`）查找可执行文件图标；若未嵌入 PE 图标资源或用了字符串资源名，任务栏与 Alt+Tab 会回退为 Windows 默认应用图标。
- **反例 4（拖拽插入定位线左端探出列表行单元格被裁成“弯钩”）**：`drop_indicator` 左端绘制 `8×8` 空心圆环并以 `top(-4.0)` / `bottom(-4.0)` 跨越 `virtual_list` 行边界时，列表行裁剪会把圆环上半部分或下半部分切掉，只留半截弧线看起来像线条起点多了个弯钩。必须将定位线收进 `0px` 行边界内渲染干净的 `2px` 圆角水平线。
- **反例 5（拿本机副本整篇覆盖云端页面）**：分屏里勾一个待办曾把整篇副本以 `replace_all` 提交，别人刚写的内容随之消失；副本还没加载出来时打一个字，整页被清空。编辑只能表达为「改动前 → 改动后」的差异，并带着页面版本号提交，版本过期就重新合并。
- **反例 6（用过期的列表覆盖界面）**：列表请求发出后才新建的页面不在响应里，直接应用会让它从侧栏消失并跳走。应用列表前要确认请求期间没有本地改动。
- **反例 7（表格只读本机缓存）**：没打开过的页面整行显示「—」，已有属性看不见，改完也不显示，状态与标签筛选还会漏掉这些页面。列表类视图要显示服务器上的内容，不能把「本机没有」当成「没有」。
- **反例 8（用估算高度摆菜单）**：菜单加了几项，写死的估算高度没跟着改，靠下的卡片右键后看不到「删除」。位置要用实际量到的尺寸算。
- **反例 9（重建了菜单锚定的按钮）**：工作区列表渲染时读了「哪个菜单打开着」，一点「⋯」整个列表就重建，菜单找不到按钮，落到窗口左上角，看不出「删除」针对哪个工作区。
- **反例 10（在输入框上用 `on_key_down` 接编辑键）**：输入框自己会用到的键（方向键、`Home` / `End`、`Delete`、`Esc`、`Ctrl+B` 等）不会通过 `on_key_down` 上报，代码看着齐全，按下去却没反应。要用 `on_key_with` 在有焦点时绑定；`Esc` 可用 `on_key_press`。

- **反例 11（失败只写进设置页的状态行）**：`cloud_status` 只在设置的账号页显示，编辑器自己的提示又只在打开页面时可见，用户看到的就是按钮没反应。用户主动发起的操作没做成，要用窗口级的 `ToastHost` 提示。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-11-01` / `02` 无边框顶栏、桌面图标、应用菜单与多标签 | P0 | 桌面/Web | ✅ | `app_flows::flutter_parity_app_menu_world_switcher_graph_version_diff_and_width_grips` + `windows_app_icon` |
| `CAP-11-03` / `04` 侧边栏几何、右键菜单、云端克隆与定位创建 | P0 | 全端 | ✅ | `tree_dnd::tests::placement_*` / `ordered_siblings_placing_after_*` + `storage::tests::views_enforce_folder_parent_and_purge` + `mica_client::net::tests::clone_view_posts_to_clone_endpoint_and_parses_report` + `app_flows::regression_sidebar_located_creation_placement` + `app_flows::regression_new_page_focuses_title_and_new_folder_starts_inline_rename` + `app_flows::short_windows` + `e2e/short_window_menus.mjs` |
| `CAP-11-05` / `06` 30/40/30（文件夹）与 50/50（页面）弹簧开槽拖拽排序与树多选 | P0 | 桌面/Web | ✅ | `tree_dnd::tests`（15 项全绿） + `sidebar_drag_fx::tests`（9 项全绿） + `sidebar::tests::tree_row_bg_preserves_blue_selection_tint_on_hover` + `cloud_sync::tests` + `app_flows::regression_sidebar_drag_slot_receiving_zone_and_dwell_expand` + `app_flows::regression_sidebar_multi_select_preserves_blue_bg_on_hover` + `app_flows::regression_untitled_placeholder_folder_rename_and_batch_delete` + `storage::tests::reorder_views_renumbers_reparents_and_enforces_tree_rules` |
| `CAP-11-07` / `08` 收藏区与 Emoji 选择器 | P1 | 全端 | ✅ | `emoji_picker::tests` |
| `CAP-11-09` 子树聚合回收站 | P1 | 全端 | ✅ | `settings_view::tests::trash_root_entries_collapse_subtrees_and_resolve_live_path` + `storage::tests::trash_restore_promote_purge_and_build_trash_entries` |
| `CAP-11-10` 左下角可用更新按钮（#193） | P1 | 桌面端 | ✅ | `app_flows::regression_sidebar_update_button_shows_when_update_available_and_triggers_action` |
| `CAP-11-11` 扩展标签、侧栏与导航恢复 | P1 | Windows | ✅ | `calendar_guest_mounts_queries_opens_and_restores_navigation`、`extension_view_button_accepts_keyboard_focus_and_enter` 和 `installed_calendar_lists_scoped_real_pages_and_paginates_with_host_cursor` |
| `CAP-11-12` 概览页拟物文件夹卡片、实景缩略图与 2D 弹簧网格拖拽 | P1 | 桌面/Web | ✅ | `mica_client::doc_preview::tests`（4 项全绿） + `doc_thumb_view::tests` + `folder_card_grid::tests`（7 项全绿） + `app_flows::regression_folder_double_click_opens_overview_pane` + `app_flows::regression_overview_skeuomorphic_folder_card_drag_reorder_and_drop_into` + `app_flows::regression_overview_live_doc_thumbnails_and_folder_cover_peek` |
| `CAP-11-13` 分屏、独立窗口与新建页面不丢内容 | P0 | 全端 | ✅ | `mica_client::page_edit` 单测 + `restore_tests::typing_in_a_split_pane_adds_to_the_page_instead_of_replacing_it` / `a_page_created_while_the_first_list_loads_stays_open_and_listed` + `mcp_v2_pg_document_updates_check_the_version_and_keep_image_references` + `e2e/background_edits.mjs` + `e2e/e2ee_workspace.mjs` + `app_flows::input_keys` + `e2e/input_keys.mjs` |
| `CAP-11-15` 新建页面、文件夹的回应 | P1 | 全端 | ✅ | `app_flows::creating_while_the_pages_section_is_collapsed_opens_it` + `toast::tests::a_pending_toast_lasts_as_long_as_the_work` + `e2e/input_keys.mjs` |
| `CAP-11-14` 表格、看板、画廊与页内数据库块显示真实属性 | P0 | 全端 | ✅ | `page_copies::tests` + `restore_tests::a_database_table_shows_and_edits_properties_of_pages_never_opened_here` + `storage::tests::unsynced_edits_are_reported_until_the_server_confirms_them` + `e2e/background_edits.mjs` + `app_flows::input_keys` + `e2e/input_keys.mjs` |

---

## 演进记录

- **2026-12-12（移动端触屏与窄屏适配 `CAP-11-05` / `CAP-11-12`）**：① 触屏设备（`PointerType::Touch`/`Pen`）与 `<640px` 窄屏下，概览卡片右上角 `⋯` 按钮（`overview-card-menu-{i}`）常驻可见（无需 hover）；② 概览卡片网格与侧边栏目录树接入 NSH 原生 `.on_long_press` + `TouchClaim::on_move().block_native(true)` + `ElementRef::measure()`，移动端长按提卡后平滑跟手拖拽重排或拖入文件夹，普通滑动不触发拖拽、完全保留原生滚动；③ 修复 `hit_test_grid` 单列（`columns == 1`）移动端纵向布局插前/插后判定（按上下半区 `ly < card_h * 0.5` 而非左右半区）。补充无头移动端回归测试 `regression_mobile_compact_breadcrumb_back_card_menu_and_long_press_touch_drag`。
- **2026-12-12（概览页卡片右上角菜单、多列列表属性与多维度排序无损手动顺序 `CAP-11-05` / `CAP-11-12`）**：
  - L1/L2：`crates/mica-core/src/view_dates.rs` 新增 `LocalStore::list_dated_views` 使 `VaultStore::list_views` 返回 SQLite 真实 `created_at`/`updated_at` 时间戳；`crates/mica-client/src/tree.rs` 新增 `TreeSortMode`（`Manual` / `Title` / `Created` / `Updated` / `Visited` / `Kind`）与 `TreeSortOrder`，`PageTreeModel::visible_rows()` 与 `all_live_rows_sorted()` 以纯视图层投影排序（缺失日期/未访问项始终排在有时间戳项之后，并以持久化手动 `position` 作为确定性 tie-breaker），`all_live_rows()` 永远维持持久化手动 `position` 顺序；`VaultStore` 持久化 `treeSortOrder` 与最多 1,000 条 `viewLastVisitedMs` 访问记录。
  - L3：新增 `overview_controls.rs` 提供 Quiet.md 风格排序弹窗（`sidebar-sort-btn` / `overview-sort-btn` -> `sort-menu-popover`）、卡片右上角悬浮 `⋯` 按钮（`overview-card-menu-{i}`）与右键悬浮操作菜单（`overview-item-menu`，复用 `SidebarCallbacks` 覆盖新标签页打开、新建子页/子文件夹、创建副本、重命名、设置图标、导出、跨工作区移动/复制与删除）及多列列表视图（`overview-list-header`：`标题` / `修改时间` / `创建时间` / `最近访问` / `⋯`，窄宽自动隐藏次要列，表头可点击切换排序方向）；非手动排序模式下禁用同级拖拽改序（保留拖入文件夹且基于 `all_live_rows()` 追加），切回「手动排序」100% 恢复原有持久化顺序不丢不乱。
  - 回归验证：新增 L2 单测 `multi_dimension_sorting_preserves_lossless_manual_order`、`sort_order_encode_decode_round_trip`、`sort_order_and_last_visited_persist_without_touching_manual_positions`，L3 单测 `format_overview_datetime_handles_epoch_today_yesterday_same_year_and_older`，以及无头 E2E `regression_overview_card_menu_and_multi_column_list_view`、`regression_multi_dimension_sort_preserves_lossless_manual_order`。
- **2026-12-12（三期文档实景缩略图卡片 + 文件夹首张纸真实内容预览 `CAP-11-12`）**：在 L2 新增 `crates/mica-client/src/doc_preview.rs` 与 `VaultStore::load_doc_preview`（直读 CRDT `MicaDoc::to_blocks()` 提取最多 12 块 / 600 字有界摘要，支持标题/段落/列表/待办/引用与 GFM Callout/代码块/最多 3×4 边框表格/图片/公式/Mermaid/白板/分割线，并配 `(origin, doc_id, updated_at_ms)` 有界缓存 `DocPreviewCache`）；在 L3 新增 `doc_thumb_view.rs` 轻量只读缩略渲染器（文档卡 `9px` 兜底、文件夹首张纸 `8.2px` 紧凑排版），接入 `folder_card_grid.rs` 的竖版文档卡（`doc-thumb-body`）与拟物文件夹首张纸（`folder-peek-thumb-body`），空白页与未缓存云端页自动回退至确定性骨架灰线；补充 4 项 L2 单元测试、1 项 L3 排版单测与无头端到端回归测试 `regression_overview_live_doc_thumbnails_and_folder_cover_peek`。
- **2026-12-11（二期正文拟物文件夹卡片 + 2D 弹簧网格拖拽 `CAP-11-12`）**：新增独立模块 `folder_card_grid.rs` 并接入 `folder_overview.rs` / `workspace_views.rs` / `lib.rs`；文件夹卡片以 NSH 0.9.0 原生 UI 线程 `AnimatedValue` + `Spring` 驱动 Canvas 折耳背板、3 张堆叠旋转纸片（首张 0° 展示首个子项真实图标/标题）、半透明 S 形贝塞尔前盖（`0.78→0.97` 渐变 + `1.5px` 高光边）及悬停/按压/张口/入袋回弹动效；支持卡片网格内 2D 弹簧让座重排、白色小纸片浮标、圆角灰占位槽、空槽滞回命中与拖入文件夹统一走 `on_reorder_views` 落库，补充 6 项单元测试与无头回归测试 `regression_overview_skeuomorphic_folder_card_drag_reorder_and_drop_into`。
- **2026-12-11（NSH v0.9.0 升级 + 一期侧边栏弹簧开槽拖拽 `CAP-11-05`）**：将 `clients/mica_rust` 全套 NSH 依赖升级锁定至 `v0.9.0`（`24aaed6c`，迁移 `virtual_list → list`、`set_clipboard / clipboard_string → set_clipboard_text / clipboard_text` 并显式启用 Windows/Linux `webp` feature）；新增独立模块 `sidebar_drag_fx.rs`，利用 NSH 0.9.0 原生 UI 线程阻尼弹簧过渡（`ease_spring`）与 `BorderCurve::Continuous` 实现侧边栏拖拽整行让位开槽、圆角浅灰占位槽（`sidebar-drag-slot`）、目标文件夹子树接收区（`sidebar-drag-receiving-zone`）、折叠文件夹 450ms 悬停扫光自动展开（`sidebar-drag-dwell-wash`，RAII 计时器清理）、视觉坐标带空槽滞回命中（防移位抖动）及高阴影圆角浮卡，补充 7 项单元测试与无头回归测试 `regression_sidebar_drag_slot_receiving_zone_and_dwell_expand`。
- **2026-12-11（Web 去顶栏 + 新建标签页弹层自动关闭）**：为 `+` 新建标签页菜单补齐全屏透明 backdrop（`new-tab-menu-backdrop`）及顶栏菜单互斥关闭，修复点击外部不自动收起；Web 端移除 34px 顶部标签页栏（消除与浏览器标签页嵌套感），将侧栏折叠/展开收口至侧栏工作区顶行与页面头部左上角，右侧栏开关收口至 Web 编辑器页头右侧。
- **2026-12-10（`CAP-11-01`）**：将右侧边栏折叠按钮 `toggle-right-panel-btn` 从编辑器页头迁至 34px 统一顶栏右侧（Windows `— □ ×` 左侧，与左侧 `toggle-sidebar-btn` 对称），编辑器页头右侧收口为当前页专属操作（同步状态、共享、复制链接、收藏、更多）并将宽屏单行合排阈值下调至 `1160px`。
- **2026-12-07**（#204，`CAP-11-04`）：修复云端工作区右键「创建副本」仅写入本地 SQLite 缓存而未请求服务端导致副本在下次同步/刷新后消失的问题——在 `mica-client` 新增 `CloudConnector::clone_view` 调用 `POST /api/workspaces/{ws}/views/{view}/clone`，桌面/Web 壳通过 `CloudSessionHandles::clone_cloud_view`（含 `ViewOpGuard` 与代际归属校验）落库服务端、同步刷新目录树并定位打开新副本，补充协议与解析单元测试 `clone_view_posts_to_clone_endpoint_and_parses_report`。
- **2026-12-10**（`CAP-11-02`）：修复长页面名称溢出顶部标签页并盖住 `+` 按钮的问题——为标签容器、标签按钮与标题文本补齐 `flex_shrink(1.0)` + `min_w(0)` + `overflow_hidden()`（因 `nsh` 默认 `flex_shrink = 0`）并挂载 `with_shrinkable_tooltip` 悬停查看完整标题，新增无头几何回归测试 `regression_long_title_tab_truncates_copy_path_dual_mode_and_breadcrumb_rename`。
- **2026-12-04** 加入 Windows 扩展标签、侧栏和七列笔记日历示例。页签持久化仅保留贡献身份和导航字段，页面摘要每次打开时重新查询。[示例源码](../../examples/plugins/calendar/src/lib.rs)

- **2026-11-23**：沉淀应用外壳、多标签页、目录树 30/40/30 拖拽、多选与子树回收站规格。
- **2026-11-25**：补齐 `clients/mica_rust` Windows PE 整数 ID `1` 图标资源嵌入（`build.rs` + `assets/app_icon.ico` + `mica.iss` `SetupIconFile`）及真机 Win32 `LoadIconW`/`LoadImageW` 回归测试。
- **2026-11-26**：补齐侧边栏目录树拖拽排序时的边缘自动滚动（`virtual_list` 挂载 `ElementRef` + `on_scroll`/`on_layout` 实时几何测量 + 16ms 渐进滚屏循环 + 滚屏期间落点指示线同步刷新与 RAII 取消守卫），解决长列表拖到视口外无法自动跟滚的问题。
- **2026-11-27**：修复云端删除复活与标题中间输入丢字——① `on_batch_trash` 改为单次原子 `POST /views/batch-trash`，`on_purge_all_trash` 接入 `DELETE /trash`；② `CloudSessionHandles` 引入 `views_refresh_gen` 代际丢弃与 RAII `PendingViewOps` 在途变更屏障，确保连续/批量删除期间收到的中间态 `views_changed` 延后到全部变更落库后再单次刷新，杜绝已删项复活；③ 页面标题输入改为 400ms 防抖 + 失焦/回车立即提交，并在聚焦或待提交期间屏蔽远端 `views_changed` 覆盖 `active_title`。
- **2026-11-27**：修复侧边栏多选行鼠标悬停时浅蓝色选中背景消失——移除主行上无条件覆写背景色的 `.hover(surface_hover)`，改为由 `tree_row_bg` 统一基于 `is_multi_selected` / `is_active` / `is_menu_open` / `row_hovered` 和当前深浅色调色板计算背景色，多选行悬停时保留并略微加深浅蓝色选中态。
- **2026-11-27**：恢复侧边栏新建页面/新建文件夹的定位放置逻辑（对齐 `v0.14.11` 契约）——在 `tree_dnd` 中抽出纯函数 `resolve_located_row` / `placement_for_located` / `placement_in_folder` / `ordered_siblings_placing_after` / `next_sibling_position`，在侧边栏接入 `focused_nav_id`（支持页面与文件夹行高亮定位）与 `root_focused`（点击树下方空白区取消行定位并指向根目录），本地与云端创建（含 `ViewOpGuard` 防 WS 跳动）统一支持：定位文件夹→建于文件夹内、定位页面→插在同级下一行、定位根目录→建于根目录末尾、文件夹行内 `+`/`folder+` 若当前页直属该文件夹则插在该页下一行。
- **2026-11-28**：彻底修复瞬间作用域（`when(...)` 弹窗/右键菜单/浮层）关闭取消云端视图变更任务的根因——`CloudSessionHandles` 持有长生命周期 `app_owner` 并新增 `spawn_on_app`，使文件夹重命名 `PATCH /views/{id}`、单个删除 `DELETE /views/{id}` 与 Shift 多选批量删除 `POST /views/batch-trash` 在弹窗或右键菜单关闭后不再被取消，杜绝后续新建文件夹/页面触发 `views_changed` 时还原文件夹名称或复活已删除页面/文件夹；`on_rename_view` 同步接入 `pending_title_renames` 防并发回声覆盖，`on_batch_trash` 对所选 `view_ids` 幂等去重并清理失效的 `focused_nav_id`。
- **2026-11-28（拖拽定位线弯钩修复 `c98b3449`）**：移除 `drop_indicator` 左端跨界 `8×8` 空心圆环并将 `DropMode::Before`/`After` 对齐至 `0px` 行边界内，消除 `virtual_list` 单元格裁剪造成的“线条开头弯钩”视觉缺陷（`CAP-11-05`）。
- **2026-11-28（左下角可用更新按钮 #193）**：在桌面端（`allow_local`）左下角侧栏页脚增加条件式圆形上箭头更新按钮 `sidebar-update-btn`（`SidebarUpdateState`），仅在发现可用更新或更新任务进行中显示，悬浮显示目标版本号，无更新及 Web 端保持隐藏（`CAP-11-10`）。
- **2026-11-28（新建页面聚焦标题 / 新建文件夹内联改名 #194）**：新建空白页面后通过 `FocusTitleSignal` 直接聚焦 `page-title-input`（同时覆盖桌面/Web 与云端/本地路径，切页面后直接键入标题即可）；新建文件夹后通过 `SidebarInlineRenameSignal` 将目录树该行直接切入内联编辑框 `sidebar-inline-rename-input` 并滚动定位，支持 Enter/失焦保存与 `Esc` 取消（`CAP-11-03`）；同步修复 `share-url-text` 截断选区问题。
- **2026-12-13（同窗口双栏分屏 Split View）**：新增 `split_view.rs`，支持从侧边栏右键菜单、总览卡片/列表 `⋯` 菜单「在右侧打开」、页头分屏按钮或 `Ctrl+\`（macOS `⌘+\`）在同窗口右侧打开对照/快速编辑分屏；支持拖拽垂直分割线调整比例（`0.25..=0.75`，持久化至 `splitViewRatio`，双击或点击 `1:1` 恢复均分）、左右主副栏一键交换、快速 Markdown 编辑实时落盘（含 E2EE 密文落盘）及同文档双向实时同步；窄屏自动收起保持移动布局整洁。
- **2026-12-13（Split View 二期：右栏多标签组、交互式 Todo 勾选、顶部标签拖拽与右键分屏）**：① 右分屏升级为独立多标签组（`split-pane-tab-strip`），支持在右栏同时打开并切换多篇文档、逐个关闭标签并在最后一个标签关闭后自动收起分屏；② 右栏预览模式下支持直接点击勾选/取消 Todo 复选框（`split-todo-toggle-*`），实时落盘并双向同步左栏编辑器；③ 顶部标签页新增右键菜单（`在右侧分屏打开` / `移至右侧分屏` / `关闭标签页`）与拖拽分屏手势（拖动距离 ≥ 12px 唤出右半屏半透明投放区 `split-tab-drop-zone`，松手即在右分屏打开对应标签）。
- **2026-12-13（页面模板库 + Split View 三期完整富文本块编辑 + 原生多窗口）**：① 新增 `templates.rs`（内置会议纪要 / 工作周报 / 读书笔记 / 技术方案 RFC 4 套高频模板 + 自定义模板持久化至 `userPageTemplatesV1`），在侧栏页头、文件夹右键、页面/卡片 `⋯` 菜单提供「页面模板库」「从模板新建子页面…」「存为模板」闭环；② 新增作用域隔离的次级富文本块编辑器 `secondary_editor.rs`（`virtual_list` + 独立 `When::Focused` IME 代理 + 紧凑格式栏），将 Split View 升级至三期（支持 `富文本` / `源码` / `预览` 三态无缝切换与双向实时同步）；③ 新增 `popout_windows.rs`，基于 NSH 0.9.0 声明式多窗口 `desktop::window()` 在桌面端支持从卡片/侧栏/顶部标签/分屏一键「在新窗口中打开」独立编辑窗口（共享引擎与实时同步，Web 端回退为新浏览器标签页 `#doc=<uuid>`）。
- **2026-12-13（文件夹结构化数据库视图：表格 / 看板 / 画廊）**：新增 `database_view.rs` 接入文件夹总览（在卡片/列表旁新增 `表格` / `看板` / `画廊` 三视图），直接基于页面 YAML Front-Matter（`status` / `priority` / `date` / `tags` 及自动发现的自定义属性列）与正文 `#tag` 投影记录，支持多维筛选、排序、表格内一键切换状态/优先级、看板跨列流转与列内预填状态新建记录，写回通过 L1 `mica_md::properties::upsert_property` 严格保持 Markdown round-trip 不变量。
- **2026-12-13（数据库视图二期精修、YAML 导出修复与真实浏览器 E2E `[13]`）**：① 看板视图新增跨列拖拽换状态（目标列高亮投放提示 + 悬浮幽灵胶囊 + 松手写回 YAML `status`，保留 `←`/`→` 快捷按钮）；② 表格视图支持单击日期 / 标签 / 自定义属性单元格行内就地编辑（`db-inline-cell-input`，回车/失焦写回，中英文逗号/顿号/空格自动分词去重）；③ 按文件夹持久化默认总览形态（`folderOverviewModesV1`，卡片/列表/表格/看板/画廊按文件夹记忆）；④ 借助真实浏览器 E2E 修复 `EditorSession::export_markdown()` 未带出根块 YAML Front-Matter 导致云端 `/ws/` 同步清除 `docs_store` 标签的缺陷，并同步补齐 `e2e/new_capabilities.mjs`（`[13]`）实跑全绿。
- **2026-12-13（自定义关系属性 Relation/Rollup、页内嵌入式 ` ```mica-db ` 数据库块与 18 场景全栈 Chromium E2E）**：① 新增 [embedded_db.rs](../../clients/mica_rust/src/embedded_db.rs) 统一 Relation/Rollup 引擎，支持解析 YAML `related`/`关联`、正文 `[[WikiLink]]`（含 CommonMark 转义形式）与 `mica://page/<uuid>`，自动聚合关联计数、完成率（`done_percent`）与数值字段求和（`sum:<字段>`）；② 在 `atomic_blocks.rs` 单点注册 `"database"` 渲染器（通过规范化 ` ```mica-db ` JSON 围栏块保持 CommonMark round-trip 不变量）并在 `/` 斜杠菜单新增 `slash-database`（23 项），支持页内直接切换 `表格`/`看板`/`画廊`、作用域与汇总指标、点击关系芯片直达目标页与行内切换状态，且实时响应当前页编辑；③ 文件夹 `database_view.rs` 表格视图同步接入「关联 / 汇总」列；④ 新增 `e2e/collab_share_and_ux.mjs`（场景 `[14]`–`[18]`）并在真实 Postgres + RustFS + Nginx + WASM 全栈上 18/18 实跑全绿（覆盖文件夹公开分享 `/s/{token}`、双用户 `@mention` 未读通知与动态流、阅读模式与标题/正文对称拆分合并、内嵌 `mica-db` 与 Relation/Rollup、真流式 AI 及断网重连服务端收敛）。
- **2026-12-14（#209 空文件夹复制路径与总览根级工作区名 + #211 侧边栏单/多选拖拽落点精准对齐）**：① `folder_overview::breadcrumb` 与 `format_view_path` 统一以当前工作区名作为根级面包屑与 `/` 路径前缀，侧边栏右键菜单（`ctx-copy-path`）、总览卡片/列表菜单（`ov-ctx-copy-path`）及总览面包屑右侧（`overview-copy-path-btn`）全量支持复制文件夹/空文件夹/页面路径；② 修复侧边栏拖拽 5 处几何偏差：命中行高恒用固定 `TREE_ROW_PITCH`（杜绝陈旧 `tree_content_h / visible.len()` 失真与 `estimated_item_size` 偏差）、改为测量非滚动视口容器 `tree_container_ref` 并在按下时同步刷新、折叠或切工作区时夹紧 `tree_scroll_y`、对叶子页面采用 50/50 `Before/After` 分区消除中部 40% `Into` 阻断死区、已展开文件夹底边重定向到首子项 `Before` 且 `DropMode::After` 开槽跳过目标完整子树与 `commit_tree_drop` 100% 对齐、`start_active_drag` 同步初始化 `drag_fx` 并移除重复根占位槽；新增单测与无头回归 `regression_issue_209_empty_folder_copy_path_and_workspace_root_crumb`、`regression_issue_211_single_and_multi_select_sidebar_drag_matches_drop_position`。
- **2026-12-19（NSH v0.10.1 桌面交互升级：鼠标中键/侧键导航 + 原生标签拖拽分屏 + 虚拟列表切换键隔离，`CAP-11-02`）**：① 接入 `Interactive::on_aux_click`：鼠标中键点击顶部标签直接关闭（多标签时）、中键点击侧边栏目录树或收藏页直接在新标签打开、鼠标后退/前进侧键（`AuxClickButton::Back`/`Forward`）触发当前标签页历史后退与前进；② 顶部标签拖拽分屏从手工 `ResponderEvent` 坐标追踪迁移至 NSH v0.10.1 原生 `drag_value(DragValue::new(TabDragPayload))` / `drag_preview` + 工作区容器 `can_drop` / `on_drag_enter` / `on_drag_over` / `on_drag_leave` / `on_drop`（带悬浮预览卡与 `Esc` 取消）；③ 为 `MicaDocumentBridge` 增加仅在 `replace_session` 递增的 `doc_epoch_signal` / `session_block_keys`（`"{epoch}:{id}"`），确保在 NSH v0.10.1 严格单元格复用下切换文档时 `list()` 单元格 100% 重绘且页内输入绝不重建无关兄弟块；④ 同步修复 `mica-editor` 行内规则 `_italic_` 的 CommonMark §6.2 词内下划线保护（`foo_bar_baz` 不误触发斜体）。
- **2026-12-23（分屏编辑不再覆盖他人改动，新建页面不再消失，`CAP-11-13`）**：新增 `mica_client::page_edit`（三方合并）与 `cloud_sync/page_edits.rs`（按页串行发送），`POST …/documents/{doc}/updates` 接受可选的 `expected_seq`，过期返回 409 后客户端重新合并。0.15.20 之前的服务器会忽略该字段，仍只收到差异。
- **2026-12-23（数据库视图显示未打开页面的属性，`CAP-11-14`）**：新增 `cloud_sync/page_copies.rs`，打开视图时用 `POST …/documents/batch-read` 分批读取所列页面（每批 200 页，30 秒内不重复读），一次只发一个请求。
- **2026-12-24（新建按钮没反应，#216，`CAP-11-15`）**：折叠「页面」一栏时新建的文件夹看不见，失败和等待都没有提示。改为自动展开并在窗口底部提示。
- **2026-12-23（矮窗口与菜单定位，`CAP-11-04`）**：侧栏、总览页和图片菜单统一改用 `floating_menu.rs`（按指针锚定、量实际尺寸、过高时滚动）；工作区「⋯」菜单重新贴着所点的行；工作区切换菜单在矮窗口里只压缩列表，「新建 / 导入工作区」始终可见。
- **2026-12-23（分屏编辑器按键、单元格 `Esc`，`CAP-11-13` / `CAP-11-14`）**：分屏与独立窗口的富文本编辑除回车和退格外几乎不响应键盘；改为与主编辑器共用 `editor_keys::EDITOR_KEYS`。表格单元格按 `Esc` 会把没确认的内容存下来，现在放弃修改，并且点开就有焦点。模板库可用 `Esc` 关闭。
- **2026-12-29（#225，`CAP-11-03`）**：切换工作区后侧栏全部折叠，看不到当前打开的页面在哪。改为展开它所在的各级文件夹，其余仍折叠；首次启动仍默认折叠。
- **2026-12-31（别处新建的页面有时不出现）**：侧栏读完列表后，实时连接才建立，这之间（以及断线期间）别处的改动没人通知，要等下一次改动才刷新。现在每次连上都补读一次列表（回归：`e2e/background_edits.mjs` 第 4 项）。
