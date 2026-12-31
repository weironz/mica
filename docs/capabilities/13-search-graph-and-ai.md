# 13 — 全局搜索、知识关系图谱与 AI 助手

> **适用范围**：桌面端、Web、移动端。

## 核心不变量

1. **搜索结果覆盖文件夹与页面并带完整路径**：全文搜索不仅匹配页面标题与正文，也能检索文件夹名称，每条结果必须展示完整祖先路径与命中关键词高亮片段。
2. **AI 修改文档必须走原子撤销批次与快照防陈旧校验**：AI 对当前页的定向修改通过 `AiSnapshot` 校验文档版本，作为单个撤销步提交，用户不满意可一键 `Mod+Z` 全量撤回。

---

## 能力与交互规格

### 全局搜索（`Mod+Shift+F` / `Mod+K` 入口）
- **`CAP-13-01` 空输入态与快捷入口**：空查询时展示「其他工作区快捷切换芯片（最多 8 个）」与「最近编辑页面（最多 6 篇，按编辑时间倒序并标出多久以前）」，支持直达。
- **`CAP-13-02` 跨对象检索、工作区范围切换与键盘循环导航**：默认仅检索**当前工作区**内的文件夹与页面（云端走 `GET /api/workspaces/{id}/search`，本地 SQLite 过滤当前 `workspace_id`）；存在多个非 E2EE 工作区时，搜索状态栏右侧提供「全局搜索」范围开关（`search-scope-global-toggle`），开启后即时切换为跨工作区全局检索（云端走 `GET /api/search`，顶部展示最多 5 条匹配的工作区，下方展示全部工作区命中的文件夹与页面）；每条结果展示完整路径与关键词高亮片段；支持 `↑`/`↓` 首尾循环、`Enter` 当前标签打开、`Mod+Enter` 新标签打开、`#tag` 初始查询联动属性标签。

### 全局命令面板（`Ctrl+K` / `Ctrl+Shift+K`）
- **`CAP-13-06` 结果看得见、键盘选得中**：打开即列出命令与页面，输入后实时过滤；`↑`/`↓` 移动选中项并自动滚动到可见处，`Enter` 执行，`Esc` 关闭。窗口再矮，结果列表也留在窗口内滚动。

### 工作区知识关系图谱
- **`CAP-13-03` 力导向关系图谱**：使用工作区内全部页面链接（云端由服务端给出，本地和加密工作区由客户端计算），使用确定性 Fruchterman–Reingold 力导向布局在画布中渲染节点与有向边；支持滚轮缩放（`0.2x–4x`）、画布平移、悬停高亮相邻节点与连边、点击节点直接打开对应页面、统计并展示未链接页面计数。

### AI 助手（行内 / 代码块）
- **`CAP-13-04` 多入口 AI 协作**：
  - 行内选区 AI（浮动气泡栏「用 AI 改写所选」与 `/ai`）：提供 4 项中文预设改写指令与自定义提示词，支持「替换所选」或「插到下面」。
  - 代码块 AI（代码工具条星标按钮）：支持「解释代码」「优化代码」「查找问题」「自定义提问」。
- **`CAP-13-05` 多 AI 服务商管理**：在设置页配置多个 AI 服务商（自定义 ID、Endpoint、API Key、默认模型）并校验合法性；未配置时优雅引导前往设置页。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-13-01` / `02` 全局搜索（工作区/文件夹/页面 + 云端跨工作区检索 + 表格/标签索引 + 高亮 + 键盘） | P0 | 全端 | ✅ | `search_view::tests` + `app_flows::regression_search_recents_follow_the_last_edit` + `app_flows::board_and_e2e::regression_cloud_search_*` + `mica_core::search_text::tests` + `mica_client::net::tests` + `e2e/input_keys.mjs` |
| `CAP-13-03` 知识关系图谱（力导向布局 + 缩放/平移/跳转） | P1 | 桌面/Web | ✅ | `graph_dialog::tests` + `app_flows::flutter_parity_app_menu_world_switcher_graph_version_diff_and_width_grips` |
| `CAP-13-04` / `05` 全局/行内/代码块 AI、工具操作回执、桌面 ACP 本地 Agent 侧栏与服务商配置 | P1 | 桌面/Web | ✅ | `ai_dialog::tests` + `workspace_ai_qa::build_qa_tool_receipts` + `acp_panel::tests::resolve_agent_command_supports_presets_and_custom_commands` + `acp_proxy::tests::ephemeral_proxy_enforces_token_and_workspace_scope_and_stops_on_drop` + `mica-editor::ai_block_edits_apply_atomically_and_reject_stale_snapshot` + `net::tests` + `routes::ai*` + 真实 DeepSeek API 非流式/SSE 实测 + 真实 Chromium `e2e/web_e2e.mjs` `[18]`（管理员 `PATCH /api/ai/settings` 配置 OpenAI SSE 服务端 → `/ai` 唤起行内流式 AI → `/ws/ai` 流式输出落入正文 → `Ctrl+Z` 原子撤销） |
| `CAP-13-06` 全局命令面板 | P0 | 桌面/Web | ✅ | `command_palette::tests` + `app_flows::short_windows` + `e2e/short_window_menus.mjs` |

---

## 演进记录

- **2026-12-26（桌面端原生 ACP 本地 Agent 侧栏 + 单轮临时回环 MCP 代理 + AI 工具操作回执，`CAP-13-04`）**：① 新增桌面端专属 `acp_proxy.rs`（`127.0.0.1:0` 单轮临时回环 HTTP MCP 代理 + 随机一次性令牌 + 本地 `workspace_id` 越权拦截 + `e2ee_v1` 零知识硬拒绝 + RAII `Drop` 销毁）与 `acp_panel.rs`（预设支持 Claude Code / Codex / OpenCode / Gemini CLI 与自定义 ACP 命令，通过 `Ctrl+K` 命令面板直达）；② `workspace_ai_qa.rs` 与 ACP 回复卡片统一展示可点击的结构化操作回执条（`build_qa_tool_receipts`，标注检索命中篇数、模型来源与已读取文档直达跳转）。

- **2026-11-23**：沉淀全局搜索、知识关系图谱与多入口 AI 助手规格。
- **2026-12-10**（#208）：`search_view` 接入云端 `GET /api/search?q=...&include_folders=true&prefer_workspace=...` 异步检索（120 ms 防抖、请求序号 + 账号/origin 代际防陈旧、加载态提示、断网自动回退本地 SQLite 缓存并保留未保存编辑）及跨工作区命中直达；L1/L2 统一通过 `mica_core::search_text::content_text_from_blocks` 索引表格单元格、YAML front-matter 标签与内嵌白板文本。
- **2026-12-13（全局 `#标签` 自动索引、侧栏标签面板与图谱按标签筛选着色）**：① 新增 `tags.rs` 融合解析 YAML Front-Matter `tags` 与正文 `#tag`（支持中英文与 `/` 嵌套标签，严格跳过代码块、行内代码、ATX 标题、URL 锚点与十六进制颜色）；② 侧栏新增可折叠 `# 标签` 面板（`sidebar-tags-section`），点击标签或页面属性面板标签芯片即可打开支持多标签交集筛选与关键字过滤的标签聚合视图（`tag-aggregate-pane`）；③ `graph_dialog.rs` 升级支持确定性按主标签着色（`graph-color-by-tag-toggle`）与顶栏 `#tag` 子图筛选（含尚未互链的带标签页面），并支持从标签聚合视图一键直达筛选后的知识图谱。
- **2026-12-13（全局命令面板 `Ctrl+K` 与工作区级 AI 知识库问答 RAG 溯源）**：① 新增 `command_palette.rs`（`Ctrl+K` 无选区直呼 / `Ctrl+Shift+K` 全局直呼，保留正文选区时 `Ctrl+K` 插入链接），支持中英文模糊匹配页面跳转、新建页面、模板库、分屏、新窗口、数据库视图、`#标签` 聚合、知识关系图、AI 问答、主题切换、全文搜索、设置及已授权扩展命令；② 新增 `workspace_ai_qa.rs` 工作区级 AI 知识库问答（支持「整个工作区」/「当前文件夹」范围切换、本地中英文分词检索生成 `[1]` 编号来源引用与可点击跳转卡片、云端流式生成与离线/未配置本地依据回退，并对 `e2ee_v1` 加密工作区在 UI 与提交层双重硬拦截外发）；已通过 `app_flows` 与真实 Chromium `e2e/web_e2e.mjs` `[12]`/`[13]` 黑盒验证。
- **2026-12-13（AI 问答进阶：桌面端本地 Ollama 直连与多页周报/复盘一键汇总）**：① `crates/mica-client/src/net.rs` 新增 OpenAI 兼容本地推理客户端（`local_openai_chat_completion`、`probe_local_openai_models`、`normalize_openai_v1_url`），桌面端无需登录云端即可直连本机 Ollama / LM Studio / vLLM 并自动拉取可用模型列表，配置持久化至 `localAiConfigV1`（对 `e2ee_v1` 加密工作区继续严格拦截外发）；② `workspace_ai_qa.rs` 新增自定义多页范围（`QaScope::CustomSet`）、一键「📋 生成周报」/「🔁 项目复盘」快捷汇总（由文件夹概览页 `overview-ai-summary-btn` 与 `#标签` 聚合页 `tag-ai-summary-btn` 直达）以及回复卡片「💾 存为新页面」（`ai-qa-save-turn-*`），已通过 `mica-client` / `mica_rust` 单元测试与 `app_flows` 回归验证。
- **2026-12-13（`CAP-13-04/05` 真实浏览器流式 AI 黑盒 E2E 收口）**：在 `e2e/collab_share_and_ux.mjs` `[18]` 接入进程内回环 OpenAI SSE 测试服务端与 `POST /api/ai/models` 可达探测，完整跑通管理员 `PATCH /api/ai/settings` 配置 → `/ai` 斜杠菜单唤起 `inline-ai-dialog` → `/ws/ai` 真流式输出至 `inline-ai-output` → 插入正文 → `Ctrl+Z` 原子撤回，完成 `CAP-13-04/05` 转 ✅。
- **2026-12-14（#210 搜索结果跳转自动展开目录树并滚动定位）**：在 `open_doc_internal`（同工作区打开隐藏在折叠文件夹中的页面）、`search_view::activate_hit`（同工作区/跨工作区页面与文件夹命中）及 `cloud_sync::apply_workspace_views_with_options`（显式目标文档切工作区）统一调用 `tree.reveal(...)` 自动展开所有祖先文件夹，并通过 `SidebarRevealSignal` 驱动侧栏 `list.scroll_to_index` 定位至目标行；补充无头回归测试 `regression_issue_210_search_result_click_auto_expands_sidebar_tree`。
- **2026-12-14（侧边栏收口：移除常驻 `# 标签` 药丸块并收口至 `视图 → 标签聚合`）**：移除侧边栏页面列表上方的常驻彩色 `# 标签` 面板以保持左侧目录树简洁，桌面端收口至左上角 `M` 应用菜单 `视图 → 标签聚合`（`app-menu-tags`），桌面/Web 继续支持 `Ctrl+K` 命令面板与页面属性面板点击 `#tag` 直达；同时过滤正文 `#2仍草稿` 等数字开头的编号误识别。
- **2026-12-19（全局搜索统一防抖、IME 组合期保护与本地检索引擎加速，`CAP-13-02`）**：修复输入整词（如 `netbird`）时逐字同步触发全量本地 SQLite + Markdown 解析与 UI 重建导致输入框与结果栏脱节、逐字母累加搜索的问题：① 在 `search_view.rs` 将实时输入态 `query` 与已执行态 `executed_query` 解耦，接入本地（90 ms）/ 云端（180 ms）分层防抖、同弹窗查询缓存（命中时 0 ms 瞬出且零重复请求）与无变化跳过重绘，在 `Enter` / `Mod+Enter` 提交时立即同步 flush，并接入 `on_composition_change` 避免 IME 拼音组合期提前搜索；② 将结果列表升级为 `list()` 虚拟化渲染并拆出单行细粒度 `selected_idx` 订阅（支持 `↑`/`↓` 自动滚屏且零整表重建）；③ 在 `mica-core` / `mica-client` 新增 `warm_origin_projections_async` 与 `search_origin_async`，打开搜索弹窗时异步预热脏投影、本地 SQLite 检索移至后台线程执行不阻塞 UI，并为 `run_rich_workspace_search_in` 增加原文预筛与 `app_overlays.rs` 工作区目录树缓存；补充无头回归测试 `regression_search_typing_word_coalesces_into_single_debounced_query`。
- **2026-12-22（搜索范围默认收口为当前工作区 + 可选开启「全局搜索」，`CAP-13-02`）**：① `mica-core::LocalStore` 与 `mica-client` 新增 `search_origin_scoped` / `search_origin_scoped_async` 以及 `CloudConnector::search_workspace`（复用 `GET /api/workspaces/{workspace_id}/search`）；② `search_view.rs` 新增 `allow_global_scope` 与状态栏右侧「全局搜索」切换药丸（`search-scope-global-toggle`，默认关闭即仅搜当前工作区，E2EE 工作区自动隐藏不外泄查询），缓存键升级为 `(all_workspaces, query_lower)`，切换范围时跳过防抖即时刷新；③ 扩展 `regression_cloud_search_finds_unopened_and_cross_workspace_pages_and_opens_target` 与 `store::tests::search_origin_scoped_restricts_to_single_workspace_when_requested` 覆盖当前工作区默认过滤与一键切换全局搜索。
- **2026-12-23（命令面板结果列表不可见，`CAP-13-06`）**：面板只有最大高度，列表却用 `flex_1()` 去分剩余空间，结果塌成一条缝；改为按内容撑开、放不下再滚动。方向键原先监听输入框的 `on_key_down`，而输入框不上报方向键，改用快捷键绑定。
- **2026-12-23（搜索框方向键，`CAP-13-02`）**：网页版搜索框里 `↑` / `↓` 不移动选中结果，因为浏览器端的输入框不上报方向键；改用快捷键绑定。
- **2026-12-23（删除全局 AI 弹窗，`CAP-13-04`）**：「生成新页面 / 改写当前页 / 新建工作区」弹窗在界面上没有任何入口，已删除，需要时再加。行内 AI、代码块 AI 和工作区 AI 问答不变。
- **2026-12-23（手机上 AI 问答弹窗关不掉）**：标题和范围按钮把关闭按钮挤出弹窗；改为标题区可换行收缩（回归：`e2e/short_window_menus.mjs`）。
- **2026-12-29（#222，`CAP-13-01`）**：「最近编辑」此前取目录树最前面 6 页，时间也是写死的。改为按编辑时间排序；本机编辑立即计入，不等下次刷新目录。
- **2026-12-30（加密工作区隐藏 AI 问答输入栏）**：弹窗只留说明，不再显示按了没反应的输入框和「提问」按钮。原测试的检查写法有误，一直没发现。
- **2026-12-30（关系图谱漏连线，`CAP-13-03`）**：云端工作区原先只画出本机打开过的页面的链接；改用服务端完整数据。正文里的 `[[ ]]` 是普通文字，不再连线。
- **2026-12-31（「最近编辑」偶尔退回旧顺序）**：刚编辑的时间先记在本机的页面树上，随后到达的服务端列表若读取得更早，会把它盖掉。现在编辑时间只前进不后退（回归：`crates/mica-client/src/tree.rs`、`e2e/page_history.mjs`）。
