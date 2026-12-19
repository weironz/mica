# 新开发机从零搭建(Windows)

> **这份文档的定位**:一台干净的 Windows 机器,照着从上往下做完,就能编译后端、跑桌面/web
> 客户端、并让 Claude Code 带全套 MCP 工作。命令都是 2026-07-20 在一台全新 Windows 11 机器上
> **实际跑过并验证**的,不是照着别处抄的。
>
> 需要更深的背景时再去看:MCP/skills 细节与踩坑 → [`dev-environment.md`](dev-environment.md);
> 桌面端历史里程碑 → [`desktop-plan.md`](../plans/archive/desktop-plan.md);发版工具链 → [`release.md`](../ops/release.md)。

## 0. 先看这一段

- 全程约 **1.5~2 小时**,绝大部分是等下载。瓶颈是 VS Build Tools 和 Flutter SDK。
- **国内网络必须先配镜像**,否则 Flutter SDK 会从几分钟 60MB 的速度爬(见 §3)。
- 需要**管理员权限**的只有:VS Build Tools 安装、开发者模式开关。其余都是用户级。
- 磁盘预留 **≥ 25GB**(VS Build Tools ~7GB、Flutter SDK 解压后 ~3.5GB、cargo 缓存 + target ~10GB)。

## 1. 系统前置

### 开发者模式(必须)

项目含原生插件(`window_manager` 等),Flutter 在 Windows 上用**符号链接**管理插件,不开会在
`pub get` 阶段直接报 `Building with plugins requires symlink support`。

```powershell
start ms-settings:developers   # 打开「开发人员模式」,普通用户即可,无需重启
```

验证(⚠️ **别用 PowerShell 验证,会假阴性**,原因见 [`dev-environment.md`](dev-environment.md)):

```powershell
# 看开关本身
(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock').AllowDevelopmentWithoutDevLicense   # 应为 1
# 看实际能力(这条才作数)
cmd /c mklink /D C:\temp\__symtest C:\Windows
```

### PowerShell 7(推荐)

```powershell
winget install --id Microsoft.PowerShell --exact --silent --accept-package-agreements --accept-source-agreements
```

> **Windows PowerShell 5.1 不要试图卸载**——它是 Windows 内置系统组件(`System32\WindowsPowerShell\v1.0`),
> 没有卸载入口,大量系统功能和 MSI 自定义动作依赖它。PS7 (`pwsh.exe`) 是**并行安装**,设计上就是共存。
> 5.1 只是别拿它当日常 shell:本文档里几个坑(符号链接假阴性、`Set-Content -Encoding utf8` 写 BOM、
> 原生命令 stderr 被包成 ErrorRecord)全都是 5.1 独有的行为。

## 2. 核心工具链

以下全部走 winget,**包 ID 照抄,别搜名字**(搜 "flutter" 出来的全是第三方 App)。

```powershell
winget install --id Git.Git              --exact --silent --accept-package-agreements --accept-source-agreements
winget install --id GitHub.cli           --exact --silent --accept-package-agreements --accept-source-agreements
winget install --id OpenJS.NodeJS        --exact --silent --accept-package-agreements --accept-source-agreements
winget install --id Rustlang.Rustup      --exact --silent --accept-package-agreements --accept-source-agreements
winget install --id Casey.Just           --exact --silent --accept-package-agreements --accept-source-agreements
winget install --id Docker.DockerDesktop --exact --silent --accept-package-agreements --accept-source-agreements
winget install --id jqlang.jq            --exact --silent --accept-package-agreements --accept-source-agreements
```

**Web 版的 Markdown 引擎(wasm)工具链**——`just app chrome` / `just dev-web` / `just build-web`
都会先跑 `scripts/build-md-wasm.sh`,它要三样:`wasm32-unknown-unknown` target(`rust-toolchain.toml`
已声明,rustup 首次在仓库里调 cargo 时自动装)、`jq`(上面那行)、以及**与 `Cargo.lock` 同版本**的
`wasm-bindgen-cli`:

```powershell
# 版本号以 Cargo.lock 里 wasm-bindgen 为准;不一致时 scripts/check-md-wasm-toolchain.sh 会报错并给出这条命令
cargo install wasm-bindgen-cli --version 0.2.129 --locked
```

**VS Build Tools**(`flutter build windows` 和 Rust 的 MSVC 链接器都要它;**不需要 VS Community**):

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools --exact --silent `
  --accept-package-agreements --accept-source-agreements `
  --override "--wait --quiet --norestart --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.Windows11SDK.26100 --includeRecommended"
```

> `--override` 那串是关键。不带 workload 参数装出来的是个空壳,`flutter doctor` 会认到
> Visual Studio 但缺 C++ 组件,`cargo build` 则会拖到链接阶段才失败。

**Flutter SDK** —— winget 没有官方包,手工装。**先看 §3 配好镜像再下**:

```powershell
# 1.8GB。走 storage.flutter-io.cn 实测 122 秒;走 googleapis 是几小时的量级
# 版本以仓库根 .fvmrc 为准(写本文时 3.47.1)
$url = "https://storage.flutter-io.cn/flutter_infra_release/releases/stable/windows/flutter_windows_3.47.1-stable.zip"
Start-BitsTransfer -Source $url -Destination "$env:TEMP\flutter.zip"
Expand-Archive "$env:TEMP\flutter.zip" -DestinationPath "C:\"        # zip 内含顶层 flutter/ 目录 → C:\flutter
[Environment]::SetEnvironmentVariable("PATH", [Environment]::GetEnvironmentVariable("PATH","User") + ";C:\flutter\bin", "User")
```

装到 **`C:\flutter`**(全项目约定路径)。版本**必须**与仓库根 `.fvmrc` 一致(本地、CI、构建镜像同号,
见 [dev-environment.md](dev-environment.md)),不要装「最新 stable」。项目要求 Dart `>=3.8.0 <4.0.0`。

## 3. 国内网络镜像(在装 Flutter 之前设)

```powershell
[Environment]::SetEnvironmentVariable("FLUTTER_STORAGE_BASE_URL", "https://storage.flutter-io.cn", "User")
[Environment]::SetEnvironmentVariable("PUB_HOSTED_URL",           "https://pub.flutter-io.cn",     "User")
```

不设的话 SDK 下载和后续每次 `flutter pub get` 都会卡在同一个问题上。
(清华的 `mirrors.tuna.tsinghua.edu.cn/flutter/` 路径已 404,USTC 返回空,别浪费时间试。)

Rust 侧默认源在国内够用,实测 `cargo fetch` 整个 workspace 无需换源。

## 4. 仓库与配置

```powershell
git clone https://github.com/weironz/mica.git C:\data\codes\mica
cd C:\data\codes\mica
Copy-Item .env.example .env      # 开发用默认值即可;S3_* / ANTHROPIC_API_KEY 不配则对应端点返回 503
cargo fetch                      # 预热依赖缓存,可与其他安装并行
```

`gh` 登录(GitHub MCP 依赖它,见 §5):

```powershell
gh auth login                    # 需要 scopes: repo, read:org, workflow, gist
```

## 5. MCP 与插件

分两层:**项目级**随仓库走(`.mcp.json`,已入库,不用配);**用户级**是机器全局,换机必须重配。

| 服务 | 层级 | 装法 |
|---|---|---|
| playwright | 项目级 `.mcp.json` | 已入库。首次会话要在交互式 `claude` 里**批准一次** |
| code-review-graph | 用户级 | 见下；根 `AGENTS.md` 要求探索代码优先走图谱 |
| GitHub MCP | 用户级 | 见下,远端 OAuth 方案已坏,必须走本地二进制 |
| context7 | 插件 | 查库/框架文档;`/plugin` 装 |
| chrome-devtools | 插件 | 调试/性能/网络;`/plugin` 装 |

### code-review-graph（代码图谱）

安装 CLI 后，将用户级 MCP 启动命令设为 `code-review-graph serve`：

```powershell
uv tool install code-review-graph
code-review-graph serve --help
```

在当前仓库根目录首次建图并检查状态：

```powershell
code-review-graph build
code-review-graph status
```

后续用 `code-review-graph update` 增量刷新。跨仓库 MCP 查询传 `repo_root`，不要复用其他图谱的 project 名或参数。MCP 与 hooks 的验证见 [开发环境参考](dev-environment.md#code-review-graph知识图谱)。

### GitHub MCP(远端 OAuth 已坏,走本地二进制)

`claude mcp add --transport http ... https://api.githubcopilot.com/mcp/` 这条路会在 `/mcp`
授权时报 `HTTP 400`。**端点本身是好的**(拿 `gh auth token` 手工 POST `initialize` 返回 200),
坏的是插件那条 OAuth 流程,别在上面反复重连。

```powershell
gh release download --repo github/github-mcp-server --pattern "github-mcp-server_Windows_x86_64.zip" --dir $env:TEMP
Expand-Archive "$env:TEMP\github-mcp-server_Windows_x86_64.zip" -DestinationPath "$env:TEMP\ghmcp" -Force
Copy-Item "$env:TEMP\ghmcp\github-mcp-server.exe" "$env:USERPROFILE\.local\bin\" -Force
claude mcp add --scope user github -- cmd /c "$env:USERPROFILE\.local\bin\github-mcp.cmd"
```

包装脚本 `~/.local/bin/github-mcp.cmd` —— 启动时现从 `gh` 取令牌,**凭证不落任何配置文件**,
且 gh 轮换令牌后自动跟随:

```bat
@echo off
setlocal
for /f "delims=" %%i in ('gh auth token') do set "GITHUB_PERSONAL_ACCESS_TOKEN=%%i"
if not defined GITHUB_PERSONAL_ACCESS_TOKEN (
  echo github-mcp: could not get a token from 'gh auth token' - run 'gh auth login' 1>&2
  exit /b 1
)
"%~dp0github-mcp-server.exe" stdio
```

### Skills

见 [`dev-environment.md`](dev-environment.md) 的 Skills 一节 —— 注意 `npx skills add` 装到
`~/.agents/skills/` 而 **Claude Code 只读 `~/.claude/skills/`**,装完要手工复制过去。

## 6. 验收

四条全过才算搭好。任何一条不过,**别往下做业务开发**,先回头补:

```powershell
cargo build --workspace     # 根 workspace 全部 crate。这条同时验证 MSVC 链接器接上了(实测 8m25s,当时 8 个 crate)
flutter doctor -v           # Flutter / Windows Version / VS Build Tools / 设备 应全绿
just --list                 # 验证 just 能读到 justfile
cargo test                  # 可选但推荐
```

`flutter doctor` 里 **Android toolchain 报 ✗ 是正常的** —— 本项目只覆盖 Windows 和 Web,
不需要 Android SDK。其余项必须绿,尤其 `Visual Studio - develop Windows apps`。

### 启停速查

**日常就两条命令**:

```powershell
just dev        # 起全套并自动灌种子:postgres + rustfs + api + web
just dev-down   # 全停
```

| 想干什么 | 怎么做 |
|---|---|
| 起全套 | `just dev` |
| 全停 | `just dev-down` |
| 看后端日志 | `just dev-logs`(它跑在容器里,不占你的终端) |
| 改完 Rust 代码生效 | `docker compose restart api` —— 增量重编,约 5 秒 |
| 改完 Dart,要在 `:8090` 看 | `just dev-web`(nginx 不编译,只端静态文件) |
| **连数据一起清掉** | `docker compose down -v` —— 删库,之后 `just dev` 会重建并重新灌种子 |
| 看谁还在跑 | `docker compose ps` |

占用的端口:**8080** 后端、**8090** web、**5432** postgres、**9000/9001** rustfs。

> **首次 `just dev` 要等几分钟**:后端在容器里把整个 workspace 编进卷(本机实测 5 分 32 秒)。
> 之后改一行代码重编 + 重启约 **5 秒** —— 依赖都在 `mica-cargo-target` /
> `mica-cargo-registry` 两个具名卷里,`down` 不会清掉,只有 `down -v` 才会。
>
> **后端只有这一种跑法。** 曾经还有「`dev-up` 起基础设施 + `dev-api` 在主机上
> `cargo run`」那条路,已删除:容器增量只要 5 秒,主机那条没有速度优势可言,却让
> `dev-down` 停不掉后端、`:8080` 被一个栈里查不到的进程占着。两种启动方式、其中
> 一种带陷阱,比只有一种更糟。

### 前端怎么开发

前端**不经过 nginx 也能连上后端** —— web 端在非标准端口(即 Flutter 开发服务器)下会
自动把 API 基址解析成 `同主机:8080`(`api/client.dart` 的 `_resolveBaseUri`),那正是
容器里的 api。

| 场景 | 命令 | 说明 |
|---|---|---|
| 改 UI(占绝大多数时间)| `just app chrome` | 热重载,自动连 :8080;启动前先构建一次 wasm 引擎(几十秒) |
| 桌面端 | `just app` | 热重载 |
| 验证生产形态 | `just dev-web` 后刷新 `:8090` | 经 nginx,**必须手工重新构建** |

`:8090` 那条不是多余的:`deploy/nginx.dev.conf` 里的 SPA 深链回退(`try_files`)、
`/api` 同源代理、`/ws` 的 WebSocket `Upgrade` 头转发,开发服务器一个都不经过——
协同编辑的 `/ws` 代理配错、刷新非根路径 404,只有走这条才能提前发现。生产用的
就是 nginx(`deploy/Dockerfile.web`)。

`just seed-dev` 灌的是 [`seeds/dev_seed.sql`](../../seeds/dev_seed.sql):**demo@mica.dev / password123**
外加一个名为 `demo` 的工作区。幂等,`docker compose down -v` 之后重跑即可。**顺序不能反**——
表是 api 启动时由 `sqlx::migrate!` 建的,库还空着时灌种子会直接报表不存在。

> 那份 SQL 里的 argon2 哈希由服务端自己的 `hash_password` 生成,所以走正常登录路径就能验过。
> 仅限本地:密码是公开的,别往共享库或生产库上灌。

## 7. 实测耗时参考

一台 16GB 内存的 Windows 11 笔记本,家用宽带 + 国内镜像:

| 步骤 | 耗时 |
|---|---|
| Rust + just(winget) | ~2 分钟 |
| VS Build Tools | ~25 分钟 |
| Flutter SDK 下载(镜像)| 122 秒 / 1.8GB / 14.86 MB/s |
| Flutter SDK 解压 | 123 秒 |
| `flutter --version` 首跑(编译 flutter tool)| ~3 分钟 |
| `cargo fetch` | ~4 分钟 |
| `cargo build --workspace` | 8 分 25 秒 |

## 8. 这轮踩到的坑速查

| 现象 | 真因 | 对策 |
|---|---|---|
| 开发者模式开了,建符号链接仍报要管理员 | PS 5.1 的 `New-Item -ItemType SymbolicLink` 不传 `ALLOW_UNPRIVILEGED_CREATE` | 用 `mklink` 验证;是假阴性 |
| Flutter SDK 下载龟速 | 默认源 `storage.googleapis.com` | 换 `storage.flutter-io.cn`,快 ~50 倍 |
| GitHub MCP `HTTP 400` | 插件的远端 OAuth 流程没拿到凭证(端点本身正常) | 换本地二进制 + `gh auth token` |
| winget 装完 VS Build Tools 但 `flutter doctor` 缺 C++ | 没带 `--override` 指定 workload | 用 §2 的完整命令重装 |
| git 提交标题开头有不可见字符 | PS 5.1 `Set-Content -Encoding utf8` 写 BOM | 用 `git commit -m @'...'@` here-string,别过文件 |
