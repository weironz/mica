# mica-mcp-server — 架构与设计说明

这份文档记录 Mica MCP 服务的架构取舍、安全边界与性能机制。**日常接入与客户端配置请直接阅读 [mcp-connect.md](mcp-connect.md)**。

`crates/mcp-server` 是一个薄代理库，将 Mica REST API 封装为 **46 个**标准 [MCP](https://modelcontextprotocol.io) 工具。它自身不直连数据库或对象存储，所有读写、权限与树规则仍由服务端 API 统一判定；它也不承担备份职责（见文末 [外部备份](#外部备份)）。

## 1. 双传输架构：本机 stdio + 服务端内置 Streamable HTTP

同一套 `MicaMcp` 工具路由同时支撑两种运行形态，工具集合、schema 与 `instructions` 100% 一致：

1. **本机 stdio（`mica-cli mcp`）**
   - `crates/mcp-server` 作为库静态编入 `mica-cli`，每个平台只发布一个二进制（无独立 `mica-mcp` 可执行文件）。
   - `allow_local_files = true`：允许 `mica_add_image(file_path=…)` 读取调用者本机磁盘图片并去重上传。
   - 通过 CLI 配置链解析地址与令牌（`MICA_API_BASE_URL` / `MICA_SERVER`、`MICA_PAT` 或 `mica-cli auth login`），`--read-only` / `MICA_MCP_READ_ONLY=1` 在调用时拒绝全部写工具。
2. **服务端同域内置 Streamable HTTP（`POST /mcp`）**
   - 挂载在 `api-server` 主端口（[crates/api-server/src/routes/mcp.rs](../../crates/api-server/src/routes/mcp.rs) + [crates/mcp-server/src/http_rpc.rs](../../crates/mcp-server/src/http_rpc.rs)），无需额外 sidecar，也不启用 `rmcp` 的 HTTP transport 依赖树。
   - **无状态单请求分发**：每次 `POST /mcp`（请求体上限 `2 MiB`）通过一对 `64 KiB` 内存 `tokio::io::duplex` 喂给 `rmcp` 会话并由 RAII `AbortOnDrop` 守卫包裹（客户端断连即刻取消后台任务）；非 `POST` 方法返回 `405 Method Not Allowed`。
   - **进程级共享资源**：`SHARED_HTTP_CLIENT`（`LazyLock<reqwest::Client>`，10s 建连、120s 总超时、25s 空闲池回收、`tcp_nodelay`、幂等 GET 传输层重试）与 `SHARED_TOOL_ROUTER`（`LazyLock<ToolRouter<MicaMcp>>`）全局初始化一次并廉价 `.clone()` 复用，避免每次请求重建 TLS 后端与路由表。
   - **回环调用与公开域名分离**：`MicaMcp::new_http(internal_base, public_base, …)` 将内部 REST 调回 `127.0.0.1:<port>`，同时用 `MICA_APP_BASE_URL` 生成用户可见的 `/s/{token}` 分享链接与预签名票据 URL。
   - **纵深防护**：
     - 由环境变量 `MICA_MCP_HTTP_ENABLED` 显式开关（关闭时返回 `404`）；
     - 校验浏览器 `Origin` 防 DNS rebinding（无 `Origin` 的非浏览器 MCP 客户端放行）；
     - 仅接受 `Authorization: Bearer mica_pat_…`（PAT）或 `mica_oat_…`（MCP OAuth 访问令牌），**拒绝浏览器会话 Cookie**；
     - 强制 `allow_local_files = false`，杜绝远程调用读取服务器本地文件；
     - 独立每 IP 高突发令牌桶限流 + 有界并发信号量（`rate_limit::mcp_throttled`）。

### 远程认证与文件传输扩展

- **按工作区限权 PAT（迁移 `0050`）**：`api_tokens.workspace_ids UUID[]` 白名单由 `auth::scope_guard` 与列表/搜索/路径解析/跨工作区移动统一强制执行；`PATCH /api/auth/tokens/{id}` 支持不轮换密钥原地编辑名称、读写权限与工作区白名单。
- **轻量 MCP OAuth 2.1（迁移 `0051`，[mcp_oauth.rs](../../crates/api-server/src/routes/mcp_oauth.rs)）**：
  - `GET /.well-known/oauth-protected-resource`（含 `/mcp` 路径别名，RFC 9728）与 `GET /.well-known/oauth-authorization-server`（RFC 8414）；
  - `POST /oauth/register`（RFC 7591 无状态动态客户端注册，带限流与严格 `redirect_uris` 校验，签发 `mica_cid_…`，避免匿名注册撑爆库表）；
  - `PKCE S256`（兼容 `none` / `client_secret_post` / `client_secret_basic`），授权页 `/oauth/authorize` 在严格 CSP 零内联脚本下运行，未登录时就地经 `POST /oauth/login` 完成邮箱密码/TOTP 登录并 `303` 返回授权页，允许用户逐项勾选工作区与读写权限；
  - `refresh_token` 30 天滑动轮换 + `POST /oauth/revoke`（RFC 7009）；回调地址仅放行 `https://` 或 loopback `http://`。
- **单文件预签名上传/下载票据（迁移 `0051`，[mcp_transfer.rs](../../crates/api-server/src/routes/mcp_transfer.rs)）**：
  - `mica_create_upload_url` → `PUT /api/public/mcp-uploads/{token}`（15 分钟一次性、绑定精确字节数与 MIME、内容哈希去重）；
  - `mica_create_download_url` → `GET /api/public/mcp-downloads/{token}`（15 分钟票据，下载时实时复核源 PAT/OAuth 是否被吊销及工作区权限是否变更）；
  - 严禁用于 `e2ee_v1` 端到端加密工作区（零知识硬拦截）。

## 2. 核心设计取舍

- **单一能力面**：全部能力经由 Mica REST API，MCP 层只负责工具 schema、性能缓存、参数校验与安全门控。
- **Markdown 进、Markdown 出**：写侧提交 Markdown，由服务端推导块/CRDT 操作（`import_markdown` → `apply_document_operations`），避免模型拼装脆弱的底层块 JSON。
- **按需定位 + 局部改写**：
  - `mica_resolve_path` 一步解析 `workspace/folder/page`；
  - `mica_get_outline` / `mica_read_document(include_seq=true)` 提供标题结构、块 ID 与 `seq`；
  - `mica_update_document` 支持 `append` / `insert_at` / `replace_section` / `delete_section` / `replace_block` / `find_replace` / `delete` / `set_properties` / `replace_all`，并与 `mica_apply_edits`、`mica_set_properties` 一同支持 `dry_run: true`。
- **强一致热缓存（stdio 长驻会话）**：
  - 按 `document_id` 缓存完整 Markdown（有界 LRU），并维护重列表接口（如 `GET /views`）的 `If-None-Match` / `304` 条件请求缓存与单次探测的 `find_replace` v2 能力缓存；
  - 任何**已发出**的可能变更请求无论成功与否都立即失效对应缓存（写请求绝不自动重试，防止重复写入）；读取响应体失败作为工具错误且不缓存。
- **代码围栏感知的分段读取**：`mica_read_document(section=…)` 用围栏状态机扫描 Markdown（反引号/波浪线、超长围栏、引用前缀），代码块内的 `#` 不会被误判为标题边界。

## 3. 工具清单（46 个）

权威清单由 [crates/mcp-server/src/tools_tests.rs](../../crates/mcp-server/src/tools_tests.rs) 中的 `the_manifest_is_exactly_these_44_tools`（及 `read_only_hints_flag_exactly_the_read_tools`、`destructive_hints_flag_exactly_the_content_discarding_tools`）在 `cargo test` 期间锁定（历史测试名沿用 `44`，实际断言集合为全部 46 个工具）。模型真正阅读的是 `get_info` 下发的 `instructions` 与各工具描述。

| 模块 | 工具 |
| --- | --- |
| Read（`tools_read.rs`，9 个，均标 `readOnlyHint`） | `mica_list_workspaces`、`mica_list_pages`、`mica_search`（跨工作区标题/文件夹/正文）、`mica_resolve_path`、`mica_read_document`（行窗口/章节/`include_seq`）、`mica_read_documents`（批量正文或 `mode="outline"`）、`mica_get_outline`、`mica_get_backlinks`、`mica_get_graph` |
| Write & Transfer（`tools_write.rs`，10 个） | `mica_create_document`（支持 `path`/`create_parents`/`on_conflict`）、`mica_create_documents`（批量建页）、`mica_create_workspace`、`mica_update_document`、`mica_apply_edits`（单事务原子批量编辑）、`mica_set_properties`、`mica_add_image`、`mica_read_image`、`mica_create_upload_url`、`mica_create_download_url` |
| Organize（`tools_organize.rs`，11 个） | `mica_move_document`、`mica_transfer_view`、`mica_clone_document`、`mica_reorder`、`mica_rename`、`mica_create_folder`、`mica_list_trash`、`mica_restore_view`、`mica_list_versions`、`mica_create_version`、`mica_restore_version` |
| Bin & Bulk（`tools_trash.rs`，7 个） | `mica_trash_view`、`mica_trash_views`、`mica_restore_views`、`mica_move_views`、`mica_empty_trash`、`mica_purge_view`、`mica_purge_views` |
| Admin（`tools_admin.rs`，4 个） | `mica_delete_workspace`、`mica_share`、`mica_unshare`、`mica_export_workspace` |
| Collaboration（`tools_collab.rs`，5 个） | `mica_list_comments`、`mica_delete_comment`、`mica_list_members`、`mica_remove_member`、`mica_delete_file` |

所有可能丢弃内容的工具均带 `destructiveHint`，所有永久删除均强制 `confirm: true`。

### 删除与破坏性操作链（均须 `confirm: true`）

| 想做什么 | 工具 | 可恢复？ |
| --- | --- | --- |
| 删一个 / 一批页面 | `mica_trash_view` / `mica_trash_views` | ✅ 进回收站 |
| 恢复 | `mica_restore_view` / `mica_restore_views` | — |
| 永久删一个 | `mica_purge_view` | ❌ |
| **永久删一批** | **`mica_purge_views`** | ❌ |
| 清空回收站 | `mica_empty_trash` | ❌ |
| **删掉整个工作区** | **`mica_delete_workspace`** | ❌ **无工作区回收站** |
| 删评论 / 移成员 / 删文件 | `mica_delete_comment` / `mica_remove_member` / `mica_delete_file` | ❌（成员可重邀） |

两条重要安全边界：
- **`mica_purge_views` 只作用于已在回收站里的条目**，仍在活跃目录中的原样返回在 `skipped` 中，防止一次批量调用误抹从未进入回收站的文档。
- **`mica_delete_workspace` 必须同时提供 `confirm: true` 与精确匹配的 `expect_name`**，防止写错 UUID 误毁整个工作区。
- **`mica_delete_file`**：服务端默认拒绝删除仍被引用的文件（返回 `409 Conflict`），无人引用的孤儿文件会由 `blob_gc` 自动回收，因此文档提示模型优先从页面移除链接而非直接删文件。

### 局部编辑与事务语义

- `find_replace` 在单块或单表格单元格的可见文本上执行，利用 UTF-16 范围调整保留未修改的内联标记；`replace` 默认解析内联 Markdown，`replacement_format: "plain_text"` 选择字面替换；代码块与块级公式保持字面；`unique` 在 API 写锁内校验。
- `mica_apply_edits` 在服务端**单事务内原子提交**全部操作（全部生效或全部回滚），并返回每步操作涉及的块 ID、最新 `seq` 与 `last_block_id`。

## 4. 外部备份

备份刻意不是 Mica 或 MCP 的内置功能——`mica-mcp-server` 只是无存储薄代理。生产与个人数据备份请配合导出工具与外部备份方案，详见 **[backup.md](../ops/backup.md)**。
