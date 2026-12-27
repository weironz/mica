# 把 Mica 接入 AI Agent（MCP 快速设置指南）

Mica 通过 [MCP](https://modelcontextprotocol.io) 向 AI Agent 暴露 **46 个工具**：跨工作区搜索、路径直达、分段/大纲读取、批量建页、原子局部改写、属性更新、知识图谱、版本与回收站，以及图片/附件上传下载。

- **官方服务地址**：`https://mica.cloudcele.com`（自建实例换成你自己的域名）。
- **两种接入方式**（共用完全相同的 46 个工具，按宿主环境选其一）：
  1. **远程 Streamable HTTP（`https://mica.cloudcele.com/mcp`，推荐）**：**无需安装 `mica-cli`**，支持云端会话（Antigravity 云端会话、ChatGPT / Claude 远程连接器等）与本地 IDE/CLI；支持 **按工作区限权 PAT** 或 **OAuth 2.1（PKCE S256）**。
  2. **本机 stdio（`mica-cli mcp`）**：需要把本机磁盘文件直接传给 `mica_add_image(file_path=…)`，或希望复用本机 `mica-cli auth login` 不在配置文件里落盘令牌时使用。

设计取舍与安全边界见 [mcp-server.md](mcp-server.md)；不需要 MCP 的脚本场景可直接调 [HTTP API](api.md) 或 [mica-cli](cli.md)。

---

## 0. 选型速查（给 AI Agent / 人类 10 秒决策）

| 使用场景 | 推荐方式 | 认证方式 | 备注 |
| --- | --- | --- | --- |
| **Antigravity 云端会话 / 后台 Agent** | 远程 HTTP `POST /mcp` | 按工作区限权 PAT（`Authorization: Bearer`） | 最稳，无 OAuth 回调/超时断连 |
| **Antigravity 桌面/CLI、Claude Code、Cursor、Codex、VS Code** | 远程 HTTP（零安装）或本机 stdio | PAT（远程）或 `auth login`（本地） | 本地需 `file_path` 传图时选 stdio |
| **支持 MCP OAuth 自动发现的网页端客户端** | 远程 HTTP `POST /mcp` | OAuth 2.1（PKCE S256，公共客户端无 `clientSecret`） | 填 `https://mica.cloudcele.com/mcp` 自动发现 |
| **只读问答 / 检索 Agent** | 远程 HTTP 或本机 stdio | 仅勾选 `read` 权限的 PAT（stdio 可另加 `--read-only`） | 写工具在服务端与代理侧双重拦截 |

---

## 1. 方案 A：远程 Streamable HTTP（推荐，零安装）

### 第一步：签发按工作区限权的 PAT

在 Mica 网页端或桌面端打开 **设置 → 账户 → API 令牌 → 创建令牌**：

- 勾选权限：`read`（只读）或 `read + write`（读写）；
- **勾选允许访问的工作区**（推荐最小权限隔离；后续可直接在原令牌上原地修改名称、权限与工作区白名单，无需更换密钥）；
- 复制一次性显示的 `mica_pat_…`（也可以在「API 令牌」页直接一键复制 HTTP MCP 配置）。

> 也可以用 CLI 创建：`mica-cli auth token create --name my-agent --scope read --scope write`。

### 第二步：按客户端复制配置

接好后让 Agent 调一次 `mica_list_workspaces`，返回勾选的工作区列表即连通。

**Antigravity（云端会话 / App / IDE / CLI — `mcp_config.json`）**

> Antigravity 远程 MCP 必须使用 **`serverUrl`** 字段（不要用旧字段 `url` / `httpUrl`）。

```json
{
  "mcpServers": {
    "mica": {
      "serverUrl": "https://mica.cloudcele.com/mcp",
      "headers": {
        "Authorization": "Bearer mica_pat_…"
      }
    }
  }
}
```

**Claude Code**

```bash
claude mcp add --transport http --scope user mica https://mica.cloudcele.com/mcp \
  --header "Authorization: Bearer mica_pat_…"
```

`--scope user` 不要省：Windows 上默认项目级配置容易因路径斜杠方向不一致而加载不到。

**Cursor / Windsurf / Cline（`mcpServers` JSON）**

```json
{
  "mcpServers": {
    "mica": {
      "url": "https://mica.cloudcele.com/mcp",
      "headers": {
        "Authorization": "Bearer mica_pat_…"
      }
    }
  }
}
```

**VS Code（GitHub Copilot — `mcp.json`）**

```json
{
  "servers": {
    "mica": {
      "type": "http",
      "url": "https://mica.cloudcele.com/mcp",
      "headers": {
        "Authorization": "Bearer mica_pat_…"
      }
    }
  }
}
```

**Codex CLI（`~/.codex/config.toml`）**

```toml
[mcp_servers.mica]
url = "https://mica.cloudcele.com/mcp"
http_headers = { Authorization = "Bearer mica_pat_…" }
```

**支持 OAuth 2.1 自动发现的远程客户端（如 Gemini Connected Apps / ChatGPT / Claude Web 等）**

直接填写 MCP 端点 `https://mica.cloudcele.com/mcp`，客户端会自动发现并完成动态注册：
- `GET /.well-known/oauth-protected-resource` 与 `/.well-known/oauth-protected-resource/mcp`（RFC 9728）
- `GET /.well-known/oauth-authorization-server`（RFC 8414）
- `POST /oauth/register`（RFC 7591 无状态动态客户端注册，无需手动填 Client ID / Client secret）
- 授权页 `/oauth/authorize`（零内联脚本；未登录时就地展示登录表单并在登录/两步验证后自动跳回授权确认页，不会把完整 Mica 应用嵌进授权弹窗；支持逐个勾选授权工作区）
- 令牌端点 `/oauth/token`（`PKCE S256`，同时兼容 `none`、`client_secret_post` 与 `Authorization: Basic`，`refresh_token` 30 天滑动轮换）与吊销端点 `/oauth/revoke`

> 回调地址要求：`https://…` 或本机回环 `http://127.0.0.1` / `http://localhost` / `http://[::1]`（不含 `#fragment`）。

**自建实例开启远程 `/mcp`**：服务端通过环境变量 `MICA_MCP_HTTP_ENABLED=1` 开启（Compose 已显式透传，`deploy/nginx.conf` 已转发 `/mcp`、`/.well-known/oauth-*`、`/oauth/*` 与 `/api/public/mcp-{uploads,downloads}/*`）。

---

## 2. 方案 B：本机 stdio（`mica-cli mcp`）

适合**需要直接上传本机磁盘图片（`mica_add_image(file_path=…)`）**，或**希望配置文件不落盘任何令牌**的本机开发环境。

### ① 安装 `mica-cli`（详见 [cli.md](cli.md)）

```bash
# macOS / Linux
curl -fsSL https://raw.githubusercontent.com/weironz/mica/main/install.sh | sh
# Windows PowerShell
irm https://raw.githubusercontent.com/weironz/mica/main/install.ps1 | iex
```

### ② 登录（推荐）或创建令牌

```bash
mica-cli auth login --server https://mica.cloudcele.com --email you@example.com
# 如需在无登录态环境通过环境变量注入：
mica-cli auth token create --name my-agent --scope read --scope write
```

在已经 `auth login` 过的机器上，`MICA_API_BASE_URL` 和 `MICA_PAT` 两个环境变量都可以省掉，配置文件里不存任何令牌。

### ③ 在客户端里登记

| 项 | 值 |
| --- | --- |
| 命令 | `mica-cli` 的**绝对路径**（`which mica-cli` / `where mica-cli`） |
| 参数 | `mcp`（只读接入用 `mcp --read-only`） |
| `MICA_API_BASE_URL`（可选） | `https://mica.cloudcele.com` |
| `MICA_PAT`（可选） | `mica_pat_…` |

**Claude Code**

```bash
claude mcp add --scope user mica -- /path/to/mica-cli mcp
# 显式传入地址和令牌：
claude mcp add --scope user mica \
  -e MICA_API_BASE_URL=https://mica.cloudcele.com -e MICA_PAT=mica_pat_… \
  -- /path/to/mica-cli mcp
```

**Antigravity / Claude Desktop / Cursor / Windsurf / Cline / Gemini CLI**

```json
{
  "mcpServers": {
    "mica": {
      "command": "/path/to/mica-cli",
      "args": ["mcp"],
      "env": {
        "MICA_API_BASE_URL": "https://mica.cloudcele.com",
        "MICA_PAT": "mica_pat_…"
      }
    }
  }
}
```

**VS Code（GitHub Copilot）**：同样的内容，顶层键改为 `servers`，并加 `"type": "stdio"`。

**Codex CLI（`~/.codex/config.toml`）**

```toml
[mcp_servers.mica]
command = "/path/to/mica-cli"
args = ["mcp"]
env = { MICA_API_BASE_URL = "https://mica.cloudcele.com", MICA_PAT = "mica_pat_…" }
```

**自定义 Agent（Python MCP SDK 示例）**

```python
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

params = StdioServerParameters(
    command="/path/to/mica-cli", args=["mcp"],
    env={"MICA_API_BASE_URL": "https://mica.cloudcele.com", "MICA_PAT": "mica_pat_…"},
)
async with stdio_client(params) as (read, write), ClientSession(read, write) as session:
    await session.initialize()
    print(await session.call_tool("mica_list_workspaces", {}))
```

> **令牌安全**：不要把 PAT 提交进 git 仓库（如项目内的 `.mcp.json`）；写在命令行里的令牌会留在 shell 历史中。泄露后立即在设置页或 `mica-cli auth token list` → `auth token revoke <id>` 吊销并重建。

---

## 3. 给 Agent 的高效工作流与红线

连接时服务端会自动下发权威的 `instructions` 与每个工具的 schema。下面是最省回合、最不容易踩坑的要点：

- **容器与双 UUID 规则**：`folder` 是唯一容器，`page` 是叶子（绝不把页面的 `view_id` 当 `parent_view_id`）。每页有两个 UUID：目录树/回收站/反向链接工具用 **`view_id`**；正文读写/版本工具用 `object_id` 作为 **`document_id`**。
- **定位一步到位**：
  - 用户给出类似 `workspace/folder/page` 的路径（App「复制路径」产出）→ 直接 `mica_resolve_path(path)` 一次解析，无需先列工作区和页树；
  - 跨工作区找页面 → 省略 `mica_search` 的 `workspace_id` 一次全库搜索（命中标题、文件夹名和正文）；
  - 仅在确实需要目录结构时调用 `mica_list_pages`（可用 `parent_view_id` + `depth=1` 缩小范围）。
- **一次建页 / 批量建页**：`mica_create_document` 支持直接传 `path` + `create_parents: true`（自动 `mkdir -p`）+ `on_conflict`（`error` / `replace` / `append`）；建多页直接用 `mica_create_documents` 一次批量提交。
- **高效读取**：`mica_read_document` 支持 `offset`+`limit` 或 `section`（按标题段读取），传 `include_seq: true` 可同时拿到 `seq` 省掉一次 `mica_get_outline`；批量巡检多篇文档用 `mica_read_documents(mode="outline")`；查反向引用和知识图谱用 `mica_get_backlinks` / `mica_get_graph`。
- **局部改写与原子批量编辑**：
  - `mica_update_document` 支持：`append`（默认）、`insert_at`、`replace_section`、`delete_section`、`replace_block`、`find_replace`、`delete`、`set_properties`、`replace_all`（仅整篇重写时用）；
  - 只改 YAML front-matter 属性用 `mica_set_properties`（传 `null` 删除键，不动正文）；
  - 同一篇文档多处修改用 `mica_apply_edits`——**在服务端单事务内原子执行**（全成功或全回滚）；
  - `mica_update_document` / `mica_apply_edits` / `mica_set_properties` 均支持 **`dry_run: true`** 预演校验锚点与命中数而不落库；
  - 并发防覆盖：写入携带 `expected_seq`（若期间他人改过返回 `409`）。
- **Markdown 方言红线**：
  - 页面标题存在 `view.name` 中并自动渲染为 H1，**不要在正文顶部重复写 `# 页面标题`**；
  - GFM 表格单元格内换行用 `<br>`，不要插原始换行；
  - 避免裸 HTML 排版标签（`<div>`、`<details>`、`<span style=...>`）；
  - 代码块按真实类型标注语言：日志、报错与**终端命令输出**（`syslog`/`dmesg`/`journalctl`/`ip`/`docker ps`/`ls`/`rdma`/`nvidia-smi` 等）统一用 `log`，仅可直接执行的命令/脚本用 `bash`，配置用 `ini`/`yaml`/`toml`/`env`/`nginx`，HTTP 报文用 `http`，仅纯 ASCII 框图/示意图用 `text`；
  - JSON 参数里的 LaTeX 反斜杠必须双写（如 `"$\\times$"`），写工具会拦截裸控制字符并报错提示。
- **远程与本地传图 / 附件**：
  - `![](https://…)` 只是外链；要入库请先 `mica_add_image(workspace_id, url)` 再把返回的 `markdown` 写入文档；读图用 `mica_read_image(file_id)`（上限 4 MB）；
  - 远程 HTTP `/mcp` 模式已禁用服务端本地 `file_path` 上传，请使用 **`mica_create_upload_url`**（获取 15 分钟单文件 `PUT` 预签名票据，无需暴露主 PAT）与 **`mica_create_download_url`**（15 分钟受控下载票据）。
- **安全与加密边界**：
  - 危险/不可逆操作均要求 `confirm: true`（`mica_delete_workspace` 额外要求 `expect_name` 精确匹配）；
  - **端到端加密工作区（`e2ee_v1`）** 服务端不持密钥，不支持通过 MCP 读写明文或生成文件上传/下载票据。

### `find_replace` 的边界

- 在**单个块或单个表格单元格**内匹配可见文本，不跨块、不跨单元格；加粗、行内代码等格式不会截断匹配。
- `replace` 默认按行内 Markdown 解析；要原样插入传 `replacement_format: "plain_text"`。
- `unique: true` 要求恰好命中一处，否则整次拒绝。
- 换段、插表格这类结构变化用 `insert_at` / `replace_block` / `replace_section` / `delete`。

---

## 4. 工具一览（46 个）

| 类别 | 工具 |
| --- | --- |
| 读与导航（9） | `mica_list_workspaces`、`mica_list_pages`、`mica_search`、`mica_resolve_path`、`mica_read_document`、`mica_read_documents`、`mica_get_outline`、`mica_get_backlinks`、`mica_get_graph` |
| 写与属性（6） | `mica_create_document`、`mica_create_documents`、`mica_create_workspace`、`mica_update_document`、`mica_apply_edits`、`mica_set_properties` |
| 图片与文件票据（4） | `mica_add_image`、`mica_read_image`、`mica_create_upload_url`、`mica_create_download_url` |
| 整理与版本（10） | `mica_rename`、`mica_create_folder`、`mica_move_document`、`mica_move_views`、`mica_reorder`、`mica_clone_document`、`mica_transfer_view`、`mica_list_versions`、`mica_create_version`、`mica_restore_version` |
| 回收站与彻底删除（8） | `mica_list_trash`、`mica_trash_view`、`mica_trash_views`、`mica_restore_view`、`mica_restore_views`、`mica_purge_view`、`mica_purge_views`、`mica_empty_trash` |
| 分享与导出（3） | `mica_share`、`mica_unshare`、`mica_export_workspace` |
| 协作与管理（6） | `mica_list_comments`、`mica_delete_comment`、`mica_list_members`、`mica_remove_member`、`mica_delete_file`、`mica_delete_workspace` |

> 注：以上合计 46 个工具（`mica_list_trash` 与 `mica_restore_view` 在代码里位于 `tools_organize.rs`，`mica_create_upload_url` / `mica_create_download_url` 位于 `tools_write.rs`）。精确参数以客户端收到的工具 schema 为准；删除语义边界见 [mcp-server.md](mcp-server.md)。

---

## 5. 本机 stdio 凭证解析顺序

仅对 `mica-cli` 本地命令生效（远程 HTTP `/mcp` 直接使用 HTTP `Authorization: Bearer` 头）：

- **服务器**：`MICA_API_BASE_URL` → `--server` / `MICA_SERVER` → `auth login` 存下的配置
- **令牌**：`--token` → `MICA_PAT` → `auth login` 存下的配置

空值等同未设置；首尾空白会被去掉。环境变量优先覆盖本机已登录账号。

---

## 6. 排错

| 现象 | 原因与处理 |
| --- | --- |
| 远程 `/mcp` 返回 `404` | 自建实例未开启 `MICA_MCP_HTTP_ENABLED=1`，或反代未转发 `/mcp` |
| 远程 `/mcp` 返回 `401` | 缺少或无效的 `Authorization: Bearer mica_pat_…` / `mica_oat_…`（浏览器 Cookie 会被拒绝）；确认令牌未吊销 |
| 远程 `/mcp` 返回 `403` | 令牌没有 `write` 权限、未勾选目标工作区白名单，或跨源浏览器的 `Origin` 不在允许列表 |
| 远程 `/mcp` 返回 `429` / `503` | 触发每 IP 突发限流或单实例并发上限，退避重试并改用批量工具（`mica_apply_edits` / `mica_read_documents`） |
| 远程模式 `mica_add_image` 拒绝 `file_path` | 远程 `/mcp` 刻意禁用服务端本地文件读取；改用 `url` 或先调 `mica_create_upload_url` 上传 |
| 本机 stdio 报 `not signed in` / `no server` | 没解析到凭证或地址；设 `MICA_PAT` + `MICA_API_BASE_URL` 或先 `mica-cli auth login`（注意已停用旧变量 `MICA_TOKEN`） |
| 本机已登录，但 MCP 里仍 `no server` | 宿主过滤了 `HOME`/`APPDATA` 环境变量；在 `env` 中传 `MICA_CONFIG` 绝对路径，或直接改用远程 HTTP `/mcp` |
| Claude Code 显示已连接但无 `mica_*` 工具 | 没用 `--scope user`；`claude mcp remove mica --scope local` 后重新按 `--scope user` 添加并重启 |
| `contains a raw control character where a LaTeX command should be` | JSON 中的 LaTeX 反斜杠没双写，改为 `"$\\times$"` 等形式 |
| 升级了本机 `mica-cli` 但行为没变 | 客户端仍在复用旧子进程，重连 MCP 或重启客户端 |

本机 stdio 协议日志输出在 stderr（stdout 为 JSON-RPC 通道），可用 `RUST_LOG=debug` 调高日志级别。

本地回归测试：`scripts/test-mcp-edits.py --cli <mica-cli> --api <mica-api-server>`（需通过 `DATABASE_URL` 指定库名以 `mica_mcp_` 开头的专用临时 Postgres）。
