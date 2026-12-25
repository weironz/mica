# 14 — 工作区管理、本地/云端世界切换、同步与公开分享

> **适用范围**：桌面端、Web、移动端。

## 核心不变量

1. **本地与云端按源（Origin）严格隔离**：本地离线 SQLite Vault 与多个不同云端服务器（`origin`）的数据、凭据、工作区与同步队列按 `origin` 完全隔离，切换世界绝不串数据或泄漏凭据。
2. **异步网络响应必验归属**：登录、拉取树、同步文档或获取成员列表跨 `await` 返回时，必须核对当前活动 `origin`/账号/会话代际；切换世界后的在途旧响应一律丢弃。
3. **桌面端无账号可离线使用，Web 端纯云端无本地工作区**：桌面端支持零注册、零联网的本地离线 SQLite Vault（默认无缝兼容旧版 Flutter `store.db` 路径并保留早期纯 Rust `vault.sqlite` 回退与 `MICA_DATA_DIR` 覆盖）；Web 端没有持久本地 SQLite 库，严禁启动或回退到假「本地工作区」，直接绑定当前 `window.location.origin` 作为纯云端客户端，未登录时展示不可关闭的全屏云端登录门禁；Web 鉴权走服务端 `HttpOnly` Cookie（`mica_token` + `mica_refresh`）与 `POST /api/auth/refresh` / `POST /api/auth/logout`，`window.localStorage` 仅保存非敏感 UI 偏好、严禁落盘任何 Token。
4. **云端文档实时 CRDT 协同优先，禁止并发整篇覆盖**：已打开的云端文档默认建立 `/ws/workspaces/{ws}/documents/{doc}?v=1` WebSocket 连接并由 `crates/mica-sync` `SyncEngine` 驱动增量 yrs diff 同步（同时订阅 `/ws/workspaces/{ws}/views` 热刷新目录树）；WS 协同激活期间跳过 HTTP `PATCH /markdown`（`replace_all`），避免并发编辑互相覆盖。
5. **单飞令牌轮换、长期滑动会话与绝不展示假空白页**：Refresh Token 默认有效期 **365 天（滑动续期）**，活跃使用持续顺延；客户端所有云端 HTTP 401 刷新与 WebSocket 401 重连刷新必须经由按 `(server_url, refresh_token)` 归并的单飞（single-flight）协调器（含 RAII 取消唤醒与短时轮换结果复用缓存；Web 端额外叠加 `navigator.locks` 跨标签页锁 + `localStorage` 非敏感刷新时间戳，避免多标签页并发重放旧 Cookie），防止并发请求触发服务端重放检测吊销整条登录族；一旦云端会话真正过期，主界面必须展示醒目的重新登录横幅，且未在本地缓存的云端页面必须展示「重新登录 / 重试」遮罩卡（严禁静默渲染成假空白文档）。
   - 桌面冷启动打开缓存页时，文档与侧栏实时连接须使用正在恢复的同一份登录凭据。握手使用的令牌已被其他请求更新时，重连使用新令牌。只有当前登录的续期请求被服务器明确拒绝（或仅存访问令牌且已失效），才显示「云端登录已过期」并清除对应凭据。

---

## 能力与交互规格

### 世界切换与多服务器账户
- **`CAP-14-01` 底部账号菜单、一键环境切换与堆叠卡片浮层**：侧栏底部常驻当前身份行（桌面端本地模式显示「本 / 本地工作区 / 这台设备」；云端显示用户头像与邮箱），点击弹出堆叠卡片菜单（身份卡 + [桌面端]「切换环境」快速切换卡，最多 4 行高度 `140px` 限高内部滚动并将当前活跃云端置顶，列出本地离线库与已登录自托管服务器并带当前 `✓` 标记支持一键切换 + 设置/使用统计/[桌面端]「管理服务器…」/[桌面端]检查更新 + 退出登录或登录云端）。Web 端不展示「切换环境」卡、「管理服务器…」、任何本地模式文案与「检查更新」入口，点击「退出登录」清除当前 `origin` 凭据并立即回到不可关闭的居中单卡片云端登录页。桌面端「切换环境」（本地离线库或另一台服务器）只切换视图并保留登录，切回无需密码；离开的账号的加密工作区密钥会从内存清除，切回时恢复用户选择「记住」的密钥，其余需重新解锁；「退出登录」则在服务端吊销会话（离线时尽力而为）、删除本机凭据、清空内存中的工作区密钥，再回到本地库。
- **`CAP-14-02` 桌面端居中环境切换弹窗与 Web 居中单卡片登录页**：
  - **桌面端（`allow_local == true`）**：取消占屏 70% 的全屏深色海报「登录首页」，改为盖在工作区之上的 `440px` 居中模态弹窗，采用扁平环境列表 + 单服务器认证表单两视图设计（参考原型 [world-switcher-demo.html](../features/world-switcher-demo.html)）：
    - **View A（`world-env-list`）**：同一份列表平铺「本地离线库」与全部已配置自托管服务器（显示域名、状态点、已登录邮箱或未登录/需重登徽标），已登录主机点击直接免密切入、未登录主机点击滑入 View B 并自动探测 `/api/health`，支持行内移除确认与底部 `+ 添加自托管服务器` 内联输入。
    - **View B（`world-auth-form`）**：顶部 `←` 返回环境列表 + `登录到 {host}` 标题 + 紧凑服务器连通状态条（带手动重测按钮）+ 去双层分段标签的干净邮箱/密码表单（底部文字链接切换「忘记密码？」与「没有账号？注册 / 已有账号？去登录」）；从顶部「重新登录」横幅、加载失败遮罩卡或菜单「登录云端…」进入时直接落到 View B。
  - **Web 端（`allow_local == false`）**：取消深色营销左栏与多服务器下拉，在暖灰纸张底色上展示 `396px` 居中单卡片登录页（Mica 图标 + 标题 + 当前同源服务器健康状态条 + 干净登录/注册/忘记密码表单 + 365 天滑动会话说明），未登录时隐藏关闭按钮。

### 工作区管理、跨工作区迁移与成员邀请
- **`CAP-14-03` 工作区下拉切换菜单**：`320px` 宽工作区菜单（超过 8 个工作区自动出现搜索过滤框）、显示页面计数、每行 `⋯` 菜单通过顶层 `overlay()` 浮层锚定弹出，绝不挤压或遮挡下方工作区列表，支持重命名、导出（Mica 备份 / Markdown ZIP）、导入（Web 端隐藏本地文件夹导入）、删除；底部提供统一的「+ 新建工作区」（展开名称输入与默认未勾选的「启用端到端加密」复选框，不单列冗余的加密工作区菜单项；勾选后按钮切为「下一步」并带入名称进入加密向导完成恢复码备份）与默认折叠的「导入工作区」（点击展开两行去括号紧凑选项：`从 ZIP 导入` + 右侧浅灰 `Mica / Markdown`，以及 `从 Notion 导入` + 右侧浅灰 `Markdown & CSV`）。切换云端工作区时必须同时适配桌面 Bearer 与 Web HttpOnly Cookie-only 会话，防止误判未登录导致新工作区侧栏及正文空白。
- **`CAP-14-04` 跨工作区移动与复制**：支持将单页、文件夹子树或目录树多选批量项通过目标树选择器移动/复制到另一工作区指定目录。弹窗在任何窗口高度下都完整显示标题与底部「取消 / 移动」按钮，放不下的内容在中间滚动；未选目标工作区就点「移动」时提示「请先选择目标工作区」；失败原因显示在按钮上方，不随内容滚出视野。
- **`CAP-14-05` 工作区设置与成员邀请**：展示角色、工作区 ID、存储用量、重命名与成员管理；添加成员走「发送邀请 → 对方接受后加入」契约（见 `docs/features/workspace-invitations.md`）。加密工作区暂不支持邀请成员，创建向导和工作区设置里都直接写明，不显示邀请表单。

### 公开分享、API 令牌与云端账户治理
- **`CAP-14-06` 公开分享（Publish-to-Web）**：云端页面提供「共享」按钮与弹窗，支持开启/关闭公开访问、生成并一键复制 `/s/{token}` 公开只读链接（绿勾反馈）。文件夹分享的首页只读取各页已存好的属性，不加载正文，页面再多也不会因匿名访问拖慢服务器。
- **`CAP-14-07` API 令牌管理**：在设置页「账户 → API 令牌」支持创建、展示一次性令牌与吊销，供 CLI (`mica-cli`) 与 MCP Server (`mica-mcp`) 访问。
- **`CAP-14-08` 账号头像与云端账户治理**：支持云端用户上传/更换/移除头像（图片上传走 MIME 校验并自动追加 `?v=` 防浏览器缓存），且在左侧栏底栏、账号菜单卡片、设置账户页、工作区成员列表 4 处统一展示（无头像时自动退回姓名/邮箱首字母）；设置页个人资料编辑、修改密码、退出/注销账户、PAT 令牌管理与云端 AI 配置绑定真实云端 API（切换工作区/账号时按 `origin` 同步刷新状态）。
- **`CAP-14-09` 可选端到端加密工作区（`e2ee_v1` 一期）**：支持在「+ 新建工作区」时勾选「启用端到端加密」按需进入向导创建端到端加密工作区（`encryption_mode = 'e2ee_v1'`，创建后由 DB 触发器冻结不可变，与普通明文工作区 `none` 完全隔离）：
  - **纯 Rust 零 C 依赖内核（`crates/mica-crypto`）**：桌面端与 WebAssembly 共享同一份 `XChaCha20-Poly1305` 信封（`MCE1` + 强绑定域隔离 AAD）、`HKDF-SHA256` 派生文档/元数据子密钥、`Argon2id`（64 MiB）恢复码封装（方案 A，支持轮换恢复码而无需重加密文档）、抗量子混合设备配对（`X25519 + ML-KEM-768` + 先承诺后公开的 6 位安全码）与分块流式加密附件（`MCEF`）。
  - **密文同步与安全 Blob GC**：加密文档走独立 WebSocket `e2ee.*` 密文通道与客户端 CAS 压实状态机（遇到任何解密异常立即熔断压实），服务端只校验 `MCE1` 信封头与 `key_epoch` 永不持密钥；加密附件强制 `application/octet-stream` 且由 `e2ee_document_file_refs` + `e2ee_document_ref_watermarks` 驱动 fail-closed Blob GC，绝不误删并发编辑或命名版本中的加密附件。
  - **Web 解锁策略与桌面本地纯密文落盘**：Web 端密钥严格仅驻留当前页面内存（绝不写入 `localStorage`），且工作区设置提供「允许在浏览器中解锁」开关（关闭后服务端与 Web 端双端拒绝）；桌面端本地 `store.db` 同样只落 `MCE1` 密文，仅在解锁后于内存中解密与执行本地全文检索。
  - **轮换后旧内容可读、离线编辑不丢**：客户端保留已取得的全部历史 `key_epoch` 密钥（选择「记住解锁状态」时一并存入钥匙串）。只持有旧版密钥的设备视为已锁定；打开中的页面缺钥匙时先拉取自己的密钥包裹，取不到则明确提示缺少第几版密钥，绝不跳过该段内容。断线期间的编辑在重连后自动补传。
  - **轮换不断历史**：每次轮换都存下「用新主密钥封装的上一把主密钥」。恢复码、设备配对、成员包裹三条路径在全新设备上都能读到轮换前的内容；某一级缺失或损坏只影响更早的内容，并提示缺第几版。轮换与更换恢复码都以服务器确认为准：确认前不提示旧恢复码失效，收不到应答时先核对是否已生效，仍不确定则把新码一并交给用户保存。
  - **设备配对要看到同一个码才能授权**：核验码出现前没有授权按钮；已信任设备每次用户操作只应答一个请求，内容被改动即中止且不自动重试。
  - **一个账号一个加密身份**：普通登录不会替换已持久保存的身份；桌面端经配对取得同一身份，或凭账号备份码恢复。都没有时可重置，须二次确认。手动锁定或选择「不记住」后，不会被账号身份自动解开。
  - **把密钥交给别人前先核对安全码**：首次分发，或轮换时发现成员的公钥未经授权或已变化，都会停下来显示安全码，由用户决定一并授权或先不授权。
  - **功能边界强制护栏**：一期单人多端模式下自动停用成员邀请、公开分享、服务端全文检索与云端 AI，并以清晰的中文引导提示用户。

---

## 历史踩坑与反例

- **反例 1（Web Cookie-only 会话切换工作区变成空白页）**：`require_auth` 仅检查内存中是否存在 Bearer `token`，而 Web 端鉴权依赖 `HttpOnly` Cookie，内存 `token` 为空字符串，导致切到其他云端工作区时直接跳过拉取返回空树；且同账号或同 `origin` 缓存覆盖也会造成视图串台。
- **反例 2（工作区行内 `⋯` 菜单嵌入行布局遮挡其他工作区）**：菜单作为行内子元素展开时，会挤压并完全盖住下方的工作区列表。必须使用顶层 `overlay()` 按点击位置悬浮渲染。
- **反例 3（临时 `when`/`dynamic` 子 `Owner` 内派生异步网络任务被取消）**：如 `share_dialog_modal` 开关触发状态变更重建作用域时立即取消 `POST /share` 请求。弹窗/菜单类的云端变更须通过长生命周期 `app_owner` 派发。

- **反例 4（「退出登录」只是切到本地）**：桌面端退出后凭据仍在磁盘上，在环境列表点一下就免密回到原账号，服务端会话也没有吊销。退出与切换环境必须是两条路径。
- **反例 5（加密页面从未真正同步）**：客户端连接文档 WebSocket 时没带 `e2ee=1`，服务端一律答 426；正确拼地址的函数写好了却没有调用者。单元测试直接喂帧给同步引擎，E2E 只看标题（走 REST），都发现不了。加密同步的验收必须从真实 socket 上看到正文密文被确认，并在清空本机后读回正文。
- **反例 6（轮换后新设备读不到旧内容）**：恢复码、配对和成员包裹都只交付当前密钥，标题和正文却由各代密钥分别加密。验收密钥流程必须用没有任何本机密钥的新设备，读回轮换**之前**写下的正文；在做轮换的那台设备上看永远正常。
- **反例 7（6 位核验码由公开值算出）**：服务器可以离线更换公钥直到撞出相同的码。短核验码必须先承诺、后公开随机数，并限制每次用户操作只有一次尝试。
- **反例 8（锁定时打开的页面解锁后仍空白）**：同步会话记下了目标却没有启动引擎，解锁后被当成「已在同步」跳过。判断「不必重开」要看引擎是否存在，不能只看目标相同（回归：`e2ee_page_opened_while_locked_is_not_taken_for_a_running_session`）。
- **反例 9（弹窗里的固定高度把按钮挤出去）**：弹窗按窗口比例限高并裁切，里面的滚动区却用固定像素限高。元素默认不收缩，窗口一矮，底部按钮就被裁掉。这类弹窗的滚动区必须能收缩，并在矮窗口下验收。
- **反例 10（加密页面的图片没有登记）**：服务器看不懂加密页面，只能靠客户端登记引用了哪些图片。分屏、数据库属性和导入走的 REST 写入没有登记，随后一次实时推送又把「已登记到哪里」的水位推过了它们，图片便会被当成无用文件，30 天后清理。凡是写入加密正文的路径都必须登记整页图片；水位不得越过未登记的写入，缺口由下次打开页面时的压实补齐。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-14-01` / `02` 账号菜单与多服务器世界切换 | P0 | 桌面/Web | ✅ | `world_switcher::tests` + `net::tests` + `app_flows` |
| `CAP-14-03` / `04` 工作区菜单、浮层 `⋯` 与跨工作区移动/复制 | P0 | 全端 | ✅ | `workspace_views::tests` + `transfer_dialog::tests` + `storage::tests` + `app_flows::regression_workspace_row_menu_floats_in_overlay_without_pushing_rows` + `app_flows::regression_move_to_workspace_button_stays_reachable_in_a_short_window` + `e2e/background_edits.mjs` |
| `CAP-14-05` 工作区设置与成员邀请 | P1 | 桌面/Web | ✅ | UI 与 `net::tests` + 真实 Chromium `e2e/web_e2e.mjs` `[10/10]` 工作区设置弹窗黑盒实跑通过 |
| `CAP-14-06` / `07` 公开分享（密码/有效期/短链/`.md` 直链）、原地可编辑按工作区限权 API 令牌、同域 HTTP MCP v2（预签名票据 + OAuth 2.1）与公众号排版复制 | P1 | 桌面/Web/后端 | ✅ | `share_dialog::tests` + `publish_copy::tests::build_publish_html_inlines_styles_and_promotes_cloud_blob_urls` + `routes::tokens::tests::normalize_workspace_allowlist_dedupes_and_rejects_empty` + `routes::mcp_transfer::tests::upload_ticket_param_validation_enforces_size_and_filename_safety` + `routes::mcp_oauth::tests::pkce_s256_verification_matches_rfc7636_vector` + `routes::mcp::tests::workspace_scoped_pat_allows_only_listed_workspaces_and_filtered_discovery` + `http_rpc::tests::http_jsonrpc_handles_initialize_notification_tools_list_and_blocks_local_files` + `budget_tests::files_list_and_reference_lookup_stay_within_constant_sql_budget` + 真实 Chromium `e2e/web_e2e.mjs` `[10/10]` `/s/{token}` 开关→200→关闭→404 黑盒实跑通过 |
| `CAP-14-08` 账号头像、TOTP 两步验证、已登录设备会话管理与云端账户治理 | P1 | 桌面/Web | ✅ | `user_avatar::tests` + `routes::totp::tests::base32_roundtrip_and_rfc6238_vector` + `routes::sessions::tests::summarize_user_agent_identifies_os_and_client` + `wave2_settings_tests::regression_settings_web_mode_hides_desktop_only_controls_and_exposes_avatar_actions` |
| `CAP-14-09` 可选端到端加密工作区（`e2ee_v1` 一期） | P1 | 桌面/Web | ✅ | `mica-crypto` + `mica-sync::e2ee` + `mica-client::e2ee` + `api-server::routes::e2ee` + `blob_gc` + `app_flows::e2ee_flows` + `e2e/e2ee_workspace.mjs` (`[12]`) + `e2e/e2ee_key_continuity.mjs` (`[12b]`) |

---

## 演进记录

- **2026-11-23**：沉淀本地/云端按源隔离、世界切换、工作区治理与公开分享规格。
- **2026-11-23**：在纯 Rust 客户端补齐云端登录后的工作区列表拉取（`GET /api/workspaces`）、按工作区隔离的视图树镜像（`GET /api/workspaces/{ws}/views`，兼容服务端 `object_type="document"`）、文档 Markdown 读写与 401 自动 refresh token 轮换，以及启动自动恢复与登出回切本地。
- **2026-11-24**：移除 Web 端（`wasm32`）的本地工作区与本地模式入口；新增 `web_runtime.rs` 封装 `window.location.origin`、`window.localStorage` 持久化与同源 `XMLHttpRequest` 传输，统一 `net.rs` 桌面/Web 全量云端接口；Web 端启动直接进入不可关闭的全屏云端登录页，已登录时自动恢复并支持云端使用统计与登出回登录页，并经 `app_flows` 与本地 dev API 实机浏览器端到端验收。
- **2026-11-24**：完成发版前全链路加固——① 接入 `/ws/workspaces/{ws}/documents/{doc}?v=1` 实时 CRDT 同步（`ws_transport.rs` + `doc_sync_session.rs` + `crates/mica-sync`）与 `/ws/workspaces/{ws}/views` 侧栏热刷新，云端编辑期禁用 HTTP `replace_all` 整篇覆盖；② 桌面端 `VaultStore::open_default()` 无缝兼容旧版 Flutter `store.db` 路径并仅迁移非敏感 UI 偏好；③ Web 端彻底切回 `HttpOnly` Cookie + `POST /api/auth/refresh` / `POST /api/auth/logout`（`localStorage` 零 Token 落盘）；④ 修正 `deploy/Dockerfile.web` 产物校验（`mica_rust_bg.wasm` + `mica_rust.js` + `nsh.js` 及 `.br`）并通过 `mica-web:rehearsal` 镜像构建与全栈实机浏览器预演。
- **2026-11-26（并发 401 刷新吊销与静默掉登假空白页修复）**：修复桌面/Web 端并发 401 同时用旧 `refresh_token` 刷爆服务端单次轮换重放检测导致整族吊销的问题（`cloud_sync::RefreshGate` 单飞刷新协调器 + 60s 轮换缓存 + RAII 取消守卫），补齐 `DocSyncController` / `ViewsWsWatcher` WebSocket 401 自动单飞刷新重连，新增主界面顶部「云端登录已过期」横幅（`cloud-relogin-banner`）与未缓存/拉取失败页面的遮罩卡（`doc-load-error-overlay`），彻底杜绝云端页面在掉登或失败时伪装成空白页（回归：`cloud_sync::tests::concurrent_401_burst_issues_single_refresh_without_triggering_reuse_revocation`）。
- **2026-11-26（多主机环境切换与登录 UI 重构）**：彻底移除全屏 70% 深色海报与双层嵌套分段标签。桌面端改用居中 `440px` 弹窗（扁平环境列表 View A「本地离线库 + 自托管服务器 + 添加/移除」↔ 单服务器认证表单 View B）并在左下角账号菜单新增「切换环境」一键快速切换卡；Web 端改用 `396px` 暖灰底居中单卡片登录页；补齐点击「重新登录 / 登录云端…」直达 View B 与 `app_flows` 回归验证。
- **2026-11-26（跨工作区移动图片加载失败修复）**：修复三大根因——① `app_transfer_io.rs` 在云端模式下此前仅在本地 SQLite 伪克隆且未调用服务端 `POST /api/workspaces/{ws}/views/batch-transfer`（导致目标工作区缺少物理复制的 blob 与重写的 `file_id`，并补齐云端目标目录树拉取与真 dry-run 预览）；② `editor_bridge::export_markdown` 与后台防抖落盘此前传空图片映射表导致 `file_id` 退化成裸文件名 `pasted-image.png`，接入 `build_blocks_image_urls` 后云端保留可被 `rewire_blob_hrefs` 识别的永久 blob URL、本地保留 Desktop CAS `file:///` URI，且 `resolve_image_block` 识别带完整 origin 的自有 blob 链接不再误标为外链；③ 服务端 `transfer_roots` 补充识别未携带 `file_id` 仅留源工作区 blob `url`/`src` 的图片块并统一复制与重写。
- **2026-11-27（公开分享开关无法开启修复）**：`share_dialog_modal` 的 `公开访问` 开关位于 `dynamic(...)` 体内，点击触发 `share_busy.set(true)` 后直接裸调 `spawn(...)` 会将异步任务绑定在即将被重建销毁的临时子 `Owner` 上，导致 `POST/DELETE /share` 在发出瞬间即被取消且 `share_busy` 永久卡在 `true`（置灰不可点）。修复为统一在 `app_owner.run` 下派发分享加载/开关及其他弹窗异步任务、接入 `with_auto_refresh` 自动续期与错误内联展示，并在 `share_dialog.rs` 中将复制链接的复原定时器绑定至 `modal_owner`。
- **2026-11-27（Web 首屏秒开壳、WASM LTO 瘦身与哈希资源 `immutable` 缓存）**：① [web.rs](../../clients/mica_rust/src/web.rs) 将 `rust_app!` 的 `ui_sets` 从 `vec![nsh_base::registry()]` 改为 `Vec::new()`，并将 Mermaid 源码编辑框改为原生多行 `input()`、移除 `nsh-base` 的 `editor` 特性与新增 `[profile.web] strip = true`，解除全部 75 个未使用 `nsh/base` TSX 注册组件（`syntect`/`html5ever`/`ratex`/`vte`/`zstd`/`plot`/`rich_editor` 等）对 LTO 死代码裁剪的强引用；② [index.html](../../clients/mica_rust/web/index.html) 改为 T=0 并行启动 `fetch(wasm)`（流式进度 + `compileStreaming`）、`import(nsh.js)` 与单飞 `/api/auth/refresh` 探测，未登录（401/无痕）1 RTT 内直出 1:1 HTML/CSS 登录/注册/找回密码页，已登录直出工作区骨架屏，认证成功后通过内存临时 `window.__micaPreAuth` 零 `localStorage` 秘密交接给 Rust 跳过重复刷新；③ [nginx.conf](../../deploy/nginx.conf) 对带 `?v=<sha256>` 哈希的 `.js`/`.wasm` 启用 `public, max-age=31536000, immutable` 强缓存（入口 `index.html` 保持 `no-cache`）并同步双份 nginx CSP sha256 哈希。
- **2026-11-28（`e2e/web_e2e.mjs` 补齐公开分享/工作区设置黑盒测试）**：在 `[1/10]` 补登录页 `#ml-main` SVG 渐变自含校验，新增 `[10/10]` 覆盖云端公开分享开启→未鉴权访问 `/s/{token}` 200→关闭→404 撤销与工作区设置弹窗验证。
- **2026-11-28（工作区切换菜单底部导入区折叠与去括号排版优化）**：将工作区下拉菜单底部的常驻 3 行导入区改为默认折叠的「导入工作区」同级行（`ws-import-toggle` + 图标 + 右侧箭头），点击就地展开两行单行紧凑子项（`ws-import-zip` / `ws-import-notion`），去掉主标题中的冗长括号说明，将 `Mica / Markdown` 与 `Markdown & CSV` 作为右侧浅灰格式标签展示，并补齐 `app_flows` 断言。
- **2026-11-28（账号菜单「切换环境」限高滚动与文案精简）**：为「切换环境」快速切换列表接入 `140px`（约 4 项）`max_h` 内部滚动容器并将当前活跃云端置顶，防止多服务器撑高甚至溢出窗口；将底部重复入口「切换服务器 / 本地库…」精简为「管理服务器…」，并补齐单元测试与 `app_flows` 断言。
- **2026-11-28（Web 切换工作区、工作区浮层菜单与头像全量恢复）**：① 修复 Web Cookie-only 会话在 `require_auth` 误判未登录及同包缓存覆盖导致切换云端工作区空白，并严格以页面真实父文件夹链推导面包屑；② 将工作区切换器行内 `⋯` 动作菜单迁移至顶层 `overlay()` 浮层（Web 隐藏本地文件夹导入），不再挤压遮挡下方工作区列表；③ 接入账号头像字段、头像上传/移除与 `4` 处一致展示（左侧栏底栏、账号菜单卡片、设置账户页、工作区成员列表），并将设置页资料/改密/注销、PAT 令牌与云端 AI 配置绑定真实云端 API。
- **2026-11-30**：文档和侧栏的 WebSocket 收到服务端关闭码 `4401`（令牌过期）后，与握手 HTTP 401 走同一单飞刷新流程。移除工作区成员的关闭码 `4403`、网络断开、URL 中的数字，以及 AI 提供商在错误正文中报告的 401，均保留当前账号会话。
- **2026-12-03**　修复桌面从缓存恢复时，实时连接抢在凭据就绪前启动、旧请求的 401 使新会话退出的问题。令牌轮换统一在成功时写回，图片、分享、转移和设置请求完成时只更新各自的业务结果。
- **2026-12-12（一期「可选端到端加密工作区 `e2ee_v1`」M1–M5 全栈落地）**：新增纯 Rust `crates/mica-crypto` 密码学内核（`XChaCha20-Poly1305` + `Argon2id` + `HKDF-SHA256` + `X25519 + ML-KEM-768` 混合配对 + `MCEF` 分块文件加密）、DB 迁移 `0043_e2ee_workspaces.sql`（含 `encryption_mode` 不可变与明文/分享/邀请拦截触发器）、服务端 `/api/workspaces/e2ee` / `/api/e2ee/pairings` / WS `e2ee.*` 密文通道与 CAS 压实、fail-closed E2EE Blob GC 与加密附件元数据抹除、L2 `E2eeSyncEngine` / `E2eeKeyManager` / `E2eeVaultBridge` 本地纯密文缓存与内存解密搜索，以及 L3 创建向导（强制恢复码确认）、锁定门禁（恢复码 + 6 位 SAS 配对 + Web 禁解锁拦截）、设备授权弹窗与工作区设置安全区。
- **2026-12-13（E2EE 解密导出、恢复码 `.txt` 下载、云端重载修复与 Web E2E `[12]`）**：① `E2eeVaultBridge::export_workspace_decrypted` 与 `app_transfer_io` 支持对已解锁加密工作区在内存中解密后导出 Markdown/JSON/ZIP（带明文提示），未解锁时 fail-closed 拦截并提示先解锁；② 创建向导第一步新增「下载恢复码 (.txt)」一键本地备份；③ 修复云端创建加密工作区竞态（先完成 `POST /api/workspaces/e2ee` 再切换）、重载后 `cloud_sync::apply_bootstrap` 自动注册服务端 `e2ee_v1` 工作区元数据，以及恢复码解锁后同步解密工作区真名与 `allow_web_unlock` 策略；④ 新增 `e2e/e2ee_workspace.mjs` 并接入 `e2e/web_e2e.mjs` 场景 `[12]` 覆盖端到端加密工作区创建→刷新锁定→恢复码解锁→禁 Web 解锁拦截完整浏览器生命周期。
- **2026-12-13（桌面端 OS 系统钥匙串「记住解锁状态」与 E2EE 二期深化）**：① 新增 `crates/mica-client/src/e2ee_keychain.rs` 接入原生 OS 系统钥匙串（Windows 凭据管理器 `CredWriteW`/`CredEnumerateW`/`CredDeleteW`、macOS 钥匙串 `security -i`、Linux Secret Service `secret-tool` 与无头 `0600` 回退），自动迁移并清除旧明文 `e2ee_keystore.json`；桌面端解锁门禁与工作区设置新增「记住解锁状态」开关（Web 端严格隐藏且仅驻留内存）；② 服务端 `/files/complete` 支持密文上传绑定客户端 `file_id`（匹配 `MCEF` AAD）并新增鉴权接口 `GET /api/workspaces/{ws}/files/{file_id}/encrypted-blob`，L3 `image_blocks.rs` 端到端打通加密工作区图片 `MCEF` 加密上传、替换、外链本地拉取加密、CAS 仅落密文与内存解密渲染（锁定自动清空内存图片缓存）；③ 补齐跨设备混合抗量子配对（`X25519 + ML-KEM-768`）实时 2s 轮询自动解锁与待授权列表自动拉取/刷新、轮换恢复码 `.txt` 下载与不锁工作区的恢复码离线校验。
- **2026-12-13（L3 壳层 E2EE 目录树/文档/搜索/版本历史全链路密文读写闭环）**：① `cloud_sync.rs` 与 `e2ee_runtime.rs` 全面接入 `create_e2ee_document`/`create_e2ee_folder`/`update_e2ee_view`、`E2eeVaultBridge` 密文落盘与 `hydrate_views_in_memory` 内存解密（解锁后自动重水合侧栏真名并打开加密文档，跳过明文 `GET/PATCH /markdown`）；② `DocSyncController` 接入 `E2eeSyncEngine` 实现 `e2ee.*` 实时密文 WS 同步、自动压实与 `🔒 已加密同步` 徽标；③ `app_overlays.rs` 在加密工作区禁用云端 `/search` 并切至 `E2eeVaultBridge::search_workspace_local` 内存解密搜索；④ `e2ee_runtime.rs` 接入加密版本检查点（`e2ee/versions`）与密文白板加解密桥接，并同步扩展 `e2e/e2ee_workspace.mjs` 场景 `[12]` 验证加密页面创建、密文标题与刷新解锁还原。
- **2026-12-13（E2EE 三期多人加密协作与密钥轮换）**：① `crates/mica-crypto/src/member_keys.rs` 新增每用户长期混合后量子身份密钥对（`X25519 + ML-KEM-768`）、每成员 `WMK` 密钥包裹（AAD 绑定 `workspace_id + recipient_user_id + key_epoch`）与原子 `key_epoch + 1` 轮换封装；② 新增迁移 `migrations/0044_e2ee_multi_member.sql` 解除一期单成员与邀请限制（同时保留全部明文拒写触发器），新增 `user_e2ee_identities` / `e2ee_member_key_wraps` 与移除成员自动清理包裹并置 `e2ee_rotation_required = true` 触发器；③ 服务端新增身份公钥、成员密钥状态、分发密钥包裹、拉取个人多代际包裹与 `POST .../e2ee/rotate-epoch` 原子轮换接口，放开已授权协作者的密文读写/WS 同步；④ `E2eeKeyManager` 升级为多代际密钥环（写侧始终用最新 `key_epoch`，读侧按信封头 `key_epoch` 自动匹配历史密钥），并在设置面板提供成员密钥状态与一键移除并轮换 `Epoch + 1`。
- **2026-12-13（E2EE 三期自动身份钥匙串持久化、免恢复码自动解锁与双账号 Postgres 集成测试）**：① `E2eeKeyManager::ensure_member_identity` 自动生成并持久化每账号长期混合后量子身份私钥——通过操作系统钥匙串存放 32 字节 `IdentitySealKey`（规避 Windows Credential Manager 2560B 上限）+ 本地 `0600` 密文文件封装完整私钥（Web `wasm32` 保持纯内存不落盘）；② 云端登录/启动与切换锁定 `e2ee_v1` 工作区时，`CloudSessionHandles::ensure_e2ee_identity_and_auto_unlock` 自动上传身份公钥并拉取 `GET /api/workspaces/{ws}/e2ee/my-wraps` 静默解锁，受邀协作者无需持有拥有者恢复码；③ 补齐双账号（Alice + Bob）真实 Postgres 16 端到端集成测试 `e2ee_pg_two_account_full_collab_unlock_and_revocation_rotation`，覆盖身份注册、成员包裹分发、免恢复码解锁、密文版本写入、移除成员并原子轮换 `Epoch 1 → 2` 以及被移除成员的权限与密码学双重隔离验证。
- **2026-12-13（E2EE 协作体验打磨：无公钥协作者引导与工作区顶部待轮换密钥横幅）**：① 在 `e2ee_views.rs` 多人加密协作面板中，对尚未注册混合后量子身份公钥的协作者展示清晰提示卡（`e2ee-missing-identity-hint`）与一键「复制激活提醒」按钮（`e2ee-member-copy-invite-hint-*`），快速通知对方打开最新版客户端激活身份；② 新增工作区顶部「待轮换密钥」提醒横幅（`e2ee-workspace-rotation-banner`），当已解锁 `e2ee_v1` 工作区存在 `e2ee_rotation_required = true`（如成员被移除后）时自动在主工作区顶部浮现，支持一键执行 `Epoch + 1` 轮换或直达成员密钥设置面板，并在登录后主动拉取成员状态驱动横幅展示。
- **2026-12-13（全栈浏览器黑盒 E2E 实跑收口 & E2EE AI 问答零知识硬拦截）**：实跑 `e2e/web_e2e.mjs` 13 项真实 Chromium 场景全绿，将 `CAP-14-05`（工作区设置）与 `CAP-14-06`/`07`（公开分享 `/s/{token}`）由 `🟡` 升级为 `✅`；并在 `e2e/e2ee_workspace.mjs`（`[12]`）与 `app_flows::e2ee_flows` 双重验证 `e2ee_v1` 工作区严禁向云端 AI 发出任何 `/api/ai` 明文请求。
- **2026-12-13（云端跨页后台属性持久回写 + 公开分享页 `/s/{token}` 升级 + 多人协作通知与动态流）**：① 补齐数据库表格/看板/分屏/独立窗口编辑「非当前打开云端页面」属性时的后台持久化（`e2ee_runtime::persist_background_doc_to_cloud`：明文工作区走 `save_document_markdown`，`e2ee_v1` 加密工作区走新增的 `POST /api/workspaces/{ws}/documents/{doc}/e2ee/updates` 幂等 `MCE1` 密文写入并广播给房间在线协作者）；② 新增迁移 `migrations/0045_folder_shares_and_collab_notifications.sql`（含 `folder_shares` + `trg_no_folder_shares_in_e2ee` 触发器、`workspace_notifications`、`workspace_activities`），公开分享 `/s/{token}` 单页新增右侧吸顶大纲（`aside.mica-toc` + `id="sec-N"` 锚点），新增文件夹公开分享（`GET/POST/DELETE .../views/{vid}/share`、侧栏文件夹右键「公开分享文件夹…」），支持左侧只读目录树（严格子树边界隔离防越权）、卡片↔只读数据库表视图（`?view=db&status=...&tag=...`）及子页右侧大纲，全程在 `SAFE_HTML_CSP` 零内联脚本下运行；③ 新增多人协作通知与动态流（`GET/POST .../notifications`、`GET .../activity`、评论/回复 `@成员` 自动解析与 L3 评论框 `@成员` 补全、侧栏未读红点角标与通知/动态双标签弹窗），并对 `e2ee_v1` 工作区严格禁止明文标题与评论落库；已通过真实 Postgres 16 集成测试（`collab_and_share_pg_tests` + 全量 `mica-api-server` 397/397）、`mica-client` 104/104 与 `mica_rust` 单元测试 + `app_flows` 96/96 验证。
- **2026-12-22（退出登录、端到端加密同步与后台编辑修复）**：① 桌面端「退出登录」真正吊销会话并清除凭据与内存密钥，与「切换环境」分开（回归：`restore_tests::signing_out_revokes_the_session_while_switching_to_local_keeps_it`）；② 加密文档 WebSocket 补上 `e2ee=1`，同步引擎支持多代密钥、轮换后重新封装未确认编辑、离线编辑补传与压实前追平；③ 服务端加密写入校验写权限与事务内 `key_epoch`；④ 未打开页面的属性与待办编辑改为只发送该项变更（见 `CAP-12-04`）；⑤ `e2e/e2ee_workspace.mjs` 增加正文密文同步与刷新后读回。
- **2026-12-22（加密工作区密钥：历史可读、可信配对与稳定身份）**：四步一次完成——① 密钥链（迁移 `0046` `e2ee_epoch_links`）；② 配对核验码改为先承诺后公开；③ 账号身份 `durable` 规则、成员安全码与授权标记；④ 账号加密备份码。旧客户端的配对与轮换返回 `client_upgrade_required`。界面联调另修复锁定时打开的页面解锁后空白。设计与已知限制见 [e2ee-key-continuity.md](../features/e2ee-key-continuity.md)。
- **2026-12-23（「移动到工作区」点了没反应）**：弹窗高度上限为窗口的 88%，内容区却固定最高 620px 且不收缩，窗口不够高时底部按钮被裁到弹窗外，点不到「移动」。改为只有内容区随窗口收缩并滚动；同时，未选目标工作区时给出提示，错误信息移到按钮上方。
- **2026-12-23（审计遗留四项）**：① 加密页面的所有写入都登记整页图片，服务端水位不再越过未登记的写入；迁移 `0047` 把已有水位退回到最近一次完整核对处，用新版客户端打开页面即自动补齐，补齐前该工作区暂停清理图片（回归：`ws_pg_tests::an_undeclared_update_holds_gc_back_until_the_page_is_declared_in_full`、`mica_sync::e2ee` 与 `e2e/e2ee_workspace.mjs`）；② 切换环境时清除其他账号在内存中的加密密钥，未发出的加密编辑先封装并保存（回归：`restore_tests::only_the_account_in_use_keeps_its_encryption_keys_in_memory`）；③ 文件夹分享首页改读派生列 `document_yrs_base.front_matter`；④ `batch-create` 覆盖或追加已有页面时与新建页面同一事务，任一项失败则全部不生效。
- **2026-12-23（加密工作区写明不支持邀请成员，`CAP-14-05`）**：服务端一直拒绝向加密工作区邀请成员，界面却写着「支持按成员分发密钥」「多人加密协作」。改为写明暂不支持；需要多人协作时再开放。退出登录仍保留用户选择「记住」的钥匙串密钥，这是有意的：重新登录后不必再输恢复码。
- **2026-12-23（手机宽度下的锁定页与弹窗）**：加密工作区锁定页的卡片比屏幕宽，又盖住了侧栏按钮，手机上没法切到别的工作区；版本历史左栏被压成一条，改为上下排列；重命名弹窗略宽于屏幕。均已修复（回归：`e2e/short_window_menus.mjs`、`e2e/e2ee_workspace.mjs`）。
- **2026-12-24（删除加密独立白板与 REST 压实接口）**：两者从未有客户端调用。白板只作为页面里的内嵌块存在，随正文加密；压实只走 WebSocket `e2ee.compact`。迁移 0049 删除一直为空的 `e2ee_workspace_boards` 表。
- **2026-12-24（超大页面反复断线）**：服务器单条消息上限 4 MiB，超过就断开；客户端重连后又重发同一条，于是每几秒断一次。加密页面约 3 MB 以上的压实快照、一次几 MB 的粘贴、普通页面合并发送的离线积压都会触发。现在发送前按 `MAX_FRAME_PAYLOAD_BYTES` 检查：压实放弃、页面照常同步；过大的编辑留在本机，页头图标改为警示并说明原因；撤销后重开页面即恢复（回归：`a_page_too_large_for_one_frame_is_never_offered_as_a_snapshot`、`an_edit_too_large_for_one_frame_*`、`undoing_an_edit_too_large_to_send_lets_the_page_sync_again`）。
- **2026-12-26（远程 MCP v2 + 公开分享增强 + TOTP 2FA 与活跃设备管理 + 公众号带排版复制，`CAP-14-06`/`07`/`08`）**：① 迁移 `0051_mcp_transfers_and_oauth.sql` 新增 15 分钟单文件预签名上传/下载票据（`POST .../mcp-upload-ticket` / `PUT /api/public/mcp-uploads/{token}` / `POST .../mcp-download-ticket` / `GET /api/public/mcp-downloads/{token}`，绑定精确字节数与 MIME、下载实时复核源 PAT/OAuth 吊销与工作区范围、拒绝 `e2ee_v1`，MCP 新增 `mica_create_upload_url` & `mica_create_download_url`）、PAT 原地编辑 `PATCH /api/auth/tokens/{id}`（不轮换密钥即可调整名称/读写权限/工作区白名单）与轻量 MCP OAuth 2.1（PKCE S256 + RFC 8414/9728 发现 + 零内联脚本授权页 + `mica_oat_` 接入 `/mcp`）；② 迁移 `0052_share_enhancements.sql` 为单页/文件夹公开分享补齐自定义短链 `/s/{slug}`、Argon2 访问密码（`POST /s/{id}` 限流解锁 + `HttpOnly` HMAC Cookie）、自动过期（`410 Gone`）与 `/s/{id}.md` 原文 Markdown 直链；③ 迁移 `0053_totp_and_sessions.sql` 新增纯 Rust RFC 6238 TOTP 2FA（含 8 组一次性恢复码与 `POST /api/auth/login/totp`）及按 `refresh_tokens.family_id` 聚合的「已登录设备」查看与一键远程下线；④ `md-core` 新增 `HtmlProfile::Publish` 内联 CSS 渲染与页面 `⋯ → 复制为公众号 / 博客排版`（同时写入 `CF_HTML` 与 Markdown 纯文本兜底），并新增后端/客户端查询与渲染预算回归测试。
- **2026-12-26（同域内置 Streamable HTTP `POST /mcp`、按工作区限权 PAT 与工作区附件引用反查，`CAP-14-05`/`07`）**：① 迁移 `0050_api_token_workspace_scopes.sql` 为 `api_tokens` 新增可选 `workspace_ids UUID[]` 白名单，由 `auth::scope_guard` 与列表/搜索/路径解析/跨工作区移动统一强制执行；② 服务端在主端口挂载无状态 `POST /mcp`（受 `MICA_MCP_HTTP_ENABLED` 与 `Origin` 校验保护、仅认 Bearer PAT、禁用服务端本地 `file_path` 上传，不启用 `rmcp` HTTP transport 特性，同步更新 `deploy/nginx*.conf` 与 Compose 白名单），设置页「API 令牌」支持勾选限定工作区并一键复制 HTTP MCP 配置；③ 新增 `GET /api/workspaces/{ws}/files` 返回附件清单与引用页面列表（兼容明文与 `e2ee_v1`），`DELETE` 对仍被引用的文件默认返回 `409 Conflict`（除非显式 `?force=true`），并在工作区设置弹窗提供「附件与引用反查」视图。
