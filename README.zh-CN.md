<h1 align="center">Mica</h1>

<p align="center">
  <em>你的笔记就是 Markdown 文件。存在你的硬盘,或者你自己的服务器上。</em>
</p>

<p align="center">
  <a href="https://github.com/weironz/mica/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/weironz/mica?label=download&color=2f7d6f"></a>
  <a href="https://github.com/weironz/mica/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/weironz/mica/actions/workflows/ci.yml/badge.svg"></a>
  <a href="#-许可证"><img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-2f7d6f"></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20%7C%20Web-2f7d6f">
</p>

<p align="center">
  <a href="#-安装">下载</a> ·
  <a href="#-自托管">自托管</a> ·
  <a href="docs/">文档</a> ·
  <a href="docs/plans/roadmap.md">路线图</a>
</p>

<p align="center">
  <a href="README.md">English</a> | <b>简体中文</b>
</p>

<!-- SCREENSHOT: 编辑器宽幅截图放这里,放在所有内容之前。 -->

---

Mica 是一个 Markdown 工作区。笔记以 Markdown 存储——存在你自己硬盘上的一个文件夹里,
或者存在你自己跑的 Mica 服务端上——整个应用是围绕"让这个格式双向保真"来构建的。

## ✨ 特性

**两个世界,一个应用。** *本地*工作区就是你硬盘上的一个 Markdown 文件夹:不需要账号、
不联网、不同步。*云端*工作区跑在 Mica 服务端上,实时同步,可以分享。两者显式切换,
且一次只显示一个,所以一个页面存在哪里始终是明确的。

**100% 全栈纯 Rust（L1 数据与引擎 + L2 无头客户端内核 + L3 原生外壳）。** 服务端、CLI、MCP 代理、Markdown / 公式 / Mermaid / 画板引擎、CRDT 同步引擎、无头块编辑器（`mica-editor`）以及跨平台桌面与 WebAssembly 客户端（`clients/mica_rust`）全部使用纯 Rust 编写，零 Dart / Flutter 与跨语言 FFI 桥接开销。

**全平台同一个 CRDT 引擎。** 同步基于 `yrs`（Yjs 的 Rust 移植），服务端、本地 SQLite、Windows 桌面客户端与 WebAssembly 客户端直接共享同一份 `mica-core::MicaDoc`。每条编辑规则只有一份实现，每个平台讲的是同一份权威格式。

### 编辑

- **块** —— 标题、列表、表格、引用、任务列表、脚注。
- **代码** —— 围栏代码块,带语法高亮。
- **公式** —— LaTeX,行内和块级。行内公式按基线排版,随字号缩放。
- **图表** —— Mermaid,由纯 Rust 引擎离线渲染(不需要浏览器,不需要 Node)。
- **图片** —— 粘贴或拖入即上传,按 SHA-256 内容寻址并去重。
- **键盘优先** —— 边敲边生效的输入规则、粘贴转块、复制为 Markdown。

### 工作区

- **文件夹与页面** —— 拖拽排序和移动;工作区顺序按用户各自保存。
- **实时协作** —— 协作者在线状态、实时光标。
- **成员与角色** —— 按邮箱邀请,可给 admin / editor / commenter / viewer 四种角色。仅云端工作区:本地工作区没有成员可言。
- **评论** —— 锚定选区的评论线程,可回复、可标记解决。锚定文本被删掉的线程会保留并标记,而不是丢掉。
- **离线可用** —— 编辑排队、重连后收敛;离线插入的图片等网络恢复再上传。
- **版本历史** —— 自动快照 + 命名检查点,带只读预览和块级 diff。
- **公开链接** —— 只读分享单个文档。
- **全文搜索** —— 跨整个工作区。

### 数据进出

- **导入** —— Markdown 文件、文件夹、ZIP,以及 **Notion 导出包**(自动去掉 ID 后缀、
  移除重复的 H1 标题、展开嵌套的 `Part-N.zip`)。
- **导出** —— Markdown、HTML、PDF,以及单页 / 文件夹 / 单个工作区 / 全部工作区的 ZIP。
- **Web Clipper 网页剪藏** —— 面向 Chrome / Edge / Firefox 的 MV3 浏览器扩展，复用同仓 Rust `md-wasm` 引擎；支持正文/选区/多段荧光笔高亮/书签剪藏，内置微信公众号（含无 Referer 防盗链原图转存）、知乎、CSDN、掘金、飞书等站点专配，以及网页一键授权与桌面端 `127.0.0.1` 本地离线直连。
- **无损往返** —— 导出再导入,树结构、名称、资源和链接原样还原。
- **MCP 服务** —— 让 Claude 或任意 MCP 客户端读取、搜索、创建和编辑页面。
- **可选 AI** —— `/` 命令和全局输入框,走 Anthropic Messages API。没配 key 时整个功能隐藏。

### Markdown 保真度

底座是 CommonMark 0.31.2 —— **读侧 641/641 规范用例全过** —— 加 GFM(**24/24**),
再加一小层方言补 GFM 表达不了的东西:脚注、front matter、Pandoc 数学约定。
写侧输出规范化子集,**round-trip 是被 CI 地板钉住的不变量**。
见[记分牌](docs/architecture/commonmark-scoreboard.md)。

遇到 GFM 没有对应表示的特性,规则是:序列化成**合法的 GFM**,保证在任何第三方阅读器里
都能正常渲染——绝不发明别人会渲染错的语法——同时把无损形式带在带外,
这样重新导入我们自己的导出时,能把 GFM 丢掉的部分还原回来。

## 📦 安装

**桌面版（Windows）** —— 从 [Releases](https://github.com/weironz/mica/releases/latest)
下载 `Mica-Setup-*.exe`。应用会从同一来源自动更新；Linux `.deb` 包保留在发布工作流中按需构建。

**Android** — 启用 Android 的发布版本附带 `Mica-*-android.apk`，支持 Android 8.0 及以上版本。从 Flutter 版升级前，请同步或导出需要保留的本地笔记和草稿。Rust 版使用新的本地数据库，重新登录后可打开已同步的文档。

**命令行** —— 每个 release 都附带 Windows / Linux / macOS 三个平台的 `mica`。
它走同一套 API,并承载 MCP 服务(`mica mcp`)。见 [docs/dev/cli.md](docs/dev/cli.md)。

**Web** —— 自托管纯 Rust WebAssembly 客户端（支持 Chrome / Firefox / Safari），见下。

**Web Clipper（浏览器剪藏扩展）** —— 可直接从
[Chrome 应用商店](https://chromewebstore.google.com/detail/mica-web-clipper/ojgpjkmalhbfadiddkgieopbobmjmnme)
一键安装（同时兼容 Edge 等 Chromium 浏览器）；Edge / Firefox 打包与本地源码构建见
[Web-Clipper/README.md](Web-Clipper/README.md)。

## 🏗 自托管

[`deploy/`](deploy/README.md) 下按方式分目录：`docker/`（两份 compose）、`kubernetes/`（Helm，见[说明](docs/ops/kubernetes.md)）、
`binary/`（不用 Docker，见[二进制部署](docs/ops/binary.md)）。单机版是**自带全套的**——PostgreSQL 和 RustFS
(S3 兼容存储)跟应用一起跑,不需要你自备。

<details>
<summary><b>单机部署 —— nginx 占 80 端口,不需要 Traefik</b></summary>

```sh
mkdir -p /data/mica && cd /data/mica

# 服务器只需要这两个文件。用 **release tag** 而不是 `main`:compose 文件和它
# 拉的镜像(MICA_VERSION)必须是同一代,而 `main` 可能比最新发布还新。
curl -fsSLO https://raw.githubusercontent.com/weironz/mica/v0.13.17/deploy/docker-compose.single.yml
curl -fsSL  https://raw.githubusercontent.com/weironz/mica/v0.13.17/deploy/.env.prod.example -o .env.prod

vi .env.prod          # 只有两行要填:SERVER_IP(浏览器用的地址)和
                      # MICA_VERSION(挑一个真实发布)。这两项没填,
                      # compose 直接拒绝解析。凭据一个都不用生成。
docker compose --env-file .env.prod -f docker-compose.single.yml up -d
```

服务器上已经 clone 了仓库?那就 `cp deploy/docker/.env.prod.example .env.prod`、
`-f` 指向 `deploy/docker/docker-compose.single.yml` 即可 —— 但**并不需要** clone,
这正是重点:服务器上只要有 Docker。

**什么都不用构建** —— 镜像全部是拉的,服务器上只需要 Docker。然后打开
`http://<SERVER_IP>/`;数据库迁移在 API 启动时自动跑。

对外端口是 **80**(应用)和 **9000**(RustFS —— 浏览器直接对它做预签名上传下载,
所以 `SERVER_IP` **必须是浏览器可达的地址**)。Postgres 只在 compose 网络内部可达。

升级:改 `.env.prod` 里的 `MICA_VERSION`,再用 `--pull always` 跑同一条命令。
这是明文 HTTP —— 没人能给一个裸 IP 签发证书,所以在它承载你不希望被路上读到的
东西之前,先在前面放一个带真实域名的反向代理。

</details>

<details>
<summary><b>挂在已有 Traefik 后面 —— HTTPS,不占宿主端口</b></summary>

`deploy/docker/docker-compose.yml` 是权威生产栈:label 路由 + Let's Encrypt,
拉已发布镜像而非本地构建。用 `MICA_VERSION` 钉版本。
见[部署文档](docs/ops/deploy.md#behind-traefik-the-canonical-production-stack)。

</details>

**迁移是编译进 API 二进制的,启动时自动跑**——没有单独的迁移步骤。

完整说明:[部署](docs/ops/deploy.md) · [备份](docs/ops/backup.md) · [发版流程](docs/ops/release.md)

## 🧩 仓库结构

全栈均为 Rust，按**运行进程边界**划分为前端客户端、共享引擎与云端后端（详见[系统架构总览](docs/architecture/architecture.md)）：

```
clients/mica_rust/   [前端 · L3 UI 壳] 纯 Rust 桌面与 WebAssembly 客户端
                     (基于 nsh-core / nsh-base，直接调用 L1 + L2，零 FFI)
crates/
  # 前端 · L2 客户端无头内核（零 UI 依赖）
  mica-sync          本地离线 SQLite 镜像 + 增量同步状态机
  mica-client        云端 API 路由与账号/会话代际守卫
  mica-board         无限白板/思维导图交互会话、自动布局、A* 路由与三路合并
  mica-editor        无头块编辑器状态与命令内核

  # 前后端共享 · L1 数据与渲染引擎（客户端与服务端编译期直接共用）
  mica-core          唯一 CRDT 文档核心（yrs `MicaDoc`）、树规则与本地 SQLite Store
  md-core            唯一 Markdown 引擎（crate `mica-md`）：解析、序列化、HTML、高亮、RaTeX 公式、Merman 图表
  markdown           md-core 之上的薄门面，供服务端 crate 调用
  interchange        归档级导入导出（.mica.zip、Markdown ZIP、Notion）
  api-types          前后端共享 REST DTO（crate `mica-api-types`）

  # 后端 · 云端服务进程
  api-server         Axum HTTP + WebSocket；内嵌迁移；对接 Postgres 与 S3/RustFS
  app-core           文档同步领域服务 + 进程内 BodyIndex 全文搜索
  infra              配置、连接池、错误与邮件基础设施

  # 独立工具 / 对外 SDK
  cli                mica（备份/导出/管理及宿主 `mica mcp`）
  mcp-server         架在 REST API 上的 MCP 工具面
  md-wasm            md-core 的 wasm-bindgen 绑定，供 packages/mica-md-js 使用
packages/
  mica-md-js         wasm Markdown 引擎的 npm 包装（对外 SDK）
Web-Clipper/         MV3 浏览器剪藏扩展（Chrome / Edge / Firefox），复用 md-wasm
docs/                架构与设计文档
migrations/          Postgres schema，API 启动时自动应用
```

## 🛠 开发

需要 Rust（stable，见 `rust-toolchain.toml`）；仅运行云端后端时需要 Docker。
一切都走 [`just`](https://github.com/casey/just)，`just --list` 查看全部 recipe。

```sh
cp .env.example .env
just dev             # 整套后端进 Docker 并灌好种子（首次要编译）
cargo run --manifest-path clients/mica_rust/Cargo.toml --bin mica-rust
                     # 启动纯 Rust 桌面客户端（本地离线模式无需后端）
just dev-down        # 停止后端栈
just ci              # 格式、clippy、结构门禁与测试
```

不配 `S3_*` 时文件相关端点返回 `503`，其余功能正常；`ANTHROPIC_API_KEY` 同理。

**动任何结构性的东西之前，先读 [`AGENTS.md`](AGENTS.md)**（项目原则、不变量、发版流程）
和 [`docs/dev/lessons.md`](docs/dev/lessons.md)——后者记录了那些不变量被破坏时的实际代价。

三条不看就会被咬的规则：

1. **Markdown 只有一份实现**，在 Rust（`crates/md-core`）。服务端、纯 Rust 客户端、CLI、MCP 均直接链接调用；仅对外 JS SDK（`crates/md-wasm`）需要与 `Cargo.lock` 同版本的 `wasm-bindgen-cli`（`scripts/check-md-wasm-toolchain.sh` 会给出版本号）。
2. **每个 bug 修复都配回归测试**，提交信息写根因，不写流水账。
3. **新渲染能力先抽机制**，通过 `clients/mica_rust/src/atomic_blocks.rs` 与 `node_views.rs` 注册扩展，不许往 `editor_view.rs` 堆分支。见[渲染架构](docs/architecture/render-architecture.md)。

## 📚 文档

| | |
| --- | --- |
| [架构](docs/architecture/architecture.md) | 系统形状和背后的决策 |
| [踩过的坑](docs/dev/lessons.md) | 代价最大的那些 bug,以及为什么 |
| [编辑器设计](docs/architecture/editor.md) · [引擎](docs/architecture/editor-engine.md) · [渲染](docs/architecture/render-architecture.md) | 编辑器的原则与内部实现 |
| [同步与 API](docs/architecture/sync-and-api.md) | REST 接口面和 WebSocket 消息封套 |
| [导出/导入](docs/features/export-import.md) | 归档格式、Notion 适配、round-trip 规则 |
| [CommonMark 记分牌](docs/architecture/commonmark-scoreboard.md) | 规范一致性,逐版本跟踪 |
| [Markdown 单一实现](docs/single-source/README.md) | Dart 镜像如何退役;引擎的 SDK 契约 |
| [本地优先](docs/architecture/local-first-plan.md) · [Vault 模式](docs/features/vault-mode.md) | 本地世界 |
| [MCP 服务](docs/dev/mcp-server.md) · [接入客户端](docs/dev/mcp-connect.md) | AI 工具访问 |
| [新机搭建](docs/dev/bootstrap.md) | 一台干净的 Windows 机器,从零到能开发 |
| [部署](docs/ops/deploy.md) · [发版](docs/ops/release.md) · [备份](docs/ops/backup.md) | 怎么跑起来 |
| [快捷键](docs/features/shortcuts.md) | 权威快捷键清单 |
| [路线图](docs/plans/roadmap.md) | 接下来做什么 |

设计文档之间有出入时,**以 `AGENTS.md` 和它指向的文档为准**。

## 🤝 参与贡献

欢迎 issue 和 PR。小修小补之外的改动,**请先开个 issue 讨论**——
这个代码库有相当一部分是以不明显的方式承重的,`docs/dev/lessons.md` 就是为此而生的。

## 📄 许可证

[Apache License 2.0](LICENSE-APACHE) 或 [MIT](LICENSE-MIT),**任选其一**。

除非你另行声明,你有意提交给本项目的任何贡献(以 Apache-2.0 的定义为准),
都以上述双授权发布,不附加任何其他条款。

> v0.13.33 及之前的版本发布于 AGPL-3.0-or-later,那些 tag 保持原许可证;
> 从下一版起改为 MIT/Apache-2.0 双授权。宽松许可证给的权利只多不少,
> 原本允许你做的事不会因此变成不允许。
