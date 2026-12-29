# 16 — 设置中心、快捷键体系、主题外观与移动端体验

> **适用范围**：桌面端、Web、移动端（iOS / Android，阅读优先 + 完整编辑）。

## 核心不变量

1. **快捷键三处同步**：任何快捷键新增或调整，必须同步更新应用/编辑器按键处理、设置页「快捷键」面板和权威清单 [`docs/features/shortcuts.md`](../features/shortcuts.md)。
2. **外观偏好即改即生效并跨重启持久化**：语言、浅/深色主题、界面缩放、页面宽度、正文字号、字体族、格式栏与页面标题显隐，修改后实时刷新全界面并持久化保存。
3. **三端能力连续性**：桌面端与 Web 端保持同等核心地位；移动端以极致阅读体验优先，同时保留全功能编辑、白板查看、搜索与离线访问能力。

---

## 能力与交互规格

### 设置中心与主题外观
- **`CAP-16-01` 10 标签设置中心与多端自适应**：桌面默认 `1120×840` 双栏布局，窄视口（`<720px`）自动切换为**顶部横向滚动胶囊导航 + 全宽单列详情滚动区**（杜绝手机端右侧页面被挤成半屏无法操作）；Web 端自动精简隐藏桌面专属能力（如诊断/崩溃日志、关闭窗口行为、本地目录路径框与离线镜像缓存、被浏览器劫持的标签页快捷键说明，并保留 `.md` 上传按钮）。左侧/顶部导航覆盖 10 个标签页：
  - 通用：**外观**、**快捷键**、**扩展**
  - 账户：**账户**、**API 令牌**
  - 工作区：**数据**（导入导出与本机/云端存储）、**使用统计**（工作区/页面/字数/存储/知识健康度/写作趋势与 180 天热力图，云端与本地双模式同构；亦支持从左下角账号菜单一键直达）、**回收站**
  - 其他：**AI 服务商**、**诊断**（仅桌面端）
  - 底部固定「关于 v<ver>」弹窗入口。更新状态独占一行，检查、安装、关闭按钮在下方靠右排列。按钮文字水平和垂直居中，窄窗口中按钮可换行。
  - 「扩展」列出本设备安装的包、版本、启用状态及可用贡献。用户可从设备文件导入扩展包，桌面开发者也可选本地目录。卸载时选择保留或清除插件私有设置；用户笔记继续保留。启用后按平台登记贡献。在权限面板按工作区和贡献授权或撤回，支持限制到文件夹。插件可声明开关、选项、整数和文本设置，宿主验证字段并按设备保存。精选目录在替换前校验签名和权限增量，可在设置回滚或用启动恢复入口停用执行模块。[各平台实测](../plans/plugin-system-v1-tasks.md)
- **`CAP-16-02` 外观设置、启动行为与实时预览**：
  - 支持语言（跟随系统 / 中文 / English）、主题（跟随系统 / 浅色 / 深色）、界面字号（小 / 标准 / 大）、页面宽度 4 档预设 + 自定义像素、正文字号（`13..22px`）、正文字体（系统默认 / 随主题 / Serif / Mono）、**行高（紧凑 1.45 / 标准 1.65 / 宽松 1.85）**、**段间距（紧凑 / 标准 / 宽松）**、**文档大纲位置（左侧 / 右侧 / 关闭）**、格式工具栏开关、页面标题开关与**文档信息栏开关（标题下方显示创建时间与更新时间）**。
  - 支持「启动时」（`继续之前的操作` 默认 / `我的默认页面`）与「默认页面」（`上次访问的页面` 默认 / `侧边栏中的第一页` / `工作区首页`）偏好设置，按来源与工作区持久化上次工作区、已打开标签页及上次访问页面，跨重启与工作区切换一致生效。
  - 提供实时 `MicaAppearancePreview` 预览卡直观反馈排版变化。
- **`CAP-16-08` 界面语言全局生效**：在设置里切换「中文 / English」后，主界面、侧栏、菜单、弹窗、提示、读屏名称和网页登录页立即跟随，无需重启。用户自己写的内容保持原样；Mica 自动生成的默认名称和数据库标准状态值（如「待办」）只在显示时翻译，存储值不变。译文在 `crates/mica-client/src/i18n/en.tsv`，带变量的句子用 `tf!` 就地写两种语言。
- **`CAP-16-03` 统一主题色板**：浅色纸感底色与深色护眼色板（如 `surface_overlay=#252525`、`code_bg=#202020`、`accent=#4C8DF6`、`favorite_amber=#F5B400`、`copy_done=#16A34A`、5 色 Callout 与 6 色代码高亮 Token）在主界面、白板、Mermaid、公式、灯箱之间保持高度一致。
  - 在「设置 → 扩展」导入并启用主题包，再到「外观 → 扩展主题」试用。试用即时改变界面，取消或离开外观页恢复原主题。点「应用主题」才保存选择，重启后继续使用。停用、卸载正在使用的包或点击「恢复内置主题」都会回到内置外观。
  - 缺少的变体、颜色沿用对应浅色或深色默认值。编辑器字体选「跟随主题」才使用主题的字体建议。用户已设的字体、字号、缩放和白板对象颜色继续生效。纸感和高对比样例共用一个可导入包。[示例主题包](../../examples/extensions/paper.micaext) · [可导入的主题样页](../../examples/extensions/paper-preview.md)
  - Windows 实窗与 Chromium 已用同一扩展验证。Android 实际设备截图待补。[Windows 纸感](../reviews/assets/plugin-themes/windows-paper.png) · [Windows 正文](../reviews/assets/plugin-themes/windows-editor.png) · [Windows 高对比](../reviews/assets/plugin-themes/windows-contrast.png) · [Web 纸感](../reviews/assets/plugin-themes/web-paper.png) · [Web 高对比](../reviews/assets/plugin-themes/web-contrast.png)

### 快捷键与全局缩放体系
- **`CAP-16-04` 完整应用/编辑器快捷键与 `Ctrl+滚轮` 全局缩放**：覆盖文件/标签（`Mod+N`/`T`/`W`/`Tab`/`,`）、搜索/查找（`Mod+Shift+F`/`Mod+F`）、撤销重做（`Mod+Z`/`Y`/`Shift+Z`）、行内格式（`Mod+B`/`I`/`E`/`Shift+S`/`K`）、缩进（`Tab`/`Shift+Tab`）、块选与剪贴板（`Mod+A`/`C`/`X`/`V`）、退出关闭（`Esc`）、重命名（`F2`），并在桌面与 Web 端统一支持 `Ctrl+滚轮` / `Ctrl+=` / `Ctrl+-` / `Ctrl+0` 进行 `75%–150%`（步进 `5%`）界面与正文字号实时缩放（短暂显示百分比角标）；所有快捷键在设置页以键帽胶囊形式完整展示。

### 移动端体验（阅读优先 + 全功能编辑）
- **`CAP-16-05` 窄屏响应式布局、抽屉导航与溢出工具栏**：视口宽度 `<768px` 时，左右侧边栏自动转为可滑出抽屉（Drawer），顶部切换为紧凑标签切换器，正文自动适配屏幕宽度（不显示桌面页宽抓手）；`<720px` 格式栏支持横向滑动触控不裁切图标，`<640px` 顶部页眉仅保留标题与核心操作、将次高频入口收纳入 `⋯` 菜单。
- **`CAP-16-06` 移动端触摸选区、操作条与复制自动收起**：
  - 长按或双击中文字符时按字素安全规则精确选中 1–2 个汉字（而非一口气选到下一个标点符号），拉丁词与数字选整词（对齐原版 `touchWordBounds`）。
  - 选中后在两端显示可拖动水滴手柄，支持长按不抬手直接向右/向下连续拖选，亦支持拖动水滴手柄跨行/跨块扩选及越过锚点不中断，并在上方弹出触摸友好操作条（剪切 / 复制 / 粘贴 / 全选），避免软键盘与工具栏互遮；点击「复制」后立即清空选区并自动收起浮动菜单与水滴手柄，不残留浮层遮挡阅读。
- **`CAP-16-07` 移动端阅读舒适度**：长文档流畅惯性滚动、图片、Mermaid 和块级公式可在灯箱中用双指捏合缩放、单指平移，点重置后恢复适配、离线 SQLite 随时秒开历史笔记。

---

## 历史踩坑与反例

- **反例 1（手机端打开设置页，右侧详情页面只能显示一半）**：设置弹窗沿用固定宽度双栏行布局，在 `<720px` 屏幕左侧边栏挤压右侧内容区。根治方案：`<720px` 自动切换为顶部横向滚动胶囊导航 + 全宽单列垂直滚动。
- **反例 2（手机端顶栏与格式栏图标过多被截断、无法看到完整按钮）**：窄屏未折叠次要页眉动作、格式工具栏也未提供横向滚动。根治方案：`<640px` 页眉收敛入 `⋯` 菜单，`<720px` 格式栏开启横向滚动。
- **反例 3（移动端点击触摸选区「复制」后浮动操作条与水滴手柄未自动退出）**：复制回调仅写剪贴板未清空选区状态，导致气泡菜单一直遮挡正文。
- **反例 4（Web 端设置页暴露仅桌面端可用的诊断/托盘/本地路径及已无效的浏览器快捷键）**：未按 `allow_local` / `wasm32` 条件精简设置项并遗漏 `.md` 上传入口。
- **反例 5（打开设置页后按 `Esc` 无法自动关闭）**：应用根壳在挂载早期静态注册的全局 `escape` 快捷键被后挂载的 `editor_view` `escape` 绑定按 `nsh_core::keymap::Keymap` 逆序命中规则遮蔽，导致即使设置了 `pass_through: true` 也无法回到应用级浮层处理。根治方案：设置弹窗与关于弹窗挂载时直接注册局部 `When::Always` 的 `escape` 处理，且应用级浮层 `escape` 绑定改为由浮层打开状态驱动的响应式 `effect` 动态置顶。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-16-01` / `02` / `03` 10 标签设置中心、启动偏好、多端自适应与色板 | P0 | 全端 | ✅ | `settings_view::tests` + `startup_prefs::tests` + `usage_stats_view::tests` + `app_flows::startup_preferences_remember_last_page_and_respect_default_page_settings` + `app_flows::regression_usage_statistics_dashboard_and_live_updates` + `wave2_settings_tests::regression_settings_mobile_responsive_layout_shows_full_width_detail_pane` + `wave2_settings_tests::regression_settings_web_mode_hides_desktop_only_controls_and_exposes_avatar_actions` + `storage::tests::prefs_round_trip_and_persist_to_json_file` |
| `CAP-16-04` 快捷键体系、`Ctrl+滚轮` 全局缩放与设置页清单 | P0 | 桌面/Web | ✅ | [docs/features/shortcuts.md](../features/shortcuts.md) + `zoom_controller::tests::snap_zoom_clamps_and_quantizes_to_five_percent_steps` + `app_flows::regression_ctrl_wheel_and_shortcuts_zoom_within_bounds` + `app_flows::regression_escape_closes_settings_and_layered_about_modal` |
| `CAP-16-05` 移动端 `<768px` 抽屉、`<640px` 溢出菜单与 `<720px` 横滑工具栏 | P1 | 移动端/窄屏 | ✅ | `responsive_shell.rs` + `app_flows::regression_narrow_viewport_drawers_and_touch_bar` + `app_flows::regression_mobile_editor_toolbar_scrolls_format_bar_and_moves_overflow_to_more_menu` |
| `CAP-16-06` 触摸选区、水滴手柄、操作栏与复制后自动收起 | P1 | 移动端/Web | ✅ | `touch_selection::tests` + `app_flows::regression_narrow_viewport_drawers_and_touch_bar` + `on_long_press` / `touch-handle-start` / `touch-handle-end` |
| `CAP-16-07` 移动端流畅阅读与灯箱缩放 | P1 | 移动 Web ✅ / 原生实机 🟡 | 移动 Web 真实触屏 Chromium 已全绿，原生手机系统键盘表现待实机复验 | `e2e/web_e2e.mjs` `[9]`（`mobile_editor_gestures.mjs` 390×844 触屏正文/分割线/表格滑动不聚焦 IME）+ `[10]`（`responsive_graphics.mjs` 390×844 触屏灯箱双指捏合缩放与重置）+ `touch_selection::tests`（`LightboxGesture` / `should_focus_keyboard_after_touch`） |
| `CAP-16-08` 界面语言全局生效 | P1 | 全端 | ✅ | `app_flows::english_reaches_every_part_of_the_app_and_switches_live` + `app_flows::every_chinese_string_in_the_source_has_english` |

---

## 演进记录

- **2026-12-29**（#218，`CAP-16-08`）：语言设置原先只被设置页和少数控件读取，其余界面写死中文。现在所有固定文案经同一份词表显示并随设置实时切换；源码扫描测试拒绝没有英文的新文案，界面测试逐个打开主要面板检查。服务端返回的错误信息仍按服务端原文显示。
- **2026-12-07**（#206，`CAP-16-02`）：新增 `startup_prefs.rs` 并在设置页「外观」提供「启动时」（继续之前的操作 / 我的默认页面）与「默认页面」（上次访问的页面 / 侧边栏中的第一页 / 工作区首页）选项，按来源和工作区持久化上次工作区、标签页及上次访问页面，修复每次重启都固定落回侧栏第一页的问题；新增跨进程重启无头回归测试 `startup_preferences_remember_last_page_and_respect_default_page_settings` 与 3 项单元测试。
- **2026-12-03 · ARM64 启动**：原生端从 Android 应用上下文读取私有目录，沿用原有笔记库路径。升级测试记录实际运行的 ABI，并在 ARM64 程序上验证笔记能够写入并在重启后读回。

- **2026-12-03 · Android 系统栏**：顶部按钮、侧栏和弹窗避让状态栏、导航栏与屏幕切口。旋转屏幕或弹出输入法时重新计算编辑区，键盘覆盖底部导航时仅扣除实际遮挡高度。

- **2026-12-03 · 原生 Android 安装与本地数据**：Android 8.0 及以上设备运行原生 Rust 三架构 APK；升级前需要保存的旧离线内容须先同步或导出，新版创建的内容必须在进程终止与同签名覆盖重装后重新打开。验证入口为 `scripts/android-smoke.sh`。2026-12-14 起已由历史调试证书切换为正式 4096-bit Release PKCS12 证书（APK Signature Scheme v2 + v3，SHA-256 `02ab70b2…555e7f8a`），从 `<= v0.15.13` 切换时需卸载旧版重装一次，后续版本均支持无缝覆盖升级。

- **2026-11-23**：沉淀设置中心、快捷键体系、主题外观与移动端（含 `touchWordBounds` 触摸选区）规格。
- **2026-11-23（补齐迭代）**：新增 `responsive_shell.rs` 与 `touch_selection.rs`，补齐 `<768px` 响应式左右覆盖抽屉、窄屏标签切换器、CJK 1–2 字触摸选词算法与窄屏紧凑触摸选区操作条（`CAP-16-05` / `06`）。
- **2026-11-24（使用统计与可观测性 #191）**：设置中心扩展为 9 标签新增「使用统计」（同步在左下角账号菜单提供直达入口），接入 L1 统一 `mica_core::word_count` / `usage_stats`、本地 SQLite 小时桶活跃表与云端 `/api/stats/overview` `/api/stats/activity` + Prometheus `/metrics` 业务指标。
- **2026-11-28（真机体验修复 `CAP-16-07` & Web 离线 PWA 外壳）**：① 正文/代码块/图片在触摸指针（`Touch`/`Pen`）下不再于 `on_press_down` 提前 `request_focus()`，改为仅干脆单击 `on_press` 时才聚焦 IME，根治长文档下滑刚触屏就弹出输入法；② 放大灯箱改为 `TouchClaim::on_start().block_native(true)` + 基于指针 ID 的 `LightboxGesture` 状态机，支持以双指中点为锚点的顺滑缩放与单/双指切换零跳动，修复双指缩放在区域内来回跳动；③ 新增构建期内容哈希版 `sw.js`（HTML 首页 Network-First 离线兜底、`?v=` 静态 JS/WASM Cache-First、`/api/*` `/ws/*` `/s/*` 严格直通）支持 Web 端离线按 F5 刷新秒开本机缓存。
- **2026-11-28（移动工具栏、移动设置适配、Web 精简、正文右键与全局缩放）**：① `<640px` 顶部页眉仅保留标题与高频动作并把次高频入口收入 `⋯` 菜单，`<720px` 格式栏支持横向滑动触控不裁切；② 移动端 `<720px` 设置弹窗改为顶部横向胶囊导航 + 全宽详情滚动区与单列表单；③ 触摸选区点击「复制」后立即清选区并收起操作条与水滴手柄；④ Web 端隐藏诊断、窗口关闭行为、本地目录导入/路径框/镜像缓存及浏览器占用的快捷键说明，补齐 `.md` 上传按钮；⑤ 桌面与 Web 端统一支持正文右键菜单（复制/剪切/添加评论/粘贴/纯文本粘贴/全选）及 `Ctrl+滚轮`、`Ctrl+=/−/0` 全局缩放（75%–150%）。
- **2026-11-28（修复 `Esc` 无法关闭设置页与分级弹窗关闭）**：修复 `nsh_core::keymap` 逆序绑定被 `editor_view` 静态 `escape` 遮蔽的问题，确保打开设置页后（含焦点位于设置页输入框内时）按 `Esc` 立即关闭设置弹窗，以及打开「关于」等应用弹窗后按 `Esc` 稳定退出。
- **2026-12-01**（#198，`CAP-16-07`）手指从正文、分割线或表格单元格起滑时，页面随指滚动，输入框在整个手势中保持失焦。单击可编辑的单元格后才定位光标并聚焦输入框。回归覆盖窄屏 Chromium 的触摸滚动和点击，系统键盘显示效果仍由手机实机验收。
- **2026-12-02**（`CAP-16-07`）从已经轻点进入编辑的单元格慢慢向上滑动时，浏览器接管滚动即退出单元格输入。回归在手势开始前确认输入框已获得焦点，随后检查真实滚动位移、失焦及整个过程没有再次聚焦。
- **2026-12-10**（#171，`CAP-16-06`）修复手机端 Web 拖动选择文本时光标/端点来回跳动问题：① `schedule_touch_handles_update` 增加单调代际防并发乱序回写，合并单次布局提交并发测量，并改用真实页宽与零偏移边界定位；② `touch_selection.rs` 批量单提交测量可见行、按触点相对行中线精确校准抓点偏移、缺失/过期 `TextLayout` 时通过 `resolve_lines_cached` 合成折行避免跳回行首/块尾、拖过固定锚点不卸载手柄且边缘自动滚屏同步刷新新挂载行；③ 新增 `TouchLongPressDrag` 支持长按选词后不抬手直接向右/向下跨行跨块连续拖选，进入触摸选区自动失焦隐藏 IME 代理防止软键盘与浏览器选区干扰；新增单元测试与无头移动端回归 `regression_mobile_touch_drag_selection_follows_finger_right_and_down_without_jumping`。
- **2026-12-13（移动端体验收口：防误弹键盘、灯箱捏合缩放与手机端 E2EE 配对）**：① `touch_selection::should_focus_keyboard_after_touch` 在正文与代码块统一校验 `reading_mode` 与 `10px` 触控位移容差，避免滑动或阅读态点按误弹软键盘；② 全屏灯箱新增 `clamp_lightbox_pan` 边界钳制、双击定点 `1.0× ↔ 2.25×` 缩放与 `1.0×` 下滑关闭手势；③ `e2ee_locked_gate_pane` 在 `<768px` 手机视口改为可滚动紧凑卡片、关闭首屏强制 `auto_focus`、提供 `40–42px` 触控目标与 `XXX - XXX` 分组安全码一键复制，并配 `390×844` 手机视口回归测试。
- **2026-12-13（全局命令面板快捷键同步 & 600+ 块大文档首屏加载 5.3× 提速）**：① 快捷键体系新增 `Ctrl+K`（正文无选区时呼出全局命令面板，有选区时保持插入链接）与 `Ctrl+Shift+K`（始终呼出全局命令面板），同步更新 `settings_view.rs` 与 [快捷键清单](../features/shortcuts.md)；② 新增 `MicaDoc::get_block` O(1) 读取根块与 `EditorSession::from_doc_and_blocks` 内存直投影，消除 `MicaDocumentBridge::from_markdown` 启动期两次整篇 yrs 重复反序列化，600+ 块大文档调试态加载耗时由 ~744ms 降至 ~140ms。
- **2026-12-13（`CAP-16-07` 移动 Web 触屏黑盒 E2E 复验 & 标题/正文对称回车拆分修复）**：① 实跑 18 场景 `e2e/web_e2e.mjs` 再次验证 `390×844` 触屏 Chromium 下正文/分割线/表格滑动零 IME 聚焦（`[9]`）与 Mermaid/公式灯箱双指捏合缩放/重置（`[10]`），同步将 `CAP-16-07` 细化为「移动 Web ✅ / 原生实机 🟡」；② 借 `[18]` 真实浏览器黑盒测试发现并修复空标题框按下鼠标后输入新标题直接回车时 `title_selection` 残留 `(0, 0)` 导致整行标题被拆进正文的交互边界（在 `editor_view.rs` 的 `on_change` 与 `on_blur` 重置 `title_selection`）。
- **2026-12-19（NSH v0.10.1 升级与体验精修：`CAP-16-02` / `03` / `05`）**：① 升级全套 NSH 依赖至 `v0.10.1` 并裁掉未使用的重型 feature（`Cargo.lock` 减少 63 个 crate）；② 设置页「外观」新增持久化开关「跟随系统强调色」（`followSystemAccent`，默认关闭），开启后通过 `nsh_core::element::accent_color()` 同步系统强调色与派生柔和选中底色；③ 设置页账户草稿迁移至 `linked_signal`，横向溢出滚动条（格式栏、窄屏设置导航、公开分享链接框）启用 `fading_edge_length` 渐隐边缘，全局 `on_key_down` 补齐 `KeyEvent.is_composing` 中文 IME 组合期保护，行内脚注支持 `align_super()` 上标与行内代码/高亮柔和圆角内边距；④ Android 端接入 `nsh_core::element::next_open_text()` 接收系统分享菜单（`ACTION_SEND` `EXTRA_TEXT`）自动新建笔记（纯 Rust 格式化函数已在桌面单测覆盖，Android 真机运行路径待实机复验）。
