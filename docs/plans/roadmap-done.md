# 路线图 — 已完成条目存档

> 从 [`roadmap.md`](roadmap.md) 搬出来的完成项,**原文一字未改**(含当时的日期、
> commit、核实记录)。搬而不删,是因为这里面很多条写的不是「做了什么」,而是
> **「为什么必须这么做/这么排」** —— op 模型退役那六步、协议版本门那三个刻意的设计点、
> 备份缺一条腿就整次失败的取舍,都属于下次遇到同类问题会想回头查的东西。
>
> 待办总账仍是 `roadmap.md`,**这里只进不出**。
>
> 2026-08-03 建档,当时搬进 68 条。

## 0.15.x（发布交付与质量加固）

- 🔑 **加密工作区密钥：历史可读、可信配对与稳定身份**（2026-12-23 随 `v0.15.19` 发布，含迁移 `0046`）：轮换后新设备凭新恢复码、配对或成员包裹都能读旧内容；配对核验码改为先承诺后公开；同一账号的设备不再互相覆盖加密身份；可用账号备份码在全新设备上恢复。为什么这么做、哪些方案没有采用，见 [e2ee-key-continuity.md](../features/e2ee-key-continuity.md)。
- 📎 **Mica Web Clipper 浏览器网页剪藏扩展（Chrome / Edge / Firefox MV3）**（2026-12-22 随 `v0.15.18` 落地，`286884b1..fd56db6d`，[Chrome 应用商店已过审上架](https://chromewebstore.google.com/detail/mica-web-clipper/ojgpjkmalhbfadiddkgieopbobmjmnme)）：采用「薄 TypeScript 壳 + 同仓 Rust `crates/md-core` → `md-wasm` 单一 Markdown 引擎」架构（刻意拒绝 AGPL 竞品代码与常驻 `<all_urls>` 权限，仅按需申请单一自托管域名权限），内置微信公众号（`data-src` 懒加载还原与服务端空 Referer 防盗链原图转存）、知乎、CSDN、稀土掘金、飞书文档专配 + `defuddle` 通用兜底；完整支持可搜索树形目录选择、Shadow DOM 多段荧光笔高亮剪藏（Highlighter）、`/clipper/authorize` 网页一键授权签发 PAT、桌面端 `127.0.0.1:27124` 本地离线 SQLite 桥接，以及独立 `mica-clipper-v*` GitHub Actions 打包与 AMO 可复现源码包发布流水线。详见 [`Web-Clipper/README.md`](../../Web-Clipper/README.md) 与 `CAP-15-05`。
- 🔐 **一期可选端到端加密工作区（`e2ee_v1`）全栈纯 Rust 落地**（2026-12-12 随 `v0.15.12` 发布，`f0a7d1cf..e9ddd554`）：新增纯 Rust 零 C 依赖密码学内核 `crates/mica-crypto`（`XChaCha20-Poly1305` `MCE1` 域隔离 AAD 信封、`HKDF-SHA256`、`Argon2id` 方案 A 恢复码封装、抗量子 `X25519 + ML-KEM-768` 混合配对与 6 位 SAS 安全码、`MCEF` 分块流式附件）、迁移 `0043_e2ee_workspaces.sql`（不可变加密模式与明文/分享/邀请/多成员 DB 触发器）、服务端 `/api/workspaces/e2ee` / `/api/e2ee/pairings` / WS `e2ee.*` 密文通道与原子 CAS 压实、fail-closed E2EE Blob GC、L2 `E2eeSyncEngine` / `E2eeKeyManager` / `E2eeVaultBridge` 纯密文本地存储与内存解密搜索，以及 L3 创建向导、锁定门禁、Web 禁解锁策略与设备配对授权 UI；全量单元、无头 UI E2E 与 PostgreSQL 16 真库回归全部通过。
- ✨ **NSH v0.9.0 升级、丝滑拖拽动效、总览多维排序与图片灯箱操作栏**（2026-12-11~12 随 `v0.15.12` 发布，`fc3f7b97..cbf0c07e`）：升级 NSH 至 `v0.9.0` 并实现侧栏弹簧占位/落入动效、拟物文件夹卡片与二维网格弹簧拖拽、页面实时缩略图与文件夹封面预览、可点击返回上级目录的编辑器面包屑、总览卡片 `⋯` 菜单、多列列表视图与不破坏持久化手动顺序的多维度排序、图片放大灯箱底部快捷操作栏（下载/复制/删除），以及移动端紧凑返回按钮与长按触屏拖拽全量适配。
- ✅ **`mica-md`（crates.io + npm）与 `mica-board`（crates.io）公开发布**（2026-11-28 实测闭环）：按 [SDK 发布手册](../ops/sdk-release.md) 完成 `bash scripts/sdk-check.sh`、`cargo package`、tag `mica-md-v0.1.0` 与全双端公开发布：`crates.io` 已上线 [`mica-board 0.1.0`](https://crates.io/crates/mica-board) 与 [`mica-md 0.1.0`](https://crates.io/crates/mica-md)，`npm` 已上线 [`mica-md@0.1.0`](https://www.npmjs.com/package/mica-md)（`dist-tags.latest: 0.1.0`，含 `web` + `node` wasm 产物，554.1 kB）。
- ✅ **发布产物 canary 补齐上一版覆盖升级自动验证**（2026-11-25 实机闭环）：扩展 `scripts/smoke-installer.ps1` 支持 `-UpgradeFrom` / `-UpgradeFromVersion` 并在 `scripts/release-canary.sh` 自动查找校验紧邻上一版 Windows 安装包；通过 Inno Setup 6 真机实跑 `v0.15.0 -> 当前 main` 隔离纯净安装与覆盖升级，期间捕获并同步根治了纯 Rust 客户端遗漏的 Win32 `VS_VERSION_INFO`（`build.rs` + `windows_app_icon.rs` PE 回归测试）、`MICA_STARTUP_PROBE_FILE` 首帧探针、`--version` 输出以及 Windows `VaultStore` 忽略 `%APPDATA%` 环境变量导致 `#179` 隔离绕过问题；全套 PowerShell/Python 契约与真机覆盖升级（含 `store.db` 与哨兵文件保留）均已实测通过。

## 0.15.0

- 🚀 **全栈 Rust 三层标杆架构重构与 Flutter 彻底退役** [#172](https://github.com/weironz/mica/issues/172)（2026-11-24 全部 P0–P2 闸门验收完成）。
  完整建成 L1 数据引擎 + L2 四个无头纯 Rust 客户端内核（`crates/mica-board::session`、`crates/mica-sync`、`crates/mica-editor`、`crates/mica-client`）+ L3 纯 Rust 原生客户端（`clients/mica_rust`，桌面与 WebAssembly 双目标）；完成 `#111` 账号隔离云端缓存键、Web 异步 `fetch` + IndexedDB 持久化与旧 Flutter Web `mica-localfirst` 未同步编辑迁移、Web 首包 Brotli-11 压至 `3.75 MiB`（≤ 4.0 MiB 硬门禁）+ 按需加载 `mica_preview/{math,mermaid}` + 严格 `sha256` CSP、Windows 自动更新与单实例（`#179`）及覆盖升级/回滚物理机演练。
  彻底删除 `clients/mica_flutter/`、`crates/doc-wasm/`、`crates/board-wasm/`、`.fvmrc`、`flutter_rust_bridge`、Cargokit 与全部 Dart/Flutter 债务；详见 [设计方案](../architecture/fullstack-rust-architecture.md) 与 [分支评审与验收记录](../reviews/fullstack-rust-branch-review-2026-11-24.md)。
- 📊 **使用统计与 Prometheus 可观测性扩展** [#191](https://github.com/weironz/mica/issues/191)（2026-11-24 随 `v0.15.0` 合入发布）：新增迁移 `0040_usage_stats.sql`（`document_yrs_base` 字数/字符数投影与 `writing_activity_doc_hourly` 活跃度分桶）、`/api/stats/{overview,activity}` 接口及客户端统计页、`/metrics` 指标扩展（含 A1b 评审优化 O(N+E) 孤儿页 CTE 与热路径单次查询复用）。

## 0.14.7

- 编辑器从页面空白处、左侧把手栏和标题旁拖出框选，选中整块（`b31e5eb2` 等）；长代码块默认完整显示（#174）；分割线上下间距收紧。
- 设置页加入界面字号与回收站（#176、#177）；「关于」固定在导航底部并与分类对齐。
- 外壳改为 Notion 风标题栏与账号菜单，检查更新移入账号菜单；路径可点击、整行可拖选，复制结果以 `/` 分隔。
- 页面宽度最后一档改为「全宽」，随左右侧边栏开合自适应；设置页标出当前窗口可达范围，修复拖动页边起点死区（`18277705`）。
- Rust 工具链升级到 1.100.0（#175）；debug 构建可与已安装版并存，测试与开发构建不再写入正式版配置。

## 0.14.6

- 界面与字体观感改造：浅深暖灰色板、字号与整数行高、紧凑控件、中性选中态；Windows 默认西文统一为 Segoe UI，中文使用内置常规思源字体（方案 D）。设置页分段选择背景随内容收缩。
  2026-11-13 核实：本地完整 CI、Windows 100% 原生流程与 40 次 Release 启动实测已完成；保留首帧前字体加载。图标与标题间距未调整。
  实施、独立评审及原始证据见 [施工说明第 11–13 节](archive/ui-visual-refresh.md#11-实施记录)。
- 修正 Flutter 桌面产物的版本解析，接受版本号后的可选数字构建后缀（如 `0.14.6+1426`），保留下载产物与版本的一致性校验（`4fbef4b3`）。

## 0.14.5

- 🟡 导入完成邮件通知（M）。应用关闭后仍需通知；复用现有 `mail.rs` 邮件底座。
  2026-11-12 核实：`492d8abb` 已接入后台导入结果通知和账户级关闭选项，迁移 `0038` 保存通知偏好与发送状态。

## 2026-10-21 评审收尾

2026-10-24 核对 GitHub：当前 open issue 为 0；#29–#90 均已关闭，保留各批源码修复，原路线图指针归档如下。

> **2026-10-21 第三轮全项目评审的剩余条目在 GitHub issue 里跟踪**:milestone「评审 2026-10-21 修复」
> (#29–#90,标签：优先级 / 类型 / 模块)。不逐条搬进这里，免得两处各记一份;计划与已完成记录见
> [`../reviews/code-optimization/OPTIMIZATION_PLAN_ROUND4.md`](../reviews/code-optimization/OPTIMIZATION_PLAN_ROUND4.md)。
> milestone 关完后把这条指针整条搬去存档。

## 可靠性与同步

- ✅ **当前页 AI 读取实时正文并按块定向修改**(2026-10-12,v0.13.49,
  `2076a09` / `e57d2be`)—— 生成请求携带编辑器实时标题、Markdown 与有序块信息;
  模型返回目标块 ID 与替换 Markdown,由 Rust 校验并转换,预览原文与修改后内容后原位应用。
  未涉及块及生成期间的其他编辑保留,多处修改一次撤销;目标变化、切页、未知 ID、重叠范围、
  拆分嵌套容器和整页删除均拒绝。提交失败保留预览并提示同步状态。51 项相关 Flutter 测试、
  10 项 Rust 校验测试及真实 UI 的模拟 AI 浏览器验收通过。范围与边界见
  [`ai-block-editing.md`](../features/ai-block-editing.md)。

- ✅ **目录树页面双击原位改名**(2026-10-12,v0.13.49,`f0b6c29`)——
  双击页面条目进入快速改名,普通单击导航不等待双击判定,保留触摸与拖拽行为;
  相关回归、浏览器实测及完整 CI 验收记录见 `a96db74`。

- ✅ **页面标题的延迟保存回写不再覆盖正在输入的文字**(2026-09-27,v0.13.45,
  `81f7774`)—— 标题字段在保存确认前保留本地输入和 IME 组合状态,确认识别去首尾空格及
  默认标题占位符;旧请求失败不会解除新编辑的保护,切页会保存原页标题。35 个相关测试及
  真实 `WorkspaceView` 浏览器实测通过,覆盖旧回写、空格确认后的远端改名与切页保存。

- ~~🔴 **导入 job 落库。**~~ ✅ 已做(0.13.24,migration 0023 + commit `3a6a076` / `e5af6d0`)。
  原文的三件里**只兑现了后两件**,第一件做不到,当时就写清楚了:落库**不等于**重启续传 ——
  干活的是 `tokio::spawn` 的任务,进程一死就没了,库里存的是**记录**不是可恢复的执行状态。
  真正的关键是新增 `interrupted` 状态 + 启动时把所有 `running` 改判成它:留 `running` 会让
  界面为一个背后空无一物的任务转进度条(永远不前进),标 `error` 则错在最要紧的地方 ——
  什么都没失败,已导进去的页面是真的。用户要知道的恰恰是第三件事:它停在半路,工作区里有
  归档的一部分。另有 `GET /api/import/jobs` 历史 + 设置页展示;单个 job 在内存里找不到时
  回落到库(此前直接 404,重开应用就彻底失去了对那次导入的发言权)。



- ✅ **反向链接/引用面板/关系图**(2026-08-05 全部做完)—— 正向 `[[` 已建;**引用面板**(7de2c2a);~~①并发扫描~~ ✅(6612330);~~②反向索引表~~ ✅(1775b31);~~③本地(offline)反链~~ ✅(44c4f5e);~~④关系图~~ ✅。
  **②的经过**留作方法记录:条目原写「规模成瓶颈再上,现在故意不建」——**没有数字支撑**。
  拿生产快照实测 **release 690 ms**(798 篇),而同库全文搜索 53 ms;贵 13× 且**跟着每次翻页触发**,
  于是翻案:`link_targets uuid[]` + GIN(migration 0019),三条写路径同语句 co-write,**690 ms → 2–10 ms**。
  顺手量出两件不在计划里的:回填一行一 UPDATE 要 **43.8 s**(跑在接受流量之前 = 部署首启不可用),
  改成每批一事务后 **6.7 s**;正确性拿真实工作区**736 个目标逐一比对**索引与全量解码(384 个有反链)全部一致。
  **③**:本地 `doc_snapshot.link_targets`(JSON)与 state **同一条 upsert** co-write —— 本地比云端更强,
  只有一条写路径,结构上不可能漂移;查询走 `json_each`。`page_link_targets` 因此**再下沉到 mica-core**,
  两个世界共用一个「什么算页面链接」的定义。原来 `onLoadBacklinks: local ? null` 让面板在本地模式**整个隐藏**,
  被三篇文档链接的页面和没人链接的页面长得一模一样。
  **④关系图**:自绘画布(`ui/page_graph_view.dart`),Fruchterman–Reingold **一次性跑到固定轮数**而非持续动画 ——
  确定性布局,同一工作区每次画出同一张图,找到过的页面还在原地。数据两世界同形(云 `GET .../graph` /
  本地 `graph_local`),都从 `link_targets` 出,**不解码任何文档**。
  **一个刻意的取舍**:没有任何链接的页面**不画,只报数**。生产快照 798 篇里只有 136 篇有链接 ——
  画出 662 个孤立点会把这个视图存在的意义(结构)埋掉;但静默省略等于谎报工作区,所以数字上屏。
  **剩下的**:边只有直线、没有方向箭头,节点不可拖拽 —— 都是「够用」的下限,真有需求再说。`[需后端]`

- ✅ ~~**Web:caret 不跟随光标滚动**~~(2026-08-05 实测发现并当天修掉)——
  原条目笼统写「Web IME/光标滚动实况调优:合成态/游离换行、caret scroll-into-view」,
  从 Milestone 1 挂到现在**零实测**。拿真 Chrome + CDP `Input.imeSetComposition` 逐项打
  (不是手工 dispatch CompositionEvent —— 那会绕开浏览器自己的合成状态机,而「合成态」
  的 bug 恰恰活在那一层),复现器留在 `e2e/web_ime_probe.mjs`:
  **① 合成态输入:好的**(逐字 preedit 后提交正确落盘);**② 游离换行:复现不了**
  (合成中按 Enter 只提交候选);**③ caret scroll-into-view:确认坏的** —— 连打 28 行到
  光标远在屏幕外,视口自始至终停在文档顶部,即「打字打进一个自己看不见的地方」。
  **根因是结构性的**:编辑器**不拥有滚动容器,宿主才拥有**,所以编辑器里根本没有
  ScrollController 可供人察觉「它从没被驱动过」—— 这也是它能整整一个里程碑没人发现的原因。
  **修法**:`showOnScreen(rect:)` 向上找到真正装着画布的 viewport 去揭示,不需要知道谁持有
  controller、嵌多深(与 `_canvasLink` 用 LayerLink 是同一个理由)。**延后一帧**是必须的:
  `setFocusedText` 只是排了一次重建,新字形还没布局,同步取 caret 矩形拿到的是**上一键之前**
  的位置 —— 行内看不出来,恰好在换行处最错,而那正是滚动唯一要紧的时刻。只挂在输入路径上,
  **不挂 `_onControllerChanged`**:后者远端编辑也会触发,跟着别人打字甩视口比不滚更糟。
  回归测试 `caret_scroll_into_view_test.dart`(两条:该滚时滚、已在屏内不滚),**做过变异验证**
  —— 摘掉修复第一条立刻变红。

- ~~**实时字符级并发协同**~~ ✅ **文本与 marks 两半都已落地并验证**(2026-08-04,v0.13.13)—— 传输/应用层一直是**真 yrs merge**,不是 last-write。~~两端并发编辑同块合并成重复/拼接~~ ✅ **已修**。
  **实测出的缺陷形状**(修之前,`tests/sync.rs`):`"Hello"`,A 在头部打 `A`、B 在尾部打 `B`,收敛结果是 **`"AHelloHelloB"`** —— 不是丢字符,是**整段被复制**。因为 `set_text_and_marks` 做 `remove_range(0,len)` + `insert(0,全文)`,两个副本各自删掉自己看到的 `Hello` 再插入自己的新串,合并后两次插入都留下、两次删除只消掉了那一个原始 `Hello`。
  **原条目把修法指错了方向**:它写「字符级 API 已在但编辑器热路径不用」,读起来像要改编辑器发什么(所以标 L)。真正的修法在**镜像怎么落**——编辑器照旧发整块文本,`set_text_and_marks` 改成写**最小拼接**(`text_diff::utf16_text_diff`),两个写者就落在互不相交的区间上。编辑器一行没动。
  两处镜像都改了(**双表示**:yrs 在 `doc.rs`,yjs 在 `mica_ydoc.dart`),用**同一张用例表**在两端各测一遍。偏移是 UTF-16 单元且不切开代理对(emoji / CJK 扩展 B)。
  **顺带暴露的耦合**:旧的全删重插**顺手把格式也清了**,而插入会**继承相邻字符的属性**——所以最小拼接后追加到粗体后面会变粗体。现用 `insert_with_attributes(clear_all_attrs)` 显式不继承(既有测试 `join_into_prev_merges_text_and_marks` 当场抓到了这个)。
  ~~**残留(这才是 phase2 §12 说的最大风险区)**:marks 仍然粗粒度~~ ✅ **已做(2026-08-04)**:写 marks 改成只写**真正不同**的区间(`marks_diff_format_ops`,两端镜像)。切点取 run 边界 ∪ mark 边界,相邻同 delta 的段合并;删除变成对该区间的显式 `Null` —— 「这段不再加粗」第一次能在不顺带说「别处也都不加粗」的前提下表达。**实测影响面与原判断不同**:并发**新增**格式在旧代码下靠 yrs 属性合并侥幸已经是对的,真正坏掉的是**删除**那一类(stash 掉改动后 `an_unbold_does_not_erase_a_concurrent_italic` 与 `a_concurrent_format_elsewhere_does_not_resurrect_a_removed_bold` 变红)。更新体积顺带变小(2000 字已有格式时加一条 italic:80 → 43 字节)。**验证已补齐(2026-08-04)**:`flutter test` 1124 全过;`just web-e2e` 全部断言通过,含「两个 web 会话经真服务端收敛」与「A 的编辑到达 B」—— 这是 web 那半(`mica_ydoc.dart`,web-only,VM 测试碰不到)唯一的端到端验证。〔跑的时候先失败了一次:`no CDN fetch for engine resources`,是我用了裸的 `flutter build web`,少了 CI 用的 `--release --no-web-resources-cdn`,不是代码回归 —— justfile:173 早写着这个 flag 要跟着每一次 web 构建。〕**整条已完成,发版时搬去 roadmap-done.md。**
  验证:mica-core 8 条并发用例 + 两端各 6 条差分用例;`cargo test --workspace`(带 DATABASE_URL,api-server 135 全过);`just web-e2e` 全过(浏览器 yjs 与服务端 yrs 经真 WS 收敛,用的是重建后的 bundle);桌面真机实测打字/CJK/emoji/加粗与取消加粗、重启后落盘一致。(残留 M–L) `[需后端]`

- ~~**P2-M4 云同步流未真正建**~~ ✅ **主干早已上线**(2026-07-29 对代码核实,此条整条过期)—— `sync.rs` push_update 写流+fold、`catch_up_document` 按 since_rid 续传+剪枝缺口自动 Rebootstrap、`diff_from_base` SV 兜底;WS `sync.bootstrap/pull/push` 三 handler(`ws.rs:336-440`)+ 客户端 `_pullPayload(since_rid+sv)` 消费;真 PG 集成测试 `sync_pg.rs`。**它一直被记成未建,把整棵依赖树都记歪了** —— 实际解锁的下一步是 op 模型退役(见「数据生命周期」)。
- 🟡 **M-R 收尾**(2026-07-29 核实:4 项里 3 项早已落地)—— ~~C3 坏更新自愈+schema 版本~~ ✅(`store.rs` SCHEMA_VERSION=6 + 太新拒开 + 每 blob CRC-32 + yrs panic 包成 CorruptDoc;客户端坏副本冷 bootstrap 自愈、坏 remote 封顶熔断);~~D2 同步健康态~~ ✅(`sync_status.dart` → _SyncBadge + fault banner);~~A3 会话持久化 e2e~~ ✅(`cloud_sync_integrity_test.dart`:未 ack 编辑跨重启重推)。~~D1 尾巴~~ ✅ **已做(2026-07-30),M-R 整条关闭** —— `lib/swallowed.dart`:`swallowed(tag)` 累加、`swallowedCounts()` 出不可写快照、`swallowedSummary()` 出一行给 bug 报告。5 处带注释的故意丢弃接上了(`cloud_ws_ready`/`cloud_ws_stream`/`cloud_ws_uri`/`presence_ws_ready`/`presence_ws_stream`/`ai_ws_ready`),**丢弃行为一个字没改** —— 改的只是「丢了多少次」不再无从得知。**刻意不接 `onFault`**:那是同步故障横幅的入口,而连不上服务器是**状态不是故障**,把普通离线送进去等于给一个 app 已经处理正确的状态贴红标。可见面在 Settings → 诊断,**仅在非零时出现**(每次都显示「无」只会训练眼睛跳过它,而那一行不在本身就是同一个意思),且**不受诊断开关门控** —— 没有内容要记录,价值全在「事后能回头看」,而那恰恰是提前打开开关不可能的场合。测试:`swallowed_test.dart` 5 条(含快照不可写穿),外加在 `sync_reconnect_token_test.dart` 那条既有测试上挂了**接线断言** —— 纯模块单测证明不了接线,已实测撤掉 `swallowed('cloud_ws_uri')` 它立刻变红。**已知空白**:web 上 Settings 的诊断区整段隐藏(`diagnosticsSupported=false`,没有文件系统),所以 web 目前**没有**读回计数的地方 —— 与既有诊断故事一致,不另开口子。
- ~~**离线→在线 blob 自动 reconcile**~~ ✅ 已做(2026-07-29,核实于 2026-07-30)—— 原文「`_reconcilePendingUploads` 全仓唯一调用点在 onReady」已假:现在 3 个调用点,`_onCloudOnline` 那一侧也扫 blob 了(`main.dart` 里 onReady、活动文档重连、`_sweepPendingOutboxes`)。
- ~~🆕 **重连复用过期 token → 永久退避循环**~~ ✅ 已修(2026-07-29,核实于 2026-07-30)—— `uri` 由 `final Uri` 改成 `final Future<Uri> Function()`,每次连接尝试重新求值,3 处构造点全部迁移;长开会话那一处会先 `await _ensureFreshSession()`。回归测试 `test/sync_reconnect_token_test.dart`(钉的是「每次尝试都重新问一次 URI」,不是「能连上」)。~~**服务端那半仍未做**:socket 建立后不再校验 exp,没有「exp 到期 close(4401)」心跳~~ —— ✅ **2026-08-03 已做**(`fd509f2`,见本文件安全小节「长连 WS 超 token TTL 不再认证」)。〔存档是原文留档,但一句已经变假的「仍未做」正是本次整顿要消灭的东西,所以补标注而不是改写。〕
- ~~🆕 **web 端在浏览器不报 locale 时启动即崩**~~ ✅ **已修(2026-07-30)** —— 触发条件定位到 `navigator.language === "C"`(POSIX 风格,非合法 BCP-47)。逐一遍历确认:`C` **CRASHED**,而未指定 / `''` / `en` / `en-US` / `zh-CN` / `en_US` 六种全部 BOOTED —— CI runner 的系统 locale 恰是 `C`。抛点在**引擎内部**的 `new Locale`(`RangeError`),Flutter 的 Dart 源码与 pub cache 里都搜不到这句原文,所以 Dart 侧根本捕不到。于是修在能修的那一层:`web/index.html` 里、`flutter_bootstrap.js` **之前**一段内联脚本,**仅当 `navigator.languages`/`language` 里没有任何合法标签时**才用 `en` 兜底;已经像语言标签的值原样保留,所以不会改变真实用户拿到的语言(实测那六种一个都没被改动)。web e2e 第 7 组断言守着,并实测过:从产物里摘掉守卫它立刻变红并打出原始错误。原文如下 —— headless Chromium(CI runner 上未指定 locale)加载页面后抛 `Error: Invalid argument(s): Incorrect locale information provided`,以 JS `pageerror` 形式逃出 —— 即发生在 `runZonedGuarded` **之前**、引擎层的 locale 解析阶段。后果:`main()` 走不到 `registerYjsSelfTest()`,`window.micaYjs*` 三个钩子全是 undefined,`document.body.children` 只剩 1 个(canvas 外壳)—— **整个应用没起来,而 console 里一条错误都没有**(未捕获异常不是 console message,是加了 `page.on('pageerror')` 才看见的)。本机 Chrome 撞不到,它带正常 locale。**尚未定位到具体哪一行**:`loadPersistedLocale` 只做 `Locale('zh'|'en')`,抛不出这个;`ArgumentError` 以 JS 异常形式出现,指向引擎 / `intl` 的系统 locale 探测。e2e 侧已用 `newContext({locale:'en-US', timezoneId:'UTC'})` 钉死 —— **那是给 harness 的确定性,不是这个 bug 的修复**。真实影响面待评估:locale 被隐私工具剥掉或环境异常的用户,可能只看到一个白页且无任何提示。(S-M,纯客户端)
- ~~🆕 **登录页「连不上服务器」会永久粘住**~~ ✅ 已修(2026-07-30)—— 两半都做了:**自动**有界退避重探(2s / 5s / 12s,够覆盖冷启动和「我刚把后端起起来」,然后停 —— 登录页无限探测是没人要的后台任务),**手动**在 `unreachable` 时才出现一个重探按钮(绿点旁边挂刷新按钮只会招人乱点;预算用完后它是唯一的回头路)。`dispose` 里取消定时器 —— 登录页恰恰是最容易在网络调用途中被 pop 的那一屏。复用已有 i18n key `commonRetry`,不新增。5 个回归测试(`sign_in_pane_test.dart`),并实测:撤掉 `_scheduleRetry` 后其中 3 个立刻变红。原文如下—— `SignInPane._probe()` 只在 `initState` 跑一次,失败后唯一的重试出口是「切到本地模式页再切回来」(`sign_in_pane.dart` 那段注释自己记了半个:「在真机上撞到过:开着这个屏才启动后端,行里一直说连不上」,当时只补了切 tab 这一路)。冷启动那一下网络/DNS 未就绪就会红着不动,而几秒后登录完全正常 —— 用户看到的就是「说连不上但我能登进去」。生产侧无关:连续 6 次 `GET /api/health` 全 200,DNS 5–9ms、总耗时 42–366ms,对 4s 超时有两个数量级余量。修法:给那行状态一个重试出口(点一下重测)+ 失败后退避重试;别再依赖运气。(S,纯客户端)
- ~~**双向 state-vector 协商**~~ ✅ 已做(校准复核)—— P4-3:`ws.rs:508` `client_sv.and_then(|sv| sync::diff_from_base(base, sv))` 按 client SV 发最小 diff,base_message delta 分支 + 单测 `base_message_sends_delta_only_when_sv_yields_one`。
- ~~**broadcast lag 触发整档重载**~~ ✅ 已做(校准复核)—— 客户端 `_resyncFromLag` 发 `sync.pull` 带 cursor+SV 增量续拉,非整档重载。(`cloud_sync_session.dart`)
- ~~🆕 **`client_out_of_date` 客户端零处理 → 被跳过的更新永久静默丢失**~~ ✅ 已做(校准复核)—— `cloud_sync_session.dart:467` 收到 `code:'client_out_of_date'`(无 ack_id)即 `_resyncFromLag()` 触发 pull/bootstrap 补洞;server 侧 `ws.rs:170` 发 notice。
- ~~🆕 **离线 outbox 按文档滞留:重连后只有当前打开的文档会推送**~~ ✅ 已做(5b7536a)—— 上线/重连(`onServerConnected → _onCloudOnline`)跑 `_sweepPendingOutboxes`:枚举云视图,跳活跃文档,对每个有非空 outbox 的云文档起短命 headless `CloudSyncSession`(persistence=该 doc 的 store)connect→drainOutbox→dispose。桌面 only;串行 + 单例锁 + best-effort + 双检跳活跃 + 空 outbox 不连;blast radius 有界(mis-drain=幂等/超时不损坏)。**注**:纯客户端编排、组合已测原语,无新增自动化测试(端到端需真 WS+多文档集成环境),待实机冒烟。(`main.dart` `_sweepPendingOutboxes`)
- ~~🆕 **协议无版本协商 / 无最低版本闸门**~~ ✅ **已做(2026-07-29)** —— 客户端在 WS URL 上声明 `v=<版本>`(`kSyncProtocolVersion`,现为 1),服务端 `check_protocol` 对照 `MICA_WS_MIN_PROTOCOL` 判定,太老的拒以 `client_too_old`(稳定机器码,客户端据此提示"请更新"而不是"请重新登录")。
  **三个刻意的设计点**:① **默认地板 0,谁都不拒** —— 闸门必须在需要它之前就存在,上线当天就开始拒会打死所有还没更新的桌面安装;要挡的恰恰是那批**不带版本**的老客户端,等到 S4 再加声明就晚了。② **判定排在鉴权之前** —— 否则一个 token 恰好过期的老客户端会先拿到 `unauthorized`、被支去重新登录,登录完重连再被同样拒掉,循环;版本是公开参数,不必等在密钥后面(端到端实测:不带 v + 坏 token 返回 `client_too_old` 而非 `unauthorized`)。③ **加性演进不许 bump** —— 版本号只标记"老客户端活不下去"的破坏性变更,为兼容改动动它会逼出没必要的升级。
  两端各有一条对称断言钉住版本号一致(`the_current_version_is_one` / 「版本号跟服务端对齐」),防它们在两种语言里无声漂移。(`ws.rs` `check_protocol`, `sync_client.dart`)
- ~~🆕 **Web IndexedDB 被驱逐 → 未推送离线编辑静默蒸发**~~ ✅ 已做(60b8b67)—— `WebIdbDocStore.open` 首次打开时 best-effort 调 `navigator.storage.persist()`(js_interop 绑定 StorageManager),请求持久化存储、显著降低驱逐概率;guarded 每会话一次、fire-and-forget、缺 API/拒绝均降级。(`web_idb_doc_store.dart` `_requestPersistentStorage`)
- ~~**M-R 收尾:更细的「离线/重连中」状态提示**~~ ✅ **2026-08-03 核实:这是一条重复条目** ——
  它指向的「云文档离线/未同步状态零指示」早在 2026-07-26 就完成了(三态徽标 + 心跳,
  见本文件「客户端质量与兜底」小节)。一条只写着「见另一条」的待办,在另一条被勾掉时
  **不会跟着变** —— 交叉引用不是链接,是复印件。
- ~~客户端自动重连~~ ✅ 已做(branch `feat/cloud-auto-reconnect`,退避重连,§13.1)。

- ✅ **长离线重连:背压 + 合并都已关闭**(① 2026-08-03;② 08-05 做了又撤、08-06 重做)——
  ① web 侧无界 ✅(内存 outbox 走同一个 `_pushWindow = 64`)。
  ② 合并 ✅。**量**(`offline_reconnect_merge_measurement`,`#[ignore]`,手动跑):
  **200 条 2885→66ms(43.6x)**、字节 3426→908,10/50 条分别 210→13ms、519→13ms。
  乘数是**攒了多少条**、没有上界,与写放大(乘数是文档大小、有上界)不是一回事。

  **这条留着是因为它错了两次、方向相反 —— 两次都是"没读就当结论用"**:
  - **做的时候**写「协议不用动 —— 合并后用最高 clock 当 id,ack 推进到那里」,**没读 ack
    推进逻辑**。真实路径 `while (_ackedAhead.remove(pushed + 1)) pushed++` 只沿**逐条被
    ack** 的连续前缀走:合并推送以 id 50 被 ack 时 clock 1–49 从没单独 ack 过,前缀断在 1,
    **outbox 永远排不空** → 整条回退(5aa9740)。
  - **撤的时候**写「前置是改 ack 语义,那是协议改动,不是优化」,**没读服务端怎么用那个
    id**。`ws.rs` 把 `envelope.id` 当**不透明回显**,从不解释它 —— 该语义完全活在客户端,
    `WS_PROTOCOL_VERSION` 一动没动。**这句把本条挡了整整一个版本**,而且不会有任何机制
    去证伪它(乐观的假设会被 CI 抓到,悲观的不会)。展开见 `docs/dev/lessons.md#3`。

  **最终做法**:`_runFrom` 记住每次推送覆盖的 `(from..through]`,ack 按**区间**走连续前缀;
  `_deMergeFrom` —— 合并推送被拒时回退到区间起点、**逐条重发**,把「指认是哪条编辑」的能力
  买回来(粒度只在顺利时花掉,一出问题立刻买回来);`_mergeMinRun = 8`,只在真积压时合并
  (30c6da6「无条件合并打断逐条重试」的教训)。
  **闸门**:`cloud_sync_integrity_test.dart` 加两条回归,并做 mutation 验证 —— 把 ack 推进
  换回旧走法,「重连积压一次推完」当场变红且是 `drainOutbox` 超时,正是当初那个症状。
  上次红了六次没人看,是因为误以为这批只能在 CI 的 Windows 设备上跑 —— **本机跑得起来**
  (`just test-integration`;若报 `Error waiting for a debug connection`,先杀掉残留的
  `mica_flutter.exe`)。

## 安全

- ~~🟠 **compose 的注册默认已改对,但要下一版才到生产**~~ ✅ **已到生产(2026-08-04 实测)** ——
  0.13.13 就是那一版,且按条目预判走的正是 `just deploy-prod`(compose 变了会被 sha256 指纹
  校验拒)。**三处实测**:仓库与**节点上的** `docker-compose.yaml` 都已是
  `MICA_REGISTRATION_ENABLED: "${MICA_REGISTRATION_ENABLED:-}"`(透传空 → 代码 fail-safe
  默认 = 关),容器里 `printenv` 为 `false`,`.env` 那行仍在。
  **所以防线不再只剩 `.env` 一层**:哪天有人清理 `.env` 或换机器忘了写,代码默认会接住它,
  而不是静默打开注册。
  〔这条正是维护规矩第 2 条的标本:它写的是「要下一版才生效」,发版当天就变假,而**没有任何
  东西会响** —— 2026-08-04 逐条盘点时才核出来。〕(S)

> 上一轮安全 review 的落地清单。自托管一上公网,前几项是硬底线。
> 2026-07-22:refresh/rotation/改密撤销已落地(勾除);新增分享页 XSS、AI 密钥外泄、
> SSRF 等此前漏网的高危项。

- ~~🆕 **公开分享页存储型 XSS → 窃 token → 账号接管**~~ ✅ 已做(200c3b1)—— 分享响应加严格 CSP(`SHARE_CSP`:`default-src 'none'`、无 `script-src` → 内联 script + `on*` 处理器全挡)+ raw HTML 纵深净化(`strip_unsafe_attrs` 剥 `on*`/中和 `javascript:` URI,81ff653)。双层。(`documents.rs:2235/2244`, `markdown/lib.rs:3600`)
- ~~🆕 **分享链接在页面进回收站/「永久删除」后仍对外可读**~~ ✅ 已做(200c3b1)—— `public_share_page` 渲染前 `fetch_document_view`(过 `is_deleted=false`)→ 删/purge 后返回 None → 统一 404。(`documents.rs:2211`)
- ~~🆕 **任意登录用户可改全局 AI 配置 base_url → 服务端密钥外泄 + SSRF**~~ ✅ 已做(200c3b1)—— base_url 钉死服务端配置 / 忽略用户输入。(`ai.rs`)
- ~~🆕 **`files/import-url` 服务端抓取任意 URL —— 盲 SSRF**~~ ✅ 已做(200c3b1)—— 私网/元数据地址黑名单 + 解析后校验(测试 `ssrf_guard_blocks_private_and_metadata_addresses`,files.rs:670)。(`files.rs`)
- ~~**无 refresh / 无撤销的 24h JWT**~~ ✅ refresh + rotation + reuse-detection + `revoke_family`/`revoke_user_sessions` 已落地;access JWT TTL 默认 **24h→1h**(`config.rs`,4a3042a),把「本该失效的 token 仍可用」窗口从 24h 压到 1h(客户端透明续期,无感)。更强的即时吊销(per-user token-version 表)仍可选,但收益已大幅下降。
- ~~**改密不失效旧令牌**~~ ✅ `change_password` 已 `revoke_user_sessions`(`auth.rs:246`);唯一残留是被盗 access JWT 在剩余 TTL 内仍活(同上,靠缩 TTL/token-version 收口)。
- ~~**登录/注册/refresh 无限流**~~ ✅ per-IP 令牌桶 + 全局 Argon2 并发门(`rate_limit.rs`);反代后取真实 IP 走「XFF 从右跳私网」对双跳(Traefik+nginx)/单机都对,自研无依赖。refresh 也纳入 per-IP 限流(但不占 Argon2 门——它不 hash,占了会饿死登录)。**WS 建连有意不限**:已 token 鉴权、低威胁,共享桶会误伤「同时开多文档」——按「不要过度设计」先不做并记因(CLAUDE.md 协作约定)。
- ~~**鉴权逐 handler 手写、非中间件**~~ ✅ 已做(校准复核)—— `auth.rs:618` `scope_guard` 是 router-wide **默认拒绝**中间件 + `is_public` 白名单;新路由默认已鉴权。
- ~~**CORS 全放行**~~ ✅ prod 默认拒跨源(`cors_layer`,4a3042a),`CORS_ALLOWED_ORIGINS` 放行指定 origin,dev 仍 permissive;顺带修了「prod 一直以 Development 运行」(compose 缺 `APP_ENV`,727ebab)——否则收紧在 prod 不生效。
- ~~🟠 **compose 的注册默认已改对,但要下一版才到生产**~~ ✅ **0.13.8 上线**(2026-08-02)——
  同一版还带上:`JWT_SECRET` 生产环境拒绝占位/过短的值(模板不再发一个能用的 `change-me`)、
  备份编排从 shell 收进 `mica-cli backup`(部分成功不再静默 —— 缺一条腿默认让整次备份失败)、
  对象字节 rclone 直传 OSS、`pg_dump` 去 gzip 让 rustic 能去重、搜索能找到文件夹并回传
  `parent_view_id`、页面菜单的「复制页面内容」与「复制路径」、CI 新增 container job。
  **已做**:节点 `.env` 补了 `RUSTFS_S3_*` / `OSS_BLOB_BUCKET`;上线后首跑三条腿全部 `ran`
  (database / content / objects),对象字节第一次有了异地副本。**0.13.7 作废**——它的
  `images (cli)` job 挂在我写的 rclone 阶段上(见 `deploy/Dockerfile.cli` 注释),那一版
  只出了 api/web 镜像,修好后重发 0.13.8。下面留档原文 ——

- ~~**长连 WS 超 token TTL 不再认证**~~ ✅ **已做(2026-08-03,`fd509f2`)** —— 过期前建的 socket
  曾可授权数小时:每个 HTTP 请求都重读一次 token 所以每次都校验 `exp`,而 WebSocket 在 upgrade
  时认证一次就再也不看。现在 `session_from_token` 一次解出 `(user_id, exp)`,socket 自带一个
  到期即关的定时器,关闭码 **4401**。三个刻意的点:①**定时器只装一次、不被流量重置** ——
  忙碌的 socket 不能靠「一直在说话」把过期会话续命;②`time_left` 已过期返回 `None` 而非巨大
  duration —— `u64` 反向相减会环绕,环绕出的 deadline 就是「永不关闭」,恰好把这个 bug 原样
  复活,测试专钉它;③**4401 而非 1008** —— 4000–4999 是应用自己的区间,客户端必须能把「换新
  token」和「服务器连不上」分开,后者该退避,前者等再久也不会自己回来。**客户端无需新分支**:
  `_reconnectAttempts` 收到有效帧即归零、重连时 URI 供应器先 `await _ensureFreshSession()`,
  这条路本就通。活栈实测(`tool/ws_expiry_smoke.dart`,TTL=20s):第 19 秒收到
  `4401 "token expired"` —— 单测证明不了定时器有没有装在活路径上,`run_connection` 只有经过
  真 upgrade 才到得了。

- ~~**桌面 token 明文存 prefs(无 DPAPI)**~~ ✅ **已做(2026-08-03,`13d7dfa`)** —— 会话 token 与
  refresh token 一直明文躺在 `{APPDATA}/mica/prefs.json`(实测改动前 access 165 / refresh 72
  字符,直接可用)。现在 Windows 上过 DPAPI `CryptProtectData` 落盘,密钥绑 Windows 用户账户:
  拷到别的机器、或以别的用户读,都解不开。四个决定:①**`dart:ffi` 直绑 crypt32.dll,零新依赖**
  (两个调用+一个 struct,紧挨着已有的 `window_snapped_win.dart`;要替代它的 secure-storage 包
  会在每个平台拉 plugin 去解决一个只存在于一个平台的问题);②**按 key 名判定机密**,不让调用方
  显式选 —— 显式 `saveSecret` 只保护「有人记得调它」的键,下一个 token 键会一直明文躺着,
  按名字判定是默认保护、忘了也朝安全方向失败;③**`protect` 幂等**,这是写迁移时抓出的真坑 ——
  迁移每次冷启动都跑,非幂等则第二次启动二次加密,`unprotect` 只剥一层返回 `dpapi1:` 字符串
  并作为 `Authorization` 头发出去,失败现场跟成因完全不像;④**解不开返回 `null` 而非密文** ——
  那是 profile 被拷走的情形,正确答案是登录页。**迁移**在首次读取时一次性做(不等下次写入:
  做那次写入的是登录或刷新,一个一直登录着的用户会把明文留到会话结束,而那正是要关的窗口);
  旧明文仍可读,**升级不以重新登录为代价**。**边界**:DPAPI 挡不住以该用户身份运行的代码
  (它同样能调 `CryptUnprotectData`)—— 桌面上没有方案挡得住,系统钥匙串也一样;消除的是
  **离线副本**。非 Windows 桌面老实降级明文,`secretsAreEncrypted` 把这件事说出来。
  **单向性(2026-08-03 实测补记)**:0.13.10 加密过 token 之后,**回滚到旧版会被登出** ——
  老版本不认 `dpapi1:` 前缀,把密文当 token 用,认证失败退回登录页。**不是数据丢失**
  (笔记都在,重登即可),但它是这条改动的真实后果,而当时只想到了「向前兼容」那一半。
  撞见方式很偶然:想用安装版(0.13.9)驱动另一个功能的验收,发现它退到了登录页。
  单测 7 条在真 DPAPI 上跑过;端到端实测:迁移后为密文(527/399)、键数不变、**登录态完好**
  (工作区 733 页加载)—— 只加密而读不回来等于把用户踢下线,两半都要成立。

- ~~**web 凭据:localStorage 明文 + WS token 出 URL**~~ ✅ **两处一起关掉(2026-08-03,`264d018`/`537422d`)**
  —— 它们是同一个问题的两面,一个机制解决:**HttpOnly cookie**。**推翻的前提**:此前的条目和
  代码注释都写着「web 只能把 token 放 URL,因为浏览器 WebSocket API 设不了 header」——
  前半句对,结论错。**WS 握手就是一个普通 HTTP 请求**,同源 cookie 自动跟着走;「设不了自定义
  header」被当成了「没法鉴权」。扒 AFFiNE 源码(`affine_session` cookie,其 WS gateway 测试
  就是从 cookie 取 session)才撞破 —— 正是原则 #6 说的那类假前提。**落地**:服务端 cookie 成为
  token 第三来源(header > cookie > `?token=` 兼容尾巴;头赢 cookie 是有意的 —— 显式的头是
  一次决定,cookie 是环境自带的),login/refresh 下发 `mica_session`+`mica_refresh`,logout 清除
  (**即使 token 已不认识也要清**,否则「退出登录」在最要紧那种情况下是句假话);web 侧机密键
  只进内存并**主动删掉旧版留在 localStorage 的副本**(否则升级只是装样子),WS URL 里不再有任何
  凭据,刷新页面用 refresh cookie 换回内存 token。**CSRF 是本方案引入的新风险**,按最小充分解
  做单层 `SameSite=Strict`(token 只从 cookie 读取、不与环境状态组合);**边界写进注释**:哪天
  API 与 app 不同源,这套推理要重做而不是往上加。**活栈端到端抓到一个单测抓不到的缺口**:
  cookie 只加进了 `scope_guard`,而 `user_id_from_headers` / `ai_ws::token_from` 自己取 token、
  不走中间件 —— **一半端点认、一半不认比全都不认更糟**,故障是逐端点的,读起来像服务器时好时坏
  (`537422d` 修)。冒烟 `tool/web_cookie_smoke.dart` 14 条断言全过(含「WS 只靠 cookie 建连」)。
  **刻意不测** Chrome 会不会带 cookie:那是同源规范行为,测它要驱动登录表单即自动输密码。

- ~~**弱口令:唯一校验是 `len() >= 8`**~~ ✅ **已做(2026-08-03,`d82f96c`)** —— 原策略放行
  `password`、`12345678` 和用户自己的邮箱前缀。**不是在防暴力破解**(在线猜测早被 per-IP
  令牌桶 + Argon2 并发门挡着),挡的是**不需要猜很多次的那两种**:所有人都在用的那个,
  和用账号自己名字拼出来的那个。形状照 **NIST SP 800-63B**,它对「不要做什么」说得异常
  具体:**长度地板仍是 8、没有提高** —— 提高它是组合规则换马甲,挡不住 `Password123` 却
  会催生套路;不加组合规则、不强制轮换。加的是:常用口令表(内嵌、短、手挑)、**无信息量
  结构**(单字符重复/整串顺逆序/键盘行,抓固定表抓不到的长尾)、**不能用账号自身标识拼**
  (邮箱前缀 + 显示名,双向匹配;**4 字符以下片段忽略** —— 否则姓 `wu` 会把 `powerful`
  一并禁掉,而拒绝好口令的规则只会教人绕过;**邮箱域名不算身份** —— 自托管实例上所有人
  共用一个域)。顺带收掉一处**双表示**:注册与改密各写了一份 `len() < 8`,现在同过一个
  `password_strength::check`;改密的校验放在**验过当前口令之后**,否则未鉴权调用方能探测
  策略。**测试抓到 12 条死数据**:`qwerty`/`letmein`/`monkey` 这些短于 8 的表项永远读不到
  (长度检查先拦),已删并加不变量测试钉住 —— **一个看起来覆盖了它其实覆盖不到的东西的
  清单,比一个诚实的短清单更糟**。**刻意不做**:不查泄露口令库(HIBP k-anonymity 要在注册
  路径上加一次出站 HTTPS,失败即拒则谁都注册不了、失败即放行则检查静默停止生效)。

- ~~**yrs base 无 squash/GC,无界增长**~~ ❌ **2026-08-03 实测为假,整条撤销**(不是做完了,是它
  从来不成立)—— 原文说「只裁 stream 不压 base,长寿文档 base 越滚越大」。**实测**:插入
  40 000 字符后 base 为 40 137 字节,**删除后回到 150 字节**(空文档 123),经 `from_update`
  → `encode_state` 往返仍是 150。yrs 的 doc 用 `Options::default()` 建(`skip_gc = false`),
  加载即回收已删内容,而 `push_update` **每次写都做一趟全档 decode→encode**,那趟 round trip
  本身就是一次 squash。base 里持续增长的只有墓碑 ID 区间与 per-client 状态项 —— 前者按删除
  次数、后者按设备数,都不是「按编辑量无界」。
  **这条的价值不在于删掉它,而在于它与隔壁那条的关系**:「每次 push 重写整档」是真的,
  而修它最显然的办法(改成追加 + 定期 squash)**会把这条不存在的无界增长真造出来**。
  两条曾被(包括我自己在 2026-08-03 的排序里)判为「同根、要一起设计」—— 方向对,内容错:
  **一个是另一个不发生的原因**。已加回归测试
  `base_compaction::deleted_content_does_not_survive_in_the_base` 钉住,并把这段推理写在
  测试文档注释里,改写路径的人会先看到它。

- ~~🆕 **本地工作区没有工作区级搜索**~~ ✅ **已做(2026-08-03,`63617b3`/`283aa16`/`d40986e`)**
  —— 云端搜索靠 `document_yrs_base.content_text` 派生列,本地库没有对应投影,`onSearch` 接的是
  null,搜索框只能诚实地说「本地模式不支持」。**先把风险拆掉再动手**:原条目要碰
  `SCHEMA_VERSION`,而动它就触发 release.md 步骤 4(桌面自动更新后首启就地迁移本地库,写坏 =
  用户笔记打不开)。**加一个可空列是纯增量的,不用 bump**(`doc_version` 先例):老版本打开新库
  只是不 SELECT 这列,新版本把老版本留下的 NULL 当「还没索引」。**没有强制迁移,就没有那条路**,
  也不需要拿真 store.db 冒险。**四条写路径收成一个入口**:`doc_snapshot` 原有四处一模一样的
  UPSERT,云端守「派生列跟着 state 走」靠四处各记一遍同语句 co-write;这里改成只有一个
  `upsert_snapshot` 能写这张表 —— 两列**不可能**漂移,第五条写路径得刻意绕开。比云端更强也更省。
  **派生失败绝不让保存失败**(存 NULL,只是搜不到 —— 笔记是用户的,索引是我们的)。
  **web 保持 `onSearch: null` 且这是对的**:web 没有 on-device store,「这个世界搜不了」和
  「什么都没搜到」是两句不同的话。**过程中抓到两个自己的半成品**:① 插入位置吃掉了
  `list_views` 的 `#[frb(sync)]`,生成出的 `searchLocal` 是同步的 —— 而注释正写着「绝不能同步」,
  看生成产物才发现(注释与代码相反是最难查的一类);② `onOpenSearchResult` 在本地模式是空实现,
  **搜得到点不开**;③ 回填函数写了**没人调用**,真库 indexed=0 —— 每一层单独都对,单测抓不到。
  **实测(真实库 588 快照)**:列已加、版本仍是 6、重启后 588/588 已索引、536 篇有正文、
  日志 0 异常 —— FFI 通道由此实证。Rust 侧 7 条行为测试(通配符字面化、回收站不回来、老库回填、
  snippet 按字符切…),flutter 1070 passed。

## 生产运维与备份 🆕

- ✅ **每日备份增量导出与失败边界**(2026-10-16,v0.13.51,`4e3688d`)——
  按文档权威状态版本导出变化页面,附件按版本复用;逐页下载与暂存,避免整工作区 ZIP 常驻内存。
  缓存仅在成功后推进,保留完整本地镜像供 rustic 去重快照。备份与导出使用操作系统独占锁,
  外部工具有限重试、超时并回收进程组;数据库 dump 成功后才替换旧文件,任一备份分支失败
  会令整轮报告失败。真实 PostgreSQL 回归、HTTP/CLI 增量及附件修复实测通过,
  运行限制与首次全量边界见 [`backup.md`](../ops/backup.md)。

> 2026-07-22 新增小节。节点是单机 docker(阿里云),生产当前处于「盲飞 + 静默失败」态。

- ~~🆕 **备份 sidecar 静默失败无任何告警**~~ ✅ 已做(校准复核)—— `mica-backup-loop.sh:16` 死人开关:成功/失败分别 ping `${HEALTHCHECK_URL}`(healthchecks.io 式),compose 已布线。
- ~~🆕 **Postgres 全库无自动异地备份**~~ ✅ 已做(校准复核)—— `mica-backup.sh:70` `pg_dump|gzip` 进 PGDUMP_DIR、rustic 顺带异地;`Dockerfile.cli` 装 postgresql-client-16。
- ~~🆕 **生产无任何外部探活**~~ ✅ 已做(校准复核)—— `.github/workflows/uptime.yml` cron `*/15` 打 `/api/ready`。
  **⚠️ 2026-08-04 追记:该 workflow 已删除,这条「已做」不再成立。** 实测它 21 小时只跑 12 次
  (应有 84 次),08-03 那次真实故障的整个窗口一次都没跑 —— GitHub Actions 的 schedule 是
  best-effort,把可靠性承诺建在它上面就是这个下场。方向改为 Prometheus,已回到 `roadmap.md`
  作为未做项。**归档只进不出,所以这条留着** —— 它记录的是「当初以为解决了」,而那正是下次
  遇到同类判断时最该读到的东西。
- ~~🆕 **容器 HEALTHCHECK 用不摸库的静态 `/api/health`**~~ ✅ 已做(校准复核)—— `Dockerfile.api:22` HEALTHCHECK + 部署验证均改打摸库的 `/api/ready`。
- ~~**坏迁移的「恢复」流程无文档**~~ ✅ backup.md 加「从 pg_dump 恢复/回滚坏迁移」runbook(停 api→drop/create→zcat|psql→钉旧 tag→health/ready 验证,0d9c404)。
- ~~🆕 **单机兜底部署脚本 `deploy/deploy-from-source.sh` 已漂移**~~ ✅ 已做(2026-07-23)—— 对齐 justfile 权威版:`flutter build web` 补 `--no-web-resources-cdn`(修 CN 运行时拉 gstatic CanvasKit 不可用)、删 stale `--no-tree-shake-icons`、rsync→`rm -rf + cp -r`(Windows 无 rsync);`bash -n` 过。
- ~~🆕 **Postgres 大版本升级路径无文档**~~ ✅ 已做(deploy.md 早有升级 section,0d9c404;2026-07-23 补「PG16 上游支持到 ~2028、这是主动维护任务非顺手改 tag」)。

- 🆕 **磁盘慢渗(降级 low,2026-07-23 复核)** —— 原列 medium,核对后大半已做:① ✅ **日志上限**——compose 5 个服务全走 `*default-logging`(10m×3),最吓人的"日志无限涨"已堵;② ✅ **悬空镜像 prune**——`node-deploy-policy.sh:139` 每次部署 `docker image prune -f --filter until=168h`。**残留(慢渗、低危)**:③ 旧的**带 tag** 版本镜像累积(上面 prune 故意 NO `-a`、只清悬空、留回滚,每版多 3 个带 tag 镜像几百 MB);④ `/data/mica/pre-*.sql.gz` 手动还原点不自动清;⑤ 无磁盘水位告警。云盘几十 GB、慢渗不急。要做就是 `node-deploy-policy.sh` 尾部再加"保留最近 N 版镜像 + N 个还原点"。(S)

## 数据生命周期与增长 🆕

- ~~🟡 **导出不含回收站,回收站页面独有的图片 blob 也不在任何备份里**~~ ✅ **整条为假(2026-08-04 实测)**
  —— 条目写于 blob 备份腿存在之前,之后没人回来核;它自己还留着一句「等 DB 进异地备份再重估」,
  而 DB 那条腿早已做完,重估也一直没做。**三层都核了**:
  ① **生产上回收站的图片根本不会被 GC 掉** —— `blob_gc.rs` 的引用集是
  `SELECT DISTINCT object_id FROM views WHERE workspace_id = $1`,**不过滤 `is_deleted`**,
  注释写明「INCLUDING trashed ones,which is what makes the recycle bin a real grace period」;
  ② **异地备份里有** —— 备份不是两条腿是**三条**:内容导出(确实过滤 `is_deleted`)、`pg_dump`、
  以及一条 **blob 腿**`rclone copy rustfs:<桶> → ossblob:<桶>/<root>`,**整桶逐对象复制,
  完全不看引用关系**,所以回收站的图片与活着的图片一视同仁;
  ③ **实测跑过** —— 节点 `.env` 与 backup 容器里 `OSS_BLOB_BUCKET`/`OSS_BLOB_ROOT` 都在,
  容器日志 2026-08-04T12:12:28 有 `rclone copy ... (objects, no rustic)` 与 `objects: ran`。
  〔教训:这条被"部分完成"的外观保护了很久 —— 🟡 让人以为只是半条没做,而实际上它描述的
  缺口从某一刻起就整个不存在了。否定式条目会静默变假,🟡 的否定式那半也一样。〕(S)

> 2026-07-22 新增小节。多处「删除不真删」+「无界追加」,单节点小盘上会慢慢暴雷。

- ~~**REST/MCP 写路径从不落自动版本快照**~~ ✅ `apply_derived_operations` 复用 push_update 的 auto 版本 INSERT(同事务、10min cadence、30 天;只写版本归档表、不碰双表示红线,6612330;连真 PG 测试)。
- ~~**删除 workspace 永久泄漏其全部 S3/RustFS 图片对象**~~ ✅ `workspaces::delete` 删库前枚举 `DISTINCT object_key` 逐个删存储对象(best-effort、objects-first,6612330)。
- ~~🆕 **`purge_view`「永久删除」只删 views 行**~~ ✅ 已做(927d7f7)—— `purge_view_subtree` 一条原子 CTE 删 views 子树 + 对 document 型视图删 `documents` 行,DB `ON DELETE CASCADE` 随之清空所有 document_* 表(yrs base/快照/版本/op/**分享 token**);blob 靠 blob_gc 惰性回收(去重共享,不急删)。DB 门控测试锁级联。(`documents.rs` `purge_view_subtree`)
- ~~🆕 **新建 / 打开 / 重命名 workspace 一律 500**~~ ✅ 已修(2026-07-30)—— **从首次提交起就坏的**:`Workspace::page_count` 上写的是 `#[serde(default)]`,而那管的是「从 json 反序列化」,这里没人这么用;派生的 `FromRow` 仍然要求这一列,于是所有不 SELECT 它的查询(create / get / update 走的 `fetch_workspace_for_user{,_in_tx}`)解码失败 → `database error: no column found for name: page_count`。只有 `list` 的 SQL 带这一列,所以列表页正常、单个工作区的三个接口全挂。补 `#[sqlx(default)]`。**为什么活了这么久**:单测抓不到(解码只在真行上发生),而已有的 PG 测试没有一个从「短 SELECT」解码 `Workspace`。新增 DB 门控测试 `a_workspace_decodes_from_queries_that_omit_page_count` 同时解两种形状,并已验证撤掉修复它就变红。(S4 端到端实测时撞出来的,与 op 模型退役无关)
- ~~🆕 **op 模型表无界增长**~~ ✅ **整条关闭(2026-07-30,v0.13.4)** —— 曾经每次 REST/MCP 写入都落一整份 jsonb 全量快照进 `document_snapshots` + 一条 `document_updates`,两表全仓无 DELETE。**六步退役全部做完,三张表已从 schema 删除**(migration 0016),文档内容如今只存在于 `document_yrs_base` 一处。六步留档如下 —— 值得留着,因为每一步都有一个「不这么排就会坏」的理由:
  - ~~**S0 删死代码**~~ ✅ —— 删掉 7 个零调用者函数(文档只点名了 `create_named_version`/`restore_snapshot`,实际排查还有 `list_updates`/`list_versions`/`fetch_version`/`fetch_snapshot`/`fetch_snapshot_by_version_seq`)+ 随之成为孤儿的 `VersionRecord`,共 ~245 行。
  - ~~**S1 补齐「只走 op 模型」的路径**~~ ✅ —— **这是退役真正的拦路虎**:`create_document`/`transfer_view`/`clone_view` 三条只写 op-model 快照、不建 yrs base,全靠 `ensure_base_tx` 的惰性桥在首次编辑时**从快照**现造 base。而那座桥正是退役要拆的东西 —— 直接停写快照,这些文档首次编辑就 404。现已在三处提交后补 `bootstrap_base`(best-effort,与 import 两条路径同款),新文档一出生就有 base。回归测试 `a_created_document_owns_a_yrs_base_immediately`(真 PG 门控)。
  - ~~**S2 存量体检 + 回填**~~ ✅ **已完成并在生产跑完**(v0.13.3,2026-07-29)——
    上线后日志 `yrs base backfill: built 1428 base(s)`,复量 `missing_base = 0`、
    `document_yrs_base` 2307 → **3735 = 文档总数**(1428+2307 一篇不差)。**S4 的前提
    (每篇文档都有 base)现已成立。**原始量数与实现说明:
    **3735 篇文档里 1428 篇(38%)没有 yrs base**,但**全部都有快照**(0 篇两头皆空),
    所以全部可回填;`document_snapshots` 3973 行/22MB、`document_updates` 238 行/440kB、
    `document_yrs_base` 2307 行/24MB。实现 `sync::backfill_yrs_bases`(形状对齐已有的
    `backfill_content_text`:keyset 分页、可重入、坏行 warn 跳过)。**放后台 spawn 而不是
    阻塞启动** —— content_text 那条只走 migration 0012 留空的行,这条要走每一篇缺 base 的
    文档,阻塞会把 `/api/ready` 压到部署误判失败;而且它只是给 S4 铺路,惰性桥今天照常工作。
    并发安全:`ensure_base_tx` 是 `ON CONFLICT DO NOTHING`,和惰性路径抢同一篇也不会重复或损坏。
    **部署时注意**:这是带数据改动的上线(会插 ~1428 行),按规矩先落还原点。
  - ~~**S3 协议版本门**~~ ✅ **已做(2026-07-29)** —— 见「可靠性与同步」同名条目。闸门**默认惰性**(地板 0,谁都不拒),S4 时把 `MICA_WS_MIN_PROTOCOL` 抬到 1 即生效。
  - ~~**S4 停写**~~ ✅ **已做(2026-07-30)** —— `apply_derived_operations` 不再 INSERT
    `document_updates`/`document_snapshots`(yrs base + `workspace_updates` 成为唯一记录),
    `insert_initial_snapshot`/`insert_root_snapshot` 整个删掉,换成事务内的
    `sync::seed_base_tx`:create / import / transfer / clone 四条路径**和 `documents` 行同一个
    事务**建 base —— 比 S1 那个提交后 best-effort 更强,不存在「文档已存在但没内容可读」的窗口。
    `current_payload` 翻成 base 优先、快照仅作兜底(生产已 `missing_base = 0`,该分支预计永不触发,
    留到 S5 删表)。另外两处不改就会坏:`ensure_base_tx` 原先无快照即 404,现改为从
    `documents.root_block_id` 种空页;WS `send_bootstrap` 原先 `latest_snapshot(...).ok_or(())?`
    —— 停写后**每个新文档一连就断**,现发 `snapshot: null`(客户端本来就只取 `connection_id`)。
    回归测试 `a_write_no_longer_grows_the_op_tables`(写前写后各数一次两表行数 + 确认内容真落了)、
    `a_document_with_no_snapshot_builds_its_base_from_the_documents_row`。**实测**:本地跑 0.13.3
    走完注册→建页→写→导出/大纲/搜索/重开→WS bootstrap→import→clone,全工作区
    `docs=3 bases=3 snapshots=0 updates=0`。**注**:`seed_document` 那批夹具没挂 —— 快照兜底接住了,
    它们现在测的是「遗留文档仍可读」这条路,故意留着。
  - ~~**S5 删表**~~ ✅ **已做(2026-07-30)** —— migration `0016_drop_op_model.sql`。删前量到的生产存量:
    `document_snapshots` 3973 行 / **22 MB**(整库 71 MB 的三分之一)、`document_updates` 238 行、
    `document_versions` **3 行**。三者都不含可达数据:快照是 base 的冗余副本(S2 回填已把每一份折进
    base);`document_updates` **零读者**(`sync::pull_document_updates` 读的是 `workspace_updates`,
    同名不同表);`document_versions` 是 op 时代的命名检查点,被 0009 的 `document_yrs_versions`
    取代后**再没有任何代码读过**,那 3 个名字在产品里早就看不见了。**DROP 顺序固定**:
    `document_versions` 必须先删,它的 `snapshot_id` 是 `ON DELETE RESTRICT`,不然删快照表会被依赖挡住;
    刻意不用 `CASCADE` —— 本 schema 最具破坏性的一次迁移,不该带「静默」这个属性。
    读侧同批撤掉:`current_payload` 的快照兜底、`ensure_base_tx` 的快照分支、`latest_snapshot{,_tx}`、
    两个 DB 行结构,以及 `backfill_yrs_bases`(它的源表就是被删的那张,留着只会给无 base 的文档造空页)。
    回归测试 `the_op_model_tables_are_gone`(直接查 `information_schema`,谁再把表建回来就红)+
    `a_write_round_trips_through_the_base_alone` + `a_document_with_no_base_opens_as_an_empty_page`。
    **改造夹具时挖出两个哑测试**:op 快照把 `data` 当 jsonb 逐字返回,所以 backlink 夹具里那些
    **没有 `start`/`end` 的 link mark** 照样能被扫到;yrs 把 marks 存成文本 format,`marks_from_data`
    会丢弃无区间的条目 —— 补上真实区间后,`a_self_link_is_not_a_backlink`(断言「为空」)才从**空转通过**
    变成真的在测那条过滤。
  退役完成。(M) `[需后端]`
- ~~🔴 **未闭环:配额在生产还不可调**~~ ✅ **已闭环(0.13.6,2026-07-30 上线并在节点核实)** ——
  `deploy-prod` 从 tag 取 compose + sha256 指纹校验,所以 `81276a2` 那行必须发一版才生效;0.13.6 就是那一版。
  **生产实测**:容器里 `MICA_WORKSPACE_QUOTA_BYTES=` 已存在(空 = 走代码默认 1 GiB),
  即「设了到不了进程」这个根因消失。同批把允许清单缺的另外 8 个变量也补齐了(见「开发者体验」小节
  catch-up 常量那条),**`MICA_WS_MIN_PROTOCOL` 从此才真的可设** —— S4 那句「抬到 1 即生效」在这之前是空话。
  **仍未在生产实测的一半**:极小配额→拒绝→带 `workspace_quota_exceeded` 的三态,需要一个已登录账号发真上传,
  agent 手上没有凭据;本地三态实测过(3000 放行 / 6000 拒 / 边界 4500 放行)。要在生产补这一刀,就是
  `.env` 临时设小值 → `docker compose up -d --no-deps api` → 用自己的账号传个超限文件 → 复原,窗口内会误伤真实上传。
  原文如下 —— `MICA_WORKSPACE_QUOTA_BYTES` **没有**进
  `deploy/docker-compose.yml` 的 api `environment:` 块,而那是一份**显式允许清单**:没列进去的
  变量到不了进程。0.13.5 冒烟时抓到 —— 节点 `.env` 把配额设成 5000,一个 6000 字节的上传仍被
  接受。**当前生产状态**:配额在生效,但锁在代码默认的 1 GiB、不可调(不算失去保护,只是没有
  可调性)。修复已在 main(`81276a2`),但**重启不生效** —— `deploy-prod` 从 tag 取 compose,
  且 deploy 有 sha256 指纹校验(一个版本不能配着不属于它的 compose 部署),所以必须发 0.13.6。
  另外**生产侧只验证了「1 GiB 默认在生效」这一半**,极小配额那次因这个 bug 没跑成;本地是三态
  实测过的(3000 放行 / 6000 拒并带 `workspace_quota_exceeded` / 边界 4500 放行)。
  一般化教训:**加配置项要同时接三处** —— `config.rs` 读、compose 透传、文档写。
- ~~**`document_yrs_versions` 过期清理只挂在「该文档自己 push 撞 cadence」**~~ ✅ blob_gc 6h 循环加全局 `DELETE ... expires_at IS NOT NULL AND < now()`(只命中 auto、不碰命名检查点,6612330)。**残留**:`list_yrs_versions` 仍不过滤 expires_at(6h 扫前的过期行可能短暂现于面板,极小)。
- ~~🆕 `blob_gc.rs` 注释预设了一个不存在的「回收站保留期」~~ ✅ 已修(2026-07-29)—— 原文写 effective margin 是 "recycle-bin retention + this",而回收站根本没有 retention 这个量;改成如实说明它是 [0, 用户手动清空) 的不定时长。
- ~~**`refresh_tokens` 只增不删**~~ ✅ blob_gc 6h 循环加 `DELETE ... expires_at < now()-7d`(6612330)。
- ~~🟡 **账号删除功能不存在**~~ ✅ 已做(18300d1,2026-07-23)—— `delete_account` 事务级联(密码门控 + 跨他人 workspace RESTRICT 阻塞回滚 409),详见「产品与公开发布合规」小节;级联顺序备忘 deploy.md 早有(0d9c404)。
- ~~🔴 **异地备份里根本没有数据库**~~ ✅ **当天补上(2026-07-30)** —— 节点 `.env` 接上
  `MICA_BACKUP_PGURL`(不需发版)、重建 backup 容器、手动跑一次完整备份;
  `rustic snapshots --filter-label _pgdump` 从 **`total: 0`** 变成 **1 个快照(23.7 MiB)**。
  数据库第一次有了节点之外的副本,DB 的 RPO 从 **∞ → ≤24h**。
  **残留**(均已在 `docs/ops/dr-plan.md` 立项):① 对象字节仍只靠内容导出间接覆盖,定了走 rclone
  直传 S3(要发版);② `pg_dump | gzip` 让 rustic 的 dedup 几乎失效,该改成不压缩交给 rustic 压;
  ③ **端到端恢复演练没人走过,RTO 至今无答案**;④ 跨账号第二份**已拍板不做**(用户判断概率够低)。
  下面留档原始发现,因为它是「机制写好了但没人接线 + 监控对此是绿的」这类失败的标本 ——
- ~~🔴 原始发现:**每日备份是「只有内容」的**~~(2026-07-30 生产实测,**推翻了本条更早的表述**)——
  原文说「2026-07-22 起每日备份走全库 pg_dump(label=_pgdump),回收站页面的文本+CRDT 历史在备份里」,
  **是假的**:机制在 `mica-backup.sh` 里写好了,但节点 `.env` **从来没设过 `MICA_BACKUP_PGURL`**,
  脚本因此按设计降级、打一条 WARN、只备内容。取证:今天备份日志原文
  `WARN: MICA_BACKUP_PGURL unset — skipping pg_dump (content-only backup, no DB disaster recovery)`,
  且 `rustic snapshots --filter-label _pgdump` = **`total: 0 snapshot(s)`**(全仓 170 个快照)——
  不是最近坏的,是一次都没跑过。**后果**:异地只有 22 个工作区的 Markdown+图片;账号、成员关系、
  CRDT 编辑历史、版本检查点、**评论**(独立表,正文里一个字都没有)、分享 token 全都只存在于
  节点本地盘,而 DB 的唯一副本是**发版前手工落的** `/data/mica/pre-*.sql.gz`(与 DB 同盘)。
  节点盘一坏 = 这些永久消失。**为什么活这么久**:死人开关对它是**绿的** —— 跳过 pg_dump 是一次
  *成功*的运行,监控抓得住「备份没跑」,抓不住「备份少备了一半」。**修法一行**(节点 `.env` 加
  `MICA_BACKUP_PGURL`,不需发版)+ 配套让降级不再算成功。完整方案、威胁模型、RPO/RTO 见
  **`docs/ops/dr-plan.md`**。

## 编辑器与功能广度

- ✅ **完成(2026-10-30)**:`dbd1a254`。剩余三项做完:快捷键 `Ctrl+T`(新标签页打开页面选择器)/ `Ctrl+W` / `Ctrl+(Shift+)Tab`,四处同步,编辑器与单元格的 Tab 不再吞带 Ctrl/⌘ 的 Tab;窄壳(<768)用顶栏的标签数按钮代替 34px 标签栏;标签持久化(用户 2026-10-30 拍板按 AFFiNE):只存元信息,重启后后台标签是标签名,首次激活才 bootstrap。顺带修了从侧栏打开页面时 `DocTab.workspaceId` 没打标的问题。拖拽排序/固定/撤销关闭仍不做。Web 构建上 Playwright 实测:开两个标签、刷新后两个都回来且当前页不变;390px 宽时顶栏切换器列出标签、可切换/关闭/新建。**快捷键只能在桌面端生效,本轮没有在桌面真机按过**(有组件测试)。
  以下为原条目原文:

- 🆕 **多标签页(new tab):同时开多个页面、来回切换**(2026-08-08 用户提)——
  AppFlowy 与 Notion 都有:点页面可「在新标签页打开」,顶部一排标签,面包屑跟着当前标签走。
  **参照系明确,按 CLAUDE.md #6 先扒 AppFlowy 的实现再动手**(它是 Flutter 同构,约束最接近)。
  重点看它**刻意没做什么**,以及标签状态存在哪一层。
  **这不是 UI 贴一排按钮,三个已识别的结构问题**:
  ① **导航模型是单数的** —— `_selectedView` / `_selectedBootstrap` 全局各一份,标签要求每个
  标签各自持有一份(含滚动位置、编辑器状态、未提交的改名等)。
  ② **CRDT 会话的生命周期** —— 现在一次只为「当前文档」开一条 WS(`_reconcileSync` 会 dispose
  上一条)。N 个标签是要 N 条连接,还是只有前台标签连、后台标签退成只读快照?**这是最贵的一个
  决定**,直接关系内存与服务端连接数,别在写 UI 的过程中顺手选掉。
  ③ **格式工具栏会被挤**(用户当场就点出来了)—— 标签行与工具栏抢同一条横向空间。多半要给
  工具栏单开一行,那又要重新算编辑器的可用高度。
  **另需想清**:标签要不要持久化(重启后恢复)?窄壳(`kNarrowShellWidth` 以下)怎么退化?
  与刚做完的「定位/新建落点」规则如何共存(在新标签打开是否改变定位)?(L)

  **2026-08-08 已扒 AppFlowy(commit `5cf3a36`),两个问题有答案了**:

  - **结构(答①)**:`workspace/application/tabs/tabs_bloc.dart` 里 `TabsBloc` 持
    `List<PageManager>` + `currentPageManager`;`PageManager`(在
    `presentation/home/home_stack.dart`)**每标签一个**,内部装一个 `plugin`。UI 是
    `home/tabs/tabs_manager.dart`(栏) + `flowy_tab.dart`(单个),关闭走
    `TabsEvent.closeTab(pageManager.plugin.id)`。顺带:它**支持固定标签**
    (`indexOfFirstUnpinnedTab` 的插入逻辑)。
    **关键差异**:它的 per-tab 状态不是「一个 view id」,而是一整个可实例化的
    `PageManager`。Mica 的 `_selectedView`/`_selectedBootstrap` 是**全局单数字段** ——
    所以加标签对 AppFlowy 是自然的,对 Mica 不是,**真正的工作量在把这两个字段收成一个
    可实例化对象**,不在标签栏本身。

  - **生命周期(答②的一半)**:`PageManager.setPlugin` 里
    `if (newPlugin.id != plugin.id && disposeExisting) _plugin.dispose();` ——
    dispose **只发生在「这个标签换了内容」**。切换标签不走这条路,只改
    `currentPageManager`,其余 `PageManager` 与其 plugin **原地留着**。
    即 **N 个标签 = N 个活着的实例,后台不降级不断开**。

  **⚠️ 但这一条不能照抄。** AppFlowy 敢这么做是因为同步走本地 Rust 后端,多开一个文档
  几乎没有远端成本;**Mica 的云工作区每个文档是一条真 WebSocket**,照搬就是「开 8 个标签
  = 8 条常驻连接 + 8 份 CRDT 内存」。这是 Mica 特有的约束,AppFlowy 没有 ——
  **CLAUDE.md #6 说的「相同约束下」在这里不成立,所以它的答案只能参考不能采纳。**

  **2026-08-12 又扒了 AFFiNE(commit `26c515e`),它的答案跟 AppFlowy 完全不同**:

  - **标签不在 app 里,在 Electron 主进程里** ——
    `apps/electron/src/main/windows-manager/tab-views.ts` 的 `WebContentViewsManager`,
    **每个标签一个 `WebContentsView`**(独立渲染进程,各自 `loadURL` 到
    `/workspace/<id>/<docId>`)。一个标签 = 一整个 app 实例。
  - **web 版压根没有标签**:`desktop/components/app-container/index.tsx` 里
    `LayoutComponent = BUILD_CONFIG.isElectron ? DesktopLayout : BrowserLayout`,
    浏览器版直接用浏览器自己的标签页。
  - **标签持久化(答上一轮"仍未扒"之一):有。** `tabViewsMetaSchema`(zod,
    `main/shared-state-schema.ts`)写进 `globalStateStorage`,重启恢复。
  - **恢复是懒加载的**:启动只 `showTab(activeWorkbenchId)`,其余标签**只有 meta 没有 view**
    (`tabsStatus$` 里 `loaded: views.has(w.id)`),点到才 `loadTab`。但一旦加载**就不再卸载**
    —— 只有 `setBackgroundThrottling(true)`(Chromium 后台节流,停 timer/rAF,**不断连接**)。
  - **关标签(答另一半)**:不允许关最后一个;延迟 500ms 再 dispose「避免闪烁」;dispose 是逐级
    升压的 `close(waitForBeforeUnload:true)` → 等 1s → `forcefullyCrashRenderer()` →
    `close(false)`;有 `closedWorkbenches` 栈支持**撤销关闭标签**;固定标签不会被隐式关掉。
  - **一个标签里还能再分屏**:`WorkbenchMeta.views: WorkbenchViewMeta[]`,`separateView`
    把分屏里的一个 view 拆成新标签。

  **⚠️ 最重要的一条 —— 上一轮那张表的共同前提是错的。**
  AFFiNE 的同步**不是每文档一条连接**:`common/nbstore/src/impls/cloud/socket.ts` 里 socket 是
  **按 endpoint 缓存的进程内单例 + 引用计数**(`SOCKET_MANAGER_CACHE` / `refCount`),
  `space:join` 只带 `spaceType`/`spaceId`,**`docId` 是消息里的一个字段**
  (`space:push-doc-update` / `space:broadcast-doc-update`)。一个渲染进程里开多少文档
  **都只有一条连接**。
  Mica 是 `/ws/workspaces/{workspace_id}/documents/{document_id}`(`routes/mod.rs:28`),
  `document_id` 在 upgrade 时绑死、一路传进 `run_connection`(`ws.rs:70`)——
  **「N 个标签 = N 条 WS」是 Mica 自己的连接粒度造成的,不是多标签的固有代价。两个参照系都没有
  这个约束。** 这正是 CLAUDE.md #6 点名的那类错误:给「几选一」之前先问这些选项的**共同前提**
  验证过没有。所以表加第四行:

  **✅ 2026-08-12 用户拍板:第三种(全连但设上限 ≤3,超出按 LRU 降级)。** 已实现
  (`kMaxLiveSyncTabs` / `tabsToPark`,`lib/doc_tab.dart`)。第四种仍是长期正解,见表末行。

  | 方案 | 代价 |
  | --- | --- |
  | 全连(照抄 AppFlowy) | 简单、切换零延迟;连接数与内存随标签线性增长 |
  | 只前台连、后台留快照 | 连接恒为 1;切回要重连 + 重新 bootstrap,有可感知延迟且后台内容是旧的 |
  | 全连但设上限(如 ≤3,超出按 LRU 降级) | 兼顾,但多一套 LRU 要维护 |
  | **改连接粒度:一条工作区连接多路复用文档**(AFFiNE 的做法) | 连接恒为 1、无降级、无 LRU、切换零延迟 —— **长期正解**;但要动协议两端(路由、`run_connection` 里的文档态、服务端广播分组)并升 `WS_PROTOCOL_VERSION`(该机制已就位:`check_protocol` / `ws_min_protocol`)。**明显比标签栏本身贵** |

  倾向:**先按第三种做标签,第四种日后单独改** —— 粒度换掉时标签这层不用重写,所以不必为了标签
  先做完协议改造。但如果打算做第四种,**别把 LRU 做复杂**,它是过渡件。

  **已落地(2026-08-12,commit `9d97ce7` / `20b458f` + 本轮)**:`DocTab` 模型、标签栏、
  右键「在新标签页打开」、切换/关闭、≤3 全连 + LRU 降级。

  **本条剩下的**:
  - 键盘快捷键(Ctrl+T / Ctrl+W / Ctrl+Tab)—— 加了要**四处同步**(见本文件"快捷键"约定)。
  - 窄壳(`kNarrowShellWidth` 以下)标签栏怎么退化,尚未处理。
  - **标签是否持久化仍未拍板**。AFFiNE 有(zod schema 进 globalStateStorage,且恢复是懒加载);
    AppFlowy 未确认。
  - 标签拖拽排序、固定标签、撤销关闭 —— 两家都有,我们**都没做,也没需求**,先不做。

  ✅ **已真机验过(2026-08-12,v0.13.18 发版前)**:常驻标签栏、右键「在新标签页打开」、
  `+` 菜单(新建 / 挑一个已有页面)、切换、关闭。原先这里写着「未在真机实测」——
  那种否定式条目只会静默变假,所以发版时当场核掉。

  **答③(格式工具栏被挤)—— 两家做法相反,但都不是「给工具栏单开一行」**:
  - AFFiNE:标签行是**整宽一行,压在侧边栏上面**(JSX 结构
    `desktopAppViewContainer` → `desktopTabsHeader` + `desktopAppViewMain`(sidebar + main))。
    而且这行**不是纯增量** —— 侧边栏开关与前进后退按钮搬进了标签行的 `left` 槽
    (`<AppTabsHeader left={<SidebarSwitch/><NavigationButtons/>}/>`),把自己占的高度赚回来一部分。
  - AppFlowy:`TabsManager` 在 `HomeStack` **内容列内部**(侧边栏右边,带 `menuSpacing` 左内边距),
    侧边栏保持满高。
  - 另:AppFlowy 切标签时**主动 unfocus 编辑器以收起浮动选择工具栏**
    (`home_stack.dart` 的 `onIndexChanged` 注释原话)—— 这条与横向空间无关,对我们直接适用。

  **所以③的前提也要修正**:标签行是**纵向**多占一行,**不与格式工具栏抢横向空间**,
  用户当时担心的「估计要新开一行放格式工具栏」按两家的做法并不需要;真正要重算的是编辑器可用**高度**。


- 🟡 **web/桌面端批量移动(多选)。** 服务端 `batch-move` 已在 0.13.19 落地,CLI 和 MCP 都能
  用了,**客户端一行没接**。真正的工作量不是调接口,是多选交互:选中集合与"当前打开页"
  两个概念要共存、进入多选的手势在 web 和桌面不一样(同一套代码两端跑)、现有 `Draggable`
  携带的是单个 view 要改成携带集合。**动手前先扒 AppFlowy / AFFiNE**(同为页树 + 两端同构),
  重点看有没有谁**刻意不做**多选。建议先用 CLI 跑一轮真实的批量整理,再据此定 UI。
  〔原在 `roadmap.md` 的「导入 / 批量整理」小节;这里没有那个分类,归到最近的一档。〕

  **2026-08-27 整条关闭**(用户提需求 → 同日落地,`8dcb0d9` / `adb1ca5` / `60b3020`)。
  条目建议的「先扒 AppFlowy / AFFiNE、重点看有没有谁**刻意不做**」照做了,而且**答案就是
  「都刻意不做」**:AppFlowy 侧栏根本没有多选(开着 feature request);AFFiNE 只在扁平的
  "All docs" 列表里用复选框做;连需求的参照物 Windows 资源管理器,也只在**右侧扁平面板**里
  多选、左边目录树里不行。三家躲的是同一件事 —— 树里「从这儿选到那儿」一旦跨父级就没有确定
  含义(中间的文件夹算不算?它们**折叠着**的子节点算不算?)。**用户拍板的规则是绕开而不是
  回答**:Shift 只在同一父级、同一段连续可见行内成段,跨父级退化成单点加选。理由与三家的对照
  写在 `docs/features/shortcuts.md`(那里才是读的人会去的地方)。
  条目里「`Draggable` 携带单个 view 要改成携带集合」这句预判准确,但它**不是**工作量大头。

  落地面:Ctrl/Shift 多选 + 选中态、右键批量菜单(删除 / 移动到工作区 / 复制到工作区,带计数)、
  多行拖拽(三种落点全保留,合并特效是「一叠卡片 + 数量」而不是渲染 N 行 —— 五行会盖住落点
  指示器,而那是唯一告诉你会落在哪的东西)、搬运目标可以是**目标工作区里的文件夹**。
  服务端顺带做了原子批量搬运(`POST .../views/batch-transfer`,N 个根一个事务),契约见
  `docs/dev/api.md`;`also_moving`(`ad0a239`)随之退役。

  **三件事值得留在这里,因为都是"看起来做完了"之后才发现的**(完整教训在 `docs/dev/lessons.md`):
  ① 规则里能算错的部分全抽成了纯函数、41 条测试全绿,**而装配好的 app 里它是坏的** ——
  Dart 级联的参数在 `clear()` 之后求值,累积每次读到空集。错的不是函数,是它上面那一行,
  而那行住在测试够不着的 State 里。修法是把有状态的累积搬进 `TreeSelection`。
  ② 我为它写的第一版回归测试**放错了防守位置** —— 把 bug 原样放回去,测试照过,因为它护的是
  测试里自己写的驱动逻辑。
  ③ 用户报「Shift 选范围没生效」:平常点击把**锚点**也清掉了,于是范围选只在「先 Ctrl 点一下」
  之后有效 —— 而那是开始一段范围最不常见的方式。我那 13 条测试**每一条都以 Ctrl 点击开头**,
  于是最常用的路径一次都没走过。

  **web 端验收(2026-08-27,用户手动)**:Ctrl 多选、Shift 范围选、右键批量菜单、多行拖拽,
  四项全过。桌面端由我实测(截图在那次会话里)。两端都验过,这条整体闭环。

  ⚠️ **但它没有 web 端的自动化回归测试,而且短期内做不出来** —— Playwright(CDP 合成事件)
  送不进 Flutter web 的「修饰键 + 点击」,详见 `lessons.md`「自动化测试也会造假阴性」。
  我在这上面白烧了五次 web 构建去追一个不存在的 bug,最后是用户用真键盘推翻的。
  逻辑层由 `tree_selection_test.dart`(纯函数 + `TreeSelection`)和
  `document_list_item_test.dart`(行的手势上报)守着,**两端共用同一份**;web 上没被守住的
  只有「浏览器把修饰键交给 Flutter」这一段管道。要让它可自动化测,得给多选加一条不依赖
  修饰键的入口(如行首复选框,AFFiNE 就是这么做的)—— 那是产品决定,不是测试决定,
  所以**没有为此留待办**。

- 🆕 **`Esc` 清空多选做不了,未拍板要不要为它上全局键盘处理器**(2026-08-27)——
  三种绑法全写过全实测全是死的(树本地 `Shortcuts`/`Actions`、给树加 `FocusNode`、
  `_appShortcuts`)。**探针给出的根因**:按下 Esc 时焦点在**页面路由自己的 scope** ——
  那是整个 shell 的祖先,而 Flutter 从焦点节点**向上**分发,于是 shell 内部注册的任何快捷键
  都看不到这个键。要做只能上全局 `HardwareKeyboard` 处理器,**代价是它会在对话框、行内改名
  正拿着 Esc 时一起触发** —— 那是另一个决定,不是顺手补全。
  今天清空选区走「点任意一行」或「点树下方空白区」,两条都实测可用;文档里**没有**留下这个
  按不动的键(`shortcuts.md` 写的是为什么没有)。(S)

  **2026-08-28 整条关闭**(用户拍板做,连同一起报的新问题:「点侧栏外选区也不释放」)。
  上了全局 `HardwareKeyboard` 处理器;当时记的代价用两条守卫解掉,守卫抽成纯函数配 4 条
  测试(`escClearsTreeSelection`):对话框在上(路由非 current)不清、行内改名中不清。
  处理器**只观察、永不吞键**,所以没有第三条「编辑器拿着 Esc」守卫 —— 查找栏/斜杠菜单照常
  收到自己的键,双方都是「关掉一层」,同时发生无害。
  「点侧栏外清选区」补在**已有的**外点 Listener 上(它本来只清「定位」)—— 两个状态、
  同一条规则,一开始只接了一半。对话框和右键菜单住在 Overlay、点它们不经过这个 Listener,
  所以批量菜单开着时选区不掉。快捷键四处同步照做:设置页快捷键表加 Esc 行(zh/en),
  `shortcuts.md` 的「为什么没有」段反转成「为什么这样做」。
  **真机验证 2026-08-28 用户做的**(dev 版连本地栈):点编辑器清、Esc 清、批量菜单开着不掉,
  三项全过。必须真机,因为这个键的历史就是「三种该生效的绑法全是死的」——
  纯函数测试钉得住守卫,钉不住「handler 真的被调到」。

- 🟡 **评论**(2026-07-26:**服务端 + 渲染 + API 三层已闭环,剩面板 UI**)—— 锚点=yrs sticky index 存独立表(`comment_threads`/`comments`,migration 0014),**正文 Markdown 一字不动 → round-trip 红线零改动、评论永不进导出**。已落地:锚点原语 `sticky_for_range`/`resolve_range`(2672201,8 单测)+ store 层与 5 个端点(354f946,gated on `commenter`——能评论但不能改正文)+ **Postgres 集成测试 8 项 CI 真跑**(736639c,含"锚点经 push_update 落库后仍随文字位移")+ 客户端 API 层(af03743,6 单测)+ **渲染期高亮**(08f221d,**纯 paint、绝不 relayout**,5 widget 测证明 caret 几何不变)。**Phase 1 已闭环**(f3bf181):评论面板(`ui/comment_panel.dart`,9 widget 测)+ 右键「添加评论」(offset 用 UTF-16、只看 `onAddComment` 不看 `canEdit`,故 commenter 能评论不能改正文)+ main.dart 接线(`onReady` 拉取 → 过滤 `isHighlightable` → `commentHighlights`;变更后重拉,服务端是锚点/orphan 唯一真相源;拉取失败只是没评论、文档照常打开)。**残留仅观感**:Dialog 形态/面板宽度/图标位置/高亮浓度/跨块高亮 需 `just app` 或发版后真机看一眼(清单见 `docs/features/comments-plan.md`「待真机确认」)。**实测修正了设计假设**:yrs 保留 tombstone,删掉锚定文字后锚点**仍能解析、只是塌缩成零长** → orphan 判定必须"解不出 **或** 塌缩"两者同等对待(只信 None 会漏掉最常见的删除情形)。**建议(suggest mode)**仍有意另立项(正文内 overlay,与评论不共用存储)。(残留 M)`[需后端]`
  **2026-08-03 整条关闭**:残留的「仅观感」五条真机清单跑完(`cdf4aec`),两条结论与原文相反——
  跨块高亮**横跨所有块都画了**(原文写「只画起始块」),跨块评论也能正常创建;我第一次测出的
  「跨块做不出来」是**右键点在了行间空白**,三项菜单统一门控在 `insideSelection`。面板形态由此
  从模态 Dialog 改成**右侧常驻栏**(`d345b6a`,照 AFFiNE),再与大纲合并成同一右侧栏的标签页
  (`6a8b1e1`);0.13.11 发版实测。Phase 2 与建议另立新条,见 `roadmap.md`。

- ~~无暗色模式~~ ✅ **已做**(v0.13.2,2026-07-29):语义色 token 层(`ui/theme_tokens.dart`,AppFlowy 式角色分组)贯穿外壳 / 自绘画布(挂 `EditorAppearance.tokens`)/ 语法高亮(`_Rule` 存角色,emit 时解析)/ mermaid(merman host theme + mermaid.js themeVariables);跟随系统或设置手切,冷启动在 runApp 前就位。**位图与记忆化缓存的 key 都带调色板**(公式/mermaid 栅格、代码 span memo),否则浅色下烤出的产物会画到深色页上。
- ~~**文档内查找/替换缺失**~~ ✅ Ctrl+F 查找栏(导航/计数/当前匹配高亮)原已具备;2026-07-22 补齐**替换**(`replaceRange`/`replaceAll` 走既有 op 路径,9fe9ae8)+ F3/Shift+F3。**全部匹配高亮**有意不做(要动 render.dart 加第二遍选区叠绘,超 MVP)。
- ~~**行内数学未排版**~~ ✅ 2026-07-16:`$…$` 真排进行里(基线对齐、随字号缩放),公式为不可进入的原子(`inline_atoms.dart`,render-architecture.md Decision 4)。

- 🟡 **表格**(2026-07-22 复核:原描述大幅失实)—— 实测:**富行内单元格**(粗体/斜体/行内代码/链接,cell 存可重解析 md 源码、两端渲染+编辑,`cellDisplaySpan`/`CellEditController`)与**矩形/行列选区**(跨格拖选、点行/列把手选整行列、Ctrl+C/X 复制为 TSV+HTML、Delete 清空、Esc 清除)**本来就能用**;本轮仅补 **Shift+点击扩展选区**。**合并单元格有意不做**——8 家同类(Notion/AFFiNE/AppFlowy/Outline/siyuan/Joplin/logseq/anytype)调研定论:合并与「Markdown 权威 + round-trip 不变量」在 GFM 下**架构级互斥**(siyuan 能合并因它放弃了 md 权威;Joplin 同约束只能冻单向 HTML;Logseq/Notion 干脆不做)。要做只能另开 HTML 逃生舱块退出 round-trip,是独立决策。块级单元格/列宽 GFM 表达不了,同样不做。

- 🟡 **页面属性/标签**(**M1 已完成**,2026-07-22)—— 走 front matter 权威路(调研定论:同类 md 权威系均如此,见 `docs/features/page-properties.md`)。**M1 全部落地**:① 数据/权威层——Rust `crates/markdown/src/properties.rs`(解析扁平子集 + 类型推断 + 外科式写回,round-trip 不变量经用户批准从字节保真降为规范化子集稳定)+ Dart 镜像 `properties.dart`,两端逐条测试一致(Rust 9 / Dart 10 全绿);② 页头属性面板 `property_panel.dart`(读 root 块 `data['front_matter']` → 类型化编辑:文本/数字/日期文本框、勾选、tags chips 增删 + 增/删属性 → 编辑经 `onApplyOperations` 单入口自分派写回 root 块,local/cloud-CRDT/cloud-REST 三模式通用,无需穿层新回调);flutter build windows 通过。tags = `tags:` list 属性。**Obsidian-lite 闭环已完成**:增删改属性(类型 text/number/checkbox/date/list)、tags chips、**可搜**(属性值折进 content_text,list 值以 `#值` 存)、**tag 点击精确跳页**(搜 `#值` 只命中真正带该标签的页,ce13cef)、**默认隐藏在页头 ⓘ 图标后**(不占版)+ **AppFlowy 式面包屑路径**(579272f)、AFFiNE 式紧凑面板(7379444)。**故意不做/另立项**:① 数据库视图级「按属性筛选/排序/看板」——是 Notion 数据库那套,与 markdown 权威+round-trip 架构互斥(要豁免 md 权威,AFFiNE/siyuan 路),独立大决策;~~② 存量页要下次编辑才索引属性~~ ✅ **v0.13.14 顺带关掉,不是单独做的**:migration 0019 把每行 `link_targets` 置 NULL,而回填条件是 `content_text = '' OR link_targets IS NULL` —— 于是**每一行的 content_text 都被重新推导**,其中就含 front matter 的属性值。生产快照上做过哨兵验证(把某行 content_text 改成哨兵、link_targets 置 NULL,跑真回填后哨兵被覆盖)。存量页无需逐页编辑即可搜属性;③ 日期选择器 UI(现文本输入)。**数据库视图(带类型列/筛选/relation)另立项**——与 markdown 权威+round-trip 架构互斥,要么破双表示红线要么豁免 md 权威(AFFiNE/siyuan 路),是独立大决策。(L) `[需后端]`

- 🆕 **评论 Phase 2 + 建议(suggest mode)**(2026-08-03 立,Phase 1 整条已归档)—— Phase 1 已闭环并
  经真机验收(评论栏、跨块高亮、锚点随文字位移),整条见 `roadmap-done.md`。**原本没做的三件,②③ 已于 2026-08-06 拍板不做(理由见提交信息),① 已做**:
  ~~① **orphan 模糊重锚**~~ ✅ **已做(2026-08-06)**:列表端点解不出锚点时按 `quote` 重锚
  (`mica-core/quote_match.rs` + `comments::anchor_state`),命中则原地换 sticky 字节、
  `orphaned` 回 `open`;不确定就**保持 orphan**(错锚比没锚更糟)。**真正的高发因由与原文写的不同**:
  不是"文字被删",是 `set_blocks`(任何 REST/MCP 写入、任何版本恢复)重建每个块的 text 对象 ——
  正文一个字没变,整篇的锚点全死。文字真被删时依然找不到,thread 照旧是 orphan;
  (① S,已完成;②③ 2026-08-06 拍板不做,理由见那两次提交)

- 🟡 **结构块 callout/toggle/embed** —— **callout 已做**(GFM alert `> [!TYPE]` 5 类型,复用 quote 扁平模型、round-trip 干净、记分牌未降,e7ff038)。**残留/定论**(2026-07-22 调研):① **toggle** —— **已拍板(2026-07-29):分两步,先做渲染层折叠 UI**。关键区分:`<details><summary>` 是**合法的 CommonMark/GFM raw-HTML block**(GitHub 官方推荐写法),属于"我们的解析器没接住",**不是**像合并单元格那样"标准 md 表达不了"——所以**不适用**那条的「红线不做」先例。现状比参照产品还弱一档:AppFlowy(原生 `toggle_list` block)和 AFFiNE(`collapsed` 做成 list/heading 通用属性)**编辑器里都有可点的折叠 UI**,只在导出 md 时降级;我们是连折叠 UI 都没有,`<details>` 源码当代码块摆着。~~**第一步(S)**~~ ✅ **已做(2026-08-03)**:纯渲染层折叠上线,`code_block`+`raw:true` 的解析/序列化一字未动,折叠态复用 `data.collapsed`(**实测 round-trip 字节不变**:点开折叠只写 `data.collapsed`,服务端读回的 `<details>` 仍无 `open`)。走 `AtomicBlockRenderer` 注册表 —— **顺带关掉了 P3-1**:注册表原本是 kind→renderer 的 Map,而 `code_block` 已被 Mermaid 占住,第二个 renderer 会**静默替换**它、无编译错误;现在是 kind→List,按注册顺序第一个不返回 null 的胜出(`render-architecture.md` 已改)。**但覆盖面比原计划小,原因是解析形态**:`<details>` 两种形态解析结果完全不同 —— **紧凑形态**(不留空行)是**一个** raw 块,已折叠;**GitHub 文档推荐的空行形态**(留空行让正文按 Markdown 解析)因为空行终止 type-6 HTML 块,解析成**三个块**(`<details>+<summary>` / 真正的 Markdown 正文 / `</details>`)。折叠后者要隐藏的是**一段范围**,而 `_layouts[i]` 在渲染器里全按节点下标索引,跳过节点会整体错位 → 得改成「零高度隐藏布局」,牵动选区/光标/命中测试/拖拽把手多条路径 —— **那是第二步的量级,不是第一步的尾巴**。~~空行形态今天仍是「两段源码夹着正文」~~ ✅ **空行形态已折叠(2026-08-06,第二步的渲染那半)**:`AtomicBlockRenderer` 加了一条通用机制 —— renderer 在 `_NodeLayout.absorbs` 里声明它**吃掉了后面哪几个节点**,`performLayout` 给这些节点发**零高度 `hidden` 布局**(不是跳过 —— 跳过会让 `_layouts[i]` 之后全体错位,这正是当初挡住的那条)。`_nodeVisible` 是全部 paint 层唯一的裁剪判据,让它对 `hidden` 返回 false 就一次性关掉了所有绘制。**零高度不够**:四条按下标(而非几何)回答的路径要单独跳过,每条都配了能变红的回归测试 —— `positionAt` 的「点到文档末尾之后」兜底(文档以折叠结尾时光标落进隐藏的 `</details>`)、`dropIndexAt`(零高度的中点会吞掉本该落在下一块的拖放)、`_stepToNode`(它对 **atomic** 节点直接返回 `DocPosition(i,0)`,所以 Down 会停在折叠区里的 divider 上)、`caretRectFor`(远端光标会画在折叠缝上)。逃生口沿用紧凑形态那条但收窄:选区碰到**标签本身**或**被折叠隐藏的节点**才退回源码,展开态正文里打字**不会**把标签叫回来。round-trip 由 `crates/markdown/tests/details_fold.rs` 在权威侧钉死(三块形态 + `data.collapsed` 不动一个字节)。**已知边界**(都与改动前一致,未变差):正文不缩进、没有容器竖线;拖动折叠头只搬走开标签那一块;在折叠后第一块行首按 Backspace 仍会与隐藏的 `</details>` 合并(与改动前同一行为,只是改前你看得见它)。**剩下的第二步(M–L,另议)**:规范子集结构化成新 kind(summary 富文本 + body 复用 `data.li` 扁平容器),非规范形态退回现状直通;成本大头在教导入器反解析真实世界五花八门的 `<details>`。**顺带定论**:折叠状态**是文档数据不是视图状态**——AppFlowy(`updateNode` 事务)、AFFiNE(`store.updateBlock`)、以及本仓库自己的代码块折叠先例(`controller.dart` `toggleCollapsed` 走 `update_block`,但 `collapsed` **从不进 md 字节**)三方一致;`<details open>` 让我们有机会比前两家更彻底(折叠态也能 round-trip),但那意味着"点一下折叠"变成一次真实文本编辑,留到第二步再定;② embed 未做。附:render 注册表 P3-1 对这两种块**不是前置**(仅撞已有 kind 如 Graphviz 时才需)。(各 S–L)

## 平台覆盖

- ~~🟡 **自动更新器不校验下载完整性/哈希/签名**~~ ✅ **整条关闭(2026-08-05)** —— 完整性校验早已做
  (508808e):`installerMatches` 纯函数验 `size` + `sha256`,不符即删 + `updaterIntegrityFailed`,绝不运行。
  **残留 ② 本轮做掉,但不是按条目写的办法**:条目建议「让 release CI 自发 `SHA256SUMS`」—— **评估后否掉**,
  因为它和它所担保的资产**共用同一个信任根**(都来自同一个 release),能改资产的人同样能改 SUMS,不增加
  任何安全性。真正能增加的是签名,而签名是残留 ①,已拍板不做。
  **真正的缺口在别处**:`sha256 == null` 原本是「跳过该检查」,即**静默降级**成只验 size —— 而 size 只
  挡截断,同长度的替换文件直接放行,正是这道闸门要拦的东西。改成**拒绝**:验不了就不运行,让用户手动更新。
  **实测支撑这个选择**:v0.13.13 四个资产 GitHub **全都填了 digest**,所以双重校验今天是生效的 ——
  但那是**碰巧不是保证**,GitHub 哪天不填,什么都不会响(维护规矩第 2 条)。拒绝把这个隐式依赖变显式。
  顺带核过解析没问题:`digest` 带 `sha256:` 前缀,代码已 `substring` + `toLowerCase`,不会误拒。
  既有测试原本把「缺 digest 也放行」钉成了规格,已翻转。`flutter test` 1126 全过。
  **残留 ①(Authenticode 签名)** 见 `roadmap.md` §平台覆盖「Windows 未签名」那条 —— 已拍板不做。

## 客户端质量与兜底 🆕

- ✅ **完成(2026-10-30)**:`f277d1a5` + `08fbe885`。没有按官方建议整体改写为 `OverlayPortal.overlayChildLayoutBuilder`(那要把四个浮层从 OverlayEntry 生命周期改成 OverlayPortal 控制器),而是取同一原理:新 `CanvasFollower`(`editor/canvas_follower.dart`)在**绘制期**读取画布位置并按帧重绘,浮层与 Overlay 之间不再有 follower 层,`TooltipVisibility(visible: false)` 移除。`canvas_overlay_tooltip_test.dart` 去掉抑制在旧实现上复现原断言、在新实现上显示提示且点击命中;跟随滚动的两条旧测试照常通过。Web 构建上用 Playwright 实测:悬停「加粗」显示提示、格式条不动。
  **一个例外**:开启语义树(屏幕阅读器 / Web 无障碍模式)时,提示弹出的播报会抢走编辑器隐藏输入框的 DOM 焦点,
  编辑器失焦、格式条被关掉;所以语义树开启时这几个浮层仍保持 `TooltipVisibility(false)`,即改动前的行为。
  **未在 Windows 桌面真机拖选验证**。
  以下为原条目原文:

- 🆕 **跟随画布的浮层里没有 tooltip 了**(2026-08-12,`_followCanvas`)——
  格式条 / 链接条 / 斜杠菜单 / 单元格编辑器都由 `CompositedTransformFollower` 定位,
  而本版 Flutter 的 `Tooltip` 是 `OverlayPortal`,它的 `_OverlayChildLayoutBuilder`
  **在布局期**就向锚点要 paint transform —— `RenderFollowerLayer` 那时还没有,于是每帧一次
  断言(用户拖选时刷红框,真机栈点名 `editor.dart` 的 `IconButton`)。
  现在整棵子树 `TooltipVisibility(visible: false)`,**代价是这些浮层的悬停提示全没了**。
  Flutter 官方给的正解是把 follower 换成 `OverlayPortal.overlayChildLayoutBuilder`,
  两者都能保住 —— 但那要重写这些条如何跟随画布(`777c07c` / `9c367b2` 正是为了让它们跟随),
  所以单独算一件事。**未拍板**。(M)

  **2026-08-27:Flutter 3.47 把这条从「官方有个说法」变成了官方推荐** ——
  [#188894](https://github.com/flutter/flutter/pull/188894)「Recommend
  `OverlayPortal.overlayChildLayoutBuilder` over Target-Follower」。路径确定了,
  代价没变(重写四个浮层的跟随方式),所以**仍然未拍板**,只是不再需要赌它是不是正解。

  ⚠️ **同版另一条 tooltip 修复不解锁这件事,别混**:
  [#188476](https://github.com/flutter/flutter/pull/188476)
  「keep tooltip position rect alive - fix use after free」修的是**引擎里** Windows
  tooltip 定位矩形的 UAF;我们绕的是**框架层**布局期断言(follower 那时还没有 paint
  transform)。两个不同的 bug,升到 3.47 之后 `TooltipVisibility(visible: false)`
  仍然是必需的。


- ✅ **触摸滑动不再被工作区和目录的排序拖拽抢占**(2026-09-28,v0.13.46,
  `9ae5e30`)—— 两个列表按实际指针类型处理:手指直接滑动滚动,长按后拖动排序;
  鼠标仍按住即拖。13 个相关回归测试通过,390×844 浏览器原生触摸事件实测两份列表
  的滚动与长按排序均通过,未新增依赖。

> 2026-07-22 新增小节。离线功能面做得全,但崩溃/损坏/双开几处兜底缺失会真丢数据。

- ~~🆕 **客户端零崩溃/错误上报**~~ ✅ 已做(校准复核)—— `main.dart:149` `runZonedGuarded` + `FlutterError.onError`,未捕获异常落盘 diagnosticsDir。
- ~~🆕 **本地世界文档损坏 → 静默变空白且自毁恢复检查点**~~ ✅ 已做(校准复核)—— FFI `store.rs` `load_doc` 区分 None/corrupt(throw);`local_doc.dart:56` 捕获即 rethrow `LocalDocCorruptException`,不再 seed+saveDoc+checkpoint(§10 回滚网不再被冲)。
- ~~🆕 **桌面无单实例守卫,双开丢本地文档**~~ ✅ 已做(校准复核)—— `windows/runner/main.cpp:24` `CreateMutexW("Local\\MicaSingleInstance")` + `ERROR_ALREADY_EXISTS` 守卫(fail-open)。
- ~~🆕 **退出路径漏掉编辑器 400ms 防抖文本**~~ ✅ 已做(校准复核)—— `main.dart:1016` `_flushForExit` 先 `await _activeEditorFlush()` 再冲会话/后端。
- ~~🆕 **`prefs.json` 非原子写 + 损坏静默清空**~~ ✅ 已做(校准复核)—— `prefs_stub.dart:64` 写 `.tmp` 后 `renameSync`(同卷原子,含 Windows 覆盖处理)。
- ~~🆕 **编辑器 op 管道 `catchError((_){})` 吞掉本应浮出的 outbox 写失败**~~ ✅ 已做(校准复核)—— `controller.dart` 现 `opFaultCount++` + `onOpFault?.call` 上浮,不再吞(红线 #1)。
- ~~🆕 **云文档离线/未同步状态零指示**~~ ✅ 2026-07-26 完成(69ff98f 地基+信号 / 8e1318d 徽标 / 6832dea 心跳)—— 扒了 8 家(AFFiNE/SiYuan/Logseq/Anytype/Google Docs/Notion/Obsidian/AppFlowy)后定**最小形态**:三态克制徽标(已同步→**什么都不画**、同步中→faint 慢转圈、离线→cloud-off + tooltip),摆文档面包屑右上、**仅云工作区**显示。**不做数字计数**(同类无一家做)、**不可点击/不做手动同步**(AFFiNE/AppFlowy/Anytype 同样没有;mica 本就自动重连 + 自动 flush)。信号从 `CloudSyncSession` 四个真实转移点 emit,推导是纯函数 `deriveSyncPhase`(`sync_status.dart`,4 单测)。**关键补丁**:加了**心跳**(8s ping + 20s 帧静默看门狗)——否则拔网线是 TCP 半开、不发 WS close 帧,`_onDone` 永不触发 → 一直误判在线(用户实测拔线发现徽标不动才暴露);服务端 `ws.rs:267` 本就 `ping→pong`,零改动。〔"别人都没做"的印象来自 AppFlowy:它的 `sync_indicator.dart` 当前是**死代码**(重构后未挂载),且有未关闭的需求 #5729 求做回。〕

- ~~🆕 **换头像后不同步到其他设备**~~ ✅ **已做(2026-08-07)** —— **原条目的建议是错的**,值得记下来:
  它猜「让 `avatar_version` 参与对端的缓存键」,而 `ui/avatar_url.dart` **一直就把版本放在 `?v=`
  里**,缓存键从第一天起就是对的。真正的缺口是**对端根本没有"再拉一次用户信息"这条路径**:
  `session.user` 是登录那一刻的快照,写进 prefs 持久化(`authUser:<origin>`),此后只在 access
  token 快过期(≤1h)时随 `/auth/refresh` 的响应顺带更新。所以重启也不管用 —— 它读回的正是
  那份旧快照;只有重新登录能修,这正是用户观察到的现象。
  **服务端一直是好的,而且早就备好了**:`GET /api/auth/me` 路由存在且返回 `avatar_version`
  (`routes/mod.rs`),但 Dart 客户端**从来没调用过它** —— `models.dart` 里那句注释甚至写着
  「a restart draws the picture on the first frame instead of popping it in after /me returns」,
  那个 `/me` 调用一直不存在。所以这是一条**从未被走过**的路由,不是"改坏了"。
  **做法**:`ApiClient.fetchMe` + `api/profile_watch.dart`(`ProfileWatch`,照 `SessionRefresher`
  的形状写:两条规则 —— **有变化才回报**,否则每次动作都要重建外壳并重写 prefs;**有速率下限**
  (2 分钟),否则挂在用户动作上就是一次点击一个 GET)。挂两处:`_restoreSession` 末尾(修掉
  "重启也不更新")和 `_run()` 末尾(**点开任意一页就走这条**,`_selectView` 本身就是 `_run`)。
  **刻意不做推送**:头像不需要秒级,需要的是"下次看用户信息时能发现它变了"。
  **诚实的边界**:纯发呆的对端(不点任何东西)仍不会更新 —— 没有定时器,这是取舍不是遗漏。
  验证:`test/profile_watch_test.dart` 7 条单测;**并在本地栈上跑了真的两会话回放** ——
  两次独立登录拿到同一快照 `b5bb…`,会话 A 换头像得 `c414…`,会话 B 的 `GET /api/auth/me`
  当即返回 `c414…`,字段名与 Dart 解析器逐个对上,`/api/users/<id>/avatar?v=<new>` 200。
  这条路由此前**没有任何调用方**,所以它是"从没被走过"而不是"坏了" —— 值得真去走一遍。
  `flutter test` 1169 全过,`flutter analyze` 无新增提示。
  **⚠️ 没验到的那一段(别当成验过了)**:两个 `unawaited(_refreshProfile())` 调用点在**跑着的
  桌面应用里真的触发**,只做了读代码确认,没有实机跑过。挡路的是单实例互斥
  (`windows/runner/main.cpp`)—— 同一台机器起不了第二个实例,而 web 那条路子不适用(Flutter web
  画在 canvas 上、`e2e/web_e2e.mjs` 自己就写着不驱动 UI;何况 web 每次刷新都走 cookie refresh,
  本来就不会陈旧)。做成 widget 测试需要把 `ApiClient` 从 `_MicaAppState` 里挖出来做注入 ——
  那是为了测一行 `unawaited` 去改 app 根的依赖结构,不成比例。**真正的确认是用户在他那两台
  设备上看一眼。**(S)
- ~~🆕 **页内查找输入框不接受粘贴与删除键**~~ ✅ **已做(2026-08-07)** —— **根因不是"输入框没拿到
  焦点"**(症状读起来像,原条目也是这么猜的):焦点是对的,问题是**查找栏是编辑器那个 `Focus` 的
  子节点**(`editor.dart` build 里 `Positioned(child: _buildFindBar())` 在 `Focus(onKeyEvent: _onKey)`
  之内),输入框的按键**冒泡**到 `_onKey`,而 `_onKey` 的每一条分支改的都是**文档**。于是
  Backspace 删的是文档(而且删的正是当前匹配 —— 那个选区是 `_revealFind` 自己设上去的),
  Ctrl+V 走 `_pasteFromClipboard()`。**比报的更严重**:粘贴不是"粘不进去",是**粘进了正文、
  覆盖掉当前匹配**。而「框里的内容能复制出去」是**巧合不是功能**:Ctrl+C 复制的是文档里那个
  匹配,它的文本恰好等于查找词。
  **修法是一行守卫**:`if (_findOpen && !_focus.hasPrimaryFocus) return KeyEventResult.ignored;`。
  两个取舍都有理由:① 判 **primary focus** 而不是 `_findFocus.hasFocus` —— 查找栏的图标按钮
  点一下也会拿焦点,那条路径同样吞键;② 用 `_findOpen` **收窄** —— 保证查找栏关着时行为逐字
  不变。放行之后不必自己实现任何编辑行为:Backspace / 粘贴 / 全选都是
  `DefaultTextEditingShortcuts` 给每个 `TextField` 的,**前提只是别在半路把事件吃掉**。
  回归 `test/in_page_find_keys_test.dart` 3 条(退格、Ctrl+V、以及"栏关着时编辑器仍拥有退格"的
  对照)。**实测证明修复必需**:把守卫短路掉,前两条立刻红(查找词还是 `world`、粘贴没进框),
  对照那条仍绿。相邻 10 个编辑器/查找测试 50 条全过,`flutter analyze` 干净。(S)
- ~~🆕 **i18n 漏网**~~ ✅ **已做(2026-08-05)** —— 两处都改了,而且形状和条目描述不同。
  ① **默认页名**:`kUntitledPage='未命名页面'` 是**持久化数据**不是界面文案 —— 服务端拒绝空
  view 名,所以新建页必须带名字,那串中文会进标题、进导出、进搜索。英文用户建页得到中文标题。
  **本来想「存空串、渲染时本地化」,但服务端拒空这条路走不通**,所以改成创建时取
  `l10n.untitledPage`(zh 存「未命名页面」,en 存「Untitled」)。`isUntitledPageName` 本来就同时
  认这两种,无需改动;**常量整个删掉** —— 它的角色已从「那个默认名」变成「一个旧值」,留着只会
  诱人再当默认名用,而那正是这次修的 bug。7 处调用点(其中一处在 `const InputDecoration` 里,
  解掉 const)。
  ② **代码块 AI prompt 全中文**:4 条 prompt 是**发给模型的**,模型用什么语言问就用什么语言答 ——
  英文用户点「解释代码」会拿到中文解释。改成 4 个带 `{code}` 占位符的 l10n 键。
  〔踩了两层转义坑,写下来:先是 arb 里写进**真实换行**导致 JSON 非法;修完又反过来,值里塞了
  `
` 两字符,生成的 Dart 变成字面反斜杠 n —— **而这两次 `flutter test` 都是全绿的**,因为没有
  测试覆盖 prompt 字面量。正确做法是让 JSON 的**值**含真实换行、交给 `json.dumps` 转义,并**去看
  生成产物**而不是只看测试。〕
  **未做且不算漏网**:语言仍只有 en+zh —— 那是支持范围,不是缺陷。
  验证:`flutter analyze` 0 error;`flutter test` 1126 全过;生成的 zh prompt 与原硬编码串语义逐字一致。(S)

## 性能

- ✅ **大工作区目录重建卡顿**(2026-10-12,v0.13.50,`0076b93`)——
  目录按视口创建行,缓存树结构、ID 与可见行索引,避免每行拖拽准备重复扫描整个工作区;
  目录元数据变化时才测量侧栏宽度,并修正远距离搜索定位的行高。生产 `database`
  工作区只读取证为 3,080 页、588 文件夹。3,668 行全部可见的同机 Chrome release
  合成压力测试中,切页后的重建由 2,776 ms 降至 52 ms,同步重建中位数由 2,360 ms
  降至 49 ms;不包含网络,不代表生产默认折叠场景的端到端加速比例。新增 10 项回归,
  完整 1,631 项 Flutter 测试及 Windows 离线/连接服务端集成 CI 通过。边界与证据见
  [`large-workspace-performance.md`](../performance/large-workspace-performance.md)。

- ~~**本地持久化:云文档已增量,纯本地文档仍全量**~~ ✅ **已做(2026-08-03)** —— 纯本地(离线)文档从「400ms debounce 全量 `saveDoc`」改成 append + 定期折叠,与云端同一套机制(`append_update` / `load_doc` 重放 base+log)。**「接线即可」是错的**:`squash` 刻意保留 `clock > pushed_clock`(那些还欠服务端),`trim_updates_through` 也钳在同一个标记上,而**纯本地文档永远没有服务端、`pushed_clock` 恒为 0** → 两条裁剪路径对它都是空操作,照原计划直接改追加会把「有界的全量写」换成**无界日志 + 每次开文档全量重放**,正是本文件 yrs base 那条踩过的形状。所以补了 Rust 原语 `compact_local`(折叠 + 清空全部日志),**守卫写在 store 里而非调用方**:任何有云同步痕迹的文档(sync cursor 非零、或有 remote log 行)一律拒绝——删掉未推送的 outbox 就是静默的服务端数据丢失(红线#1)。顺带两个非性能收益:① **400ms 窗口消失**,编辑在 `applyOps` 返回时就已落盘(此前崩在窗口内静默丢失);② **`loadDoc` 不再会陈旧**,读之前不必记得先 `flush()`(`local_offline_io.dart` 里有 4 处正是为此而 flush,忘一处就导出比屏幕上更旧的文档)。另注意 `compact_local` 必须走 `capture_auto_version`——本地版本历史原本挂在那个全量 `saveDoc` 上,不接就会静默停摆。(`store.rs` `compact_local`, `local_doc.dart`;Rust 3 测 + 集成测试 3 条)
- ~~**长文档性能**~~ ✅ **性能线已闭环**(2026-07-23)—— 设计 `docs/features/editor-virtualization-plan.md`。三刀叠加后每击键 = O(改动块)真推导 + O(N) 平凡重定位:**Phase 1**(da25075)painter 缓存复用,干掉逐帧 dispose+重建全部 TextPainter;**代码高亮记忆化**(7fe1997)未变代码块不再重新分词;**Phase 2**(b750d88)整块 layout 缓存 `_layoutCache`,未变块跳过 marks/span/高亮/rect 全部推导只 `shiftBy` 重定位,dirty 判定用 identity(实证 controller 只重赋值不原地改 text/data)。回归 `test/{painter_cache,code_span_memo,layout_reuse}_test.dart`,全量 728 通过。**残留(L,有意不做)**:真·视口虚拟化(屏外跳过排版)——两条架构约束(performLayout 无滚动偏移、编辑器不自管视口)使其为独立架构项,ROI 仅万级块/超长档,剧本留档待需。
- ~~**图片纹理缓存无逐出策略**~~ ✅ `_imageCache` 改 LRU(64 上限,每帧 touch 可见图、逐出屏外静态图并 dispose,守 lessons.md §5 dispose 时序,253c53f)。
- ~~🆕 **搜索正文靠 `ILIKE` 全表扫,没有文本索引**~~ ✅ **FTS M2 已做并核验(v0.13.32,2026-08-28)** —— 正文匹配从
  `content_text ILIKE` 全表扫改为进程内 `BodyIndex`(`crates/app-core/src/search.rs`,
  查询时按 `updated_at` 增量刷新,纯子串语义)。**拍板依据**(两份调研,2026-08-28):
  `pg_trgm` 双重出局——1~2 字查询无 trigram 可提取、退化为全索引扫描(3-gram 模型固有),
  且 alpine C locale 下 CJK 根本进不了 trigram;`pg_bigm`/PGroonga 能力匹配但要换掉
  钉死的 `postgres:16-alpine` 镜像;同类(AppFlowy/AFFiNE/Notion/Obsidian)全部只做
  单 workspace 搜索、无一家在服务端用 PG 全文检索,AFFiNE 自托管默认就是内存索引。
  **实测**(release,10500 篇 ×2KB 中文,30 工作区,`bench_search_scale` --ignored):
  跨 30 工作区 14~34ms(旧路径 118~167ms 且随文档数线性),单工作区持平,
  稳态增量刷新 3~4ms、内存扫描 1~4ms,预热全量加载 220ms。
  客户端顺势去掉「搜索所有工作区(较慢)」勾选框:当前工作区无结果自动widen到全局
  (`searchWithFallback`),命中标注所属工作区。
  **生产核验(2026-08-28,v0.13.32 上线后)**:索引预热 14872 篇;搜「堡垒」结果与升级前
  **逐条一致**,且排序正是新做的分层(文件夹「堡垒机」→ 页面名「堡垒机简介」→ 正文命中);
  新建页面写入后正文立即可搜到(增量刷新通)。**内存实测**:正文总量 45 MB,api 进程
  RSS 143 MB / 3.5 GB 可用 —— 与「预计几十 MB」吻合,常驻代价可接受。
  **一个当时没想到的代价**:预热在 bind 之前跑,生产 14872 篇要 5.4s(SQL 侧还报了
  slow-statement 警告),等于每次部署多 5.4s 停机。仍选择留在启动期 ——
  这是一次性的,挪到首个查询上就变成让某个真实用户等 5.4s。

## 开发者体验 / CI / Markdown

- ✅ **单一实现专项后续(0.14.3,2026-11-01)**—— 页面属性的 YAML 镜像、HTML 粘贴到 Markdown、导入标题识别均收进 Rust 引擎;接口数据结构共用 `mica-api-types`,页树纯规则共用 `tree_rules`,关系型状态由两端回放 `contracts/tree-rules.json`。Web CRDT 改用 `mica-core` 的 `mica_doc` wasm,两端 Dart 共用 `SyncDocReplica` / `BlockOpMirror`,yjs bundle 已退役。原生无损导出 N1「导入时读 `.mica.json`」已完成。SDK crate / npm 未发布。发版验收及限制见 [`release-0.14.3-validation.md`](../ops/release-0.14.3-validation.md)。
- ✅ **0.14.4 其余改动(2026-11-09)**—— Web 远端更新只重读变更的块(mica-core 变更记录,2,000 块 9.0 → 0.10 ms);会话释放时立即回收 wasm 副本(10 次打开内存增长 33.1 → 0 MiB);设置对话框、跨工作区移动对话框拆为独立库(main.dart 库 20,785 → 17,009 行)。Issue 修复:#168 健康检查僵尸进程(exec 形式探针 + `init: true`)、#169 代码块 Shift+Tab 反缩进、#167 页内查找连续下一个及 Web 端 Ctrl/Cmd 快捷键被编辑器吞掉、#166 搜索本工作区优先、#165 移动到工作区可筛选、#164 拖拽正文边缘调宽度、#171 手机端拖选光标乱跳(Web 隐藏输入框缩为光标大小,iOS 下不再截走触摸);#170 未复现,保持打开。退役的 yjs 入口返回 404(0.14.3 验收遗留)。新增可选安装包:Linux `.deb` 与 Android APK(arm64 / armv7,调试 key 签名,手动安装),本地 `--deb` / `--apk`、Release 工作流开关,默认关闭,构建经固定版本的 Docker 镜像屏蔽 Windows / Linux 主机差异;Android 未经真机回归。见 [`release.md`](../ops/release.md)「Android / Linux 安装包」。
- ✅ **原生无损导出 N2–N4(0.14.4,2026-11-01)**—— N2:sidecar 带评论线程(manifest v3,锚点为块 id + 偏移),导入时重建,页面导出修订号含评论(迁移 0037);N3:工作区 / 文件夹「导出」分「备份」(`<名>.mica.zip`,含 sidecar)与「导出为 Markdown」(`<名>.zip`,无 sidecar),服务端 `?format=backup|markdown` 缺省备份;N4:导入备份时空闲的原视图 id 原样沿用,外部链接与书签继续有效。见 [`backup.md`](../ops/backup.md) 与单一实现专项 01 §9.1。

- ✅ **Markdown 引擎单一实现专项(S0–S5)**(2026-10-26 立项,2026-10-29 G4 通过,v0.14.0)—— Dart 里约 4,000 行
  Markdown 镜像删除,解析 / 序列化 / HTML 只留 Rust 一份(`crates/md-core`,包名 `mica-md`):服务端 / CLI / MCP 原生调用,
  桌面经 FFI、Web 经 wasm,编辑器只在粘贴、复制、导出、AI 这些边界调用;表格单元格内存模型改为「文本 + 标记」,
  `encode_cell` 对任意单元格无损。五个审核停点(G1 契约冻结、G2 wasm 判定、M2、G3 删除之前、G4)的裁决与审核方修复见
  [`single-source/reviews.md`](../single-source/reviews.md);方案、契约与执行记录见 [`single-source/`](../single-source/README.md)。
  并回 main:`8d78ba6c`(S0+S1)、`2b0dedee`(S2)、`6cc2e526`(S3–S5)。SDK 对外发布另列在 `roadmap.md`。

- 🟡 **批量端点的端到端行为测试。** 0.13.19 的保证是"SQL 对真库有效 + 类型正确 + 路由表
  无冲突",**不是**"320 个 id 进去真的删对了"。~~需要建工作区/页面的完整 fixture。~~
  **2026-08-26:fixture 不用再建了** —— `batch-purge` 落地时用 `seed_workspace` +
  `seed_document` 写了两条真库测试(未进回收站的页面必须存活并出现在 `skipped`;文件夹的
  子页面和它们的 `documents` 必须一起走),并**验过它们有牙**(去掉 `is_deleted` 过滤当场
  变红)。剩下的是把同一套照搬到 `batch-trash` / `batch-restore` / `batch-move` 三个上,
  它们至今仍只有"SQL 跑得通"级别的保证。(S)
  **2026-08-27 更新**:`batch-transfer` 落地时按同一套写了 4 条真库测试
  (`ancestor_pairs_of_roots` 走到祖父级、不可搬运的根不产生 pair、与 `independent_roots`
  合起来只搬文件夹),也**验过有牙**(砍掉递归臂当场变红)。
  ~~仍然没覆盖的是 `batch-trash` / `batch-restore` / `batch-move` 那三个。~~
  ✅ **2026-08-27 整条关闭**:三个都补上了(7 条真库测试,api-server 192 → 199)。为此把
  三段语句从 handler 里抽出来(`trash_views_batch` / `restore_views_batch` /
  `move_views_tx`),理由和当初抽 `purge_views_batch` 一样 —— handler 要 auth header,
  DB 测试造不出来。覆盖的是能**静默**出错的性质:文件夹的子级跟着走;已在回收站的 id
  不被重盖 `updated_at`(否则上周删的页会浮到回收站顶部,像刚删的);restore 与 trash
  作为**一次往返**互为镜像(而不是拿手工置位的"已删"状态去测,那样两条 CTE 各自漂移也照过);
  批量 move 的**位置零填充**让文本序等于数字序;以及 move 中途有 view 消失时**整批回滚**。
  四处破坏各验过一次。〔两条只有做这件事才会知道的事实,都写进了测试注释:
  ① workspace 作用域是**双保险**(CTE 种子 + UPDATE 各一道),所以那条测试只有两道都拆掉
  才会红 —— 拆一道仍然过,别把它读成"任一道是承重的";② 我第一次破坏放错了位置,
  拆的是 UPDATE 那道,测试照过 —— 和上一轮 widget 测试同一个错。〕


- ~~**自研 parser vs 采用 comrak(读侧)未决**~~ ✅ **已拍板:继续自研**(2026-08-04,用户决定)——
  出处是 `editor-engine.md` Milestone 8 的决策点,判据写的是「等自研的曲线走平再决定」。
  **判据不是勉强满足,是到顶了**:`BASELINE_PASS` 现为 641,记分牌 641/641(100%)、GFM 扩展
  24/24。〔那段文字当时还写着「剩 54 条」、地板 598 —— 写下时为真,后来悄悄变假而没有任何
  东西会响,维护规矩第 2 条的又一个标本,已一并改掉。〕
  **决定性论据不是「自研考得好」,而是 comrak 只解决一半**:Mica 有**两个**解析器 ——
  Rust `crates/markdown`(权威)与 Dart `editor/marks.dart`(编辑器热路径的镜像),CLAUDE.md
  原则 2 要求两端语法逻辑同步。comrak 是 Rust crate,Dart 那边用不上。换过去会把「同一套
  手写规则,对着同一张用例表改两处」变成「comrak vs 手写」—— 这是**静默分歧**的形状,而这里
  分歧的后果是同一份文档在不同客户端里意思不同。
  **0.13.13 是现成的实例**:`1~2` 不再被当作删除线是**刻意偏离 GitHub**(拿 GitHub 自己的
  渲染 API 实测确认它确实那样渲染)。自研时是改几行 + 加一张两端共用的用例表;用 comrak 就得
  fork 它或加后处理。
  **写侧从来不在讨论范围** —— 那必须自研,round-trip 是不变量。(M)

- ~~🆕 **api-server 全部测试不进 CI;DB 测试本地也静默跳过**~~ ✅ 已做(校准复核)—— `ci.yml` 已有 postgres service + `-p mica-api-server`(测在 CI 实跑);`auth.rs:895` `pool()` **已带 sync_pg.rs 同款 CI-assert**(`assert!(env CI is_err, "DATABASE_URL unset in CI...")`)→ 缺库在 CI 里 panic、本地才 return None 跳过,那些 `else{return}` 在 CI 不会假绿。(校准注:审计曾误判为残留,因只看了 `else{return}` 调用点、未读 `pool()` 定义——同其 #1 的错。)
- ~~🆕 **页树不变量守卫 `ensure_parent_accepts_children` 零自动化测试**~~ ✅ 已做(校准复核)—— `documents.rs` `parent_guard_pg` 测 folder 接受/page 拒绝/缺失父 + 触发器 backstop(真 PG 门控)。
- ~~**Release 出的 Windows 安装包从未被自动安装-启动验证**~~ ✅ release.yml 加「安装-启动冒烟」(/VERYSILENT 装 + 启动 + 存活 10s + finally 清理,发布前拦,0d9c404)。**2026-07-23 根治 flaky**:冒烟测撞单实例 mutex 竞态偶发假失败(安装器 `[Run]` 自启一个 + 测试又自启一个,谁后抢到 `Local\MicaSingleInstance` 谁 `exit 0`;`[Run]` 触发时机随机)。结构性解法(ShareX 同款):`mica.iss` 的 `[Run]` 加 `Check: not CmdLineParamExists('/SKIPRUN')`,CI 安装传 `/SKIPRUN` → 安装器不自启 → 测试是唯一启动方 → mutex 永不争用,竞态从结构上消失(9c006e6),0.12.16 真 CI 跑绿实证。〔sccache 曾加在 windows job(b5e7f04)后于 v0.12.18 撤除:tag 触发的 job 命中率恒 0%(GHA cache 按 ref 隔离、release 只在 tag 上跑),且长杆是 Flutter 构建非 Rust——详见 `docs/dev/lessons.md`。〕
- ~~**e2e:桌面已进 CI,web 仍为零**~~ ✅ **整条关闭(2026-08-03 核实)** —— 「web 仍为零」已假:
  `ci.yml` 有 `web-e2e` job、`justfile` 有 `just web-e2e`(浏览器里的 yjs 与服务端 yrs 经真 WS
  收敛、服务端渲染路由压过 SPA 兜底、入口文件缓存头、POSIX locale 下仍能启动)。**这条是
  「否定式条目静默变假」的标准样本**:web e2e 落地时没人回来改它,而文档说「没有」而实际
  有了,不会有任何东西报错。原文留档如下 ——
- 🟡 原文:**e2e:桌面已进 CI,web 仍为零**(2026-07-29 更正:「全项目零 e2e」失实)—— 桌面 14 个离线集成测试已在 windows-latest **真 app 实跑**(flutter-integration.yml,2026-07-23 起,那就是 e2e);web 端仍零(无 spec,CI 只验能编译;playwright 截图是人工手段)。(web 侧 L)
- ~~🆕 **本地 SQLite 真库升级冒烟不在发版清单**~~ ✅ 已做(核实于 2026-07-30)—— `release.md` 步骤 4 已写进去,连命令带理由:「它默认 `#[ignore]`、要手动设环境变量,所以不写进这里就等于不存在」,并钉住触发条件(改过 `crates/mica-core` 的 store schema / `SCHEMA_VERSION` 时必跑)。
- ~~🆕 **`just test` 漏 `--features store`**~~ ✅ 已做(校准复核)—— `justfile:133` 已有 `cargo test -p mica-core --features store`。
- ~~**catch-up limit / stream 常量硬编码**~~ ✅ 已做(2026-07-30)—— `SyncTuning{catch_up_limit, keep_margin, prune_every}` 进 `AppConfig`
  (`MICA_CATCH_UP_LIMIT` / `MICA_STREAM_KEEP_MARGIN` / `MICA_STREAM_PRUNE_EVERY`,默认 1000/64/32 = 原常量值),
  `push_update` / `restore_yrs_version` 收 `&SyncTuning`,`app-core` 的两个 `pub const` 删除。**解析上有一处不给面子的地方**:
  `0`、负数、乱码一律回落默认,**没有任何拼法能把它们设成 0** —— `prune_every=0` 会让 `rid % 0` 在 push 热路径上 panic,
  `keep_margin=0` 会把刚插进去的那条更新删掉;两者都不是运维会想要的状态,于是不给入口(同 `workspace_quota` 那条原则)。
  单测 `sync_tuning_parse` 三条钉住:默认值 == 老常量、正数原样、0/负/乱码回落。
  **顺带修掉一整类同款陷阱**:`deploy/docker-compose.yml` 的 api `environment:` 是显式允许清单,
  比对 `config.rs` 读的 16 个变量后发现**有 9 个没列进去、在生产等于不存在** —— 其中
  **`MICA_WS_MIN_PROTOCOL` 最要命**:本文件 S3 条目写着「S4 时把它抬到 1 即生效」,而它**根本没法在生产设置**。
  已补齐 8 个(`MICA_WS_MIN_PROTOCOL` / 三个 sync 旋钮 / `CORS_ALLOWED_ORIGINS` / 两个 token TTL /
  `DATABASE_MAX_CONNECTIONS`),全以 `${VAR:-}` 透传(空 = 走代码默认);**刻意不加 `MICA_SEED_TEST_USER`** ——
  生产必须永不可达。YAML 用拒绝重复键的 loader 验过。
- ~~**过时注释/文档批量清理**~~ ✅ 大部分(2026-07-23)—— 改了 4 处确认为 stale 的:`model.dart`×2(表格/void 节点/marks 已落地)、`preview_raster.dart`(web mermaid 已 JS interop)、`mica-core/lib.rs`(本地 SQLite store 已在 `store` feature 落地)。`main.dart` 的 M4/M5 保留——它们是准确的里程碑出处标注,非"没做"声明。

- 🟡 **CI 的 Windows 集成测试:4 个排除项已收 1,剩 3 个卡对象存储**(2026-08-05 复核+补)——
  `flutter-integration.yml` 在 windows-latest **串行**跑离线集成测试(文件间杀
  `mica_flutter.exe`,化解单实例守卫的 debug-connection race)。
  **本轮补上 `cloud_sync_test`**(第一版是假绿,见下):新 `cloud` job 起 windows-latest 预装的 PostgreSQL
  (Windows runner 没有 `services:` 块 —— 这正是当初排除它们的原因)+ 本机 cargo 起 api,
  跑真 Windows 客户端 ↔ 真服务端的 WS/CRDT 收敛。**剩 3 个**(migration_sync /
  offline_image_reconcile / page_switch_fidelity)要走 presign→PUT→complete 传真图片字节,
  而 Windows runner 起不了 rustfs 的 Linux 容器;要做只能上 Windows 版 S3 二进制,
  为三个测试不值。
  **第一版假绿,值得记**:api 起在自己的 step 里,日志写着「api healthy on :8090」,
  而下一步的测试同时打印了「✅ 收敛」和「skipping cloud_sync_test: no server」——
  runner 不保证上一步的子进程活到下一步。且这个测试**没服务端就降级为跳过且仍退出 0**。
  两处都修:服务端与测试放进**同一个 step**,并加一条守卫 —— 输出里出现 `skipping`
  就判失败,否则绿色证明不了服务端可达。
  **顺带修了真正的缺口**(这一轮事故的根因不是缺测试):`cloud_sync_integrity_test`
  **本来就在 CI 里**、并且红了六次提交,失效的是本地闸门 —— `just test` 报「All tests
  passed」被读成了「都过了」。现在它跑完会明说自己没覆盖 integration_test,并给出
  `gh run list` 的查法;另加 `just test-integration` 让离线那批能在本机跑。(S 剩余)

- 🟡 **cli 测试 + 覆盖率度量**(2026-07-23:起步)—— 原 `crates/cli` 零测试 + 无覆盖率工具。**已做**:9 个纯逻辑单测(`url_file_name`/`slugify`/`sanitize_rel` 路径防穿越/`workspace_dir`/`mirror` 备份 reconcile 增删剪/`Config` serde),`ci.yml` 测试步补 `-p mica-cli`(进 CI),`just coverage`(`cargo llvm-cov`,不入 CI 门)。**残留**:REST `Client` 方法需活服务端未测;`config_path/load/save` 走进程级 env + 真实用户配置目录,未注入点故略(用 serde 落盘形状覆盖)。覆盖率数字化了但远非高覆盖。(S)

## 产品与公开发布合规 🆕

- ~~🆕 **已上线实例无隐私声明/服务条款**~~ ✅ **已做(2026-08-05)** —— `/privacy` 与 `/terms`,
  服务端渲染、挂在 `/api` 之外、无需登录(没账号的人也得能先读到这实例拿他的数据做什么)。
  文本是 Markdown(`crates/api-server/legal/`),用产品自己的引擎渲染 —— 改政策是改散文,
  不是改 HTML 或 Rust 字符串;`include_str!` 编进二进制,部署不可能把它落下。
  **内容按代码与本实例实际配置写,不是模板**,写之前逐条核过:`users` 只存邮箱/显示名/
  密码哈希/时间戳;无 telemetry;诊断默认关(opt-in);**`MICA_AI_BASE_URL` 未配置 → 文档内容
  不外发给任何模型服务**;邮件走阿里云 DirectMail(邮箱地址会到达它);备份加密后上阿里云 OSS;
  分享链接知 URL 即可访问。凡是本实例没做的事,页面明说「没有」。
  条款那份把「按现状、无 SLA、故障可能要等运营者自己发现」写实 —— 那正是 §生产运维 里
  「挂了只能靠人发现」那条被接受的代价,两处说法一致。
  **nginx 两份配置各加了精确匹配转发**:没有它 `try_files` 会用 index.html 应答 `/privacy`,
  策略页**静默变成 app**(代码注释里本来就写着这条要求)。
  测试钉两件事:两份都能渲染出 `<h1>`(解析失败会静默变成"无法渲染"),以及隐私页仍然包含
  telemetry / AI 服务商 / opt-in / 阿里云这几处**具体断言** —— 谁改了实例的姿态,就得回来改这页。
  实测:`/privacy` `/terms` 均 200 + `text/html`,内容是渲染后的 HTML。
  **未做(有意)**:① 应用内入口(登录页/设置里的链接)—— 需要动 Flutter + l10n,而链接本身
  已经可直接发;② 英文版 —— 本实例只有中文用户,真对外开放时再说。(M)

> 2026-07-22 新增小节。生产节点已上公网 + 开放注册,这类义务是上线后才暴露的。
>
> **2026-07-23 进度**:三项 medium 硬缺口(关注册开关 / 账号删除 / 密码找回,后者顺带
> 建起邮件底座)已全部落地并发版 0.12.16 上线端到端验证。剩下均为 low:AGPL 源码入口、
> 隐私声明·条款、OFL.txt 随附。

- ~~🆕 **AGPL-3.0 但客户端无「获取源代码」入口**~~ ✅ 已做(2026-07-23)—— About 弹窗加「源代码(AGPL-3.0)」链接,点开 github.com/weironz/mica(版本号已在弹窗上方,可对到 tag);复用 in-house `openUrl`(无 url_launcher 依赖),web/桌面同一 About 段共享故两端都覆盖。满足 AGPL §13 向远程交互用户显著提供 Corresponding Source。(`dialogs.dart` `_showAboutDialog`)
- ~~🆕 **无账号自助注销/数据删除入口**~~ ✅ 已做(18300d1 后端 + 43b4dae 客户端,2026-07-23)—— `DELETE /auth/me`(密码门控)事务级联删本人拥有的全部 workspace(内容随 `workspace_id` CASCADE)+ tokens/成员;跨他人 workspace 的协作内容(RESTRICT)阻塞时整事务回滚返 409。设置里危险按钮 + 密码确认弹窗 + 成功后登出。DB 门控测试锁级联(方案 A 全删,被遗忘权)。
- ~~🆕 **无密码找回/重置,忘密码=永久锁死**~~ ✅ 已做(5680547,2026-07-23)—— `POST /auth/password/forgot`(恒 204,不做账号枚举 oracle)+ 服务端渲染无 JS `/reset-password` 页(token 单次性、存 sha256、1h 过期、条件 UPDATE 花掉、改密撤销全会话)。**邮件底座就此建立**:`infra::Mailer` trait(默认 LogMailer,把链接打日志、无服务商也能跑)+ 阿里云 DirectMail 实现(SingleSendMail v1 RPC HMAC-SHA1 签名,复用 reqwest,不引 lettre),`MICA_MAIL_BACKEND=directmail` 切换、缺项 WARN 回退。端到端实测收信 + 重置通过。见 `docs/features/password-reset.md`。
- ~~🆕 **开放注册无法关闭**~~ ✅ 已做(39ac1ee,2026-07-23)—— `MICA_REGISTRATION_ENABLED=false` 让 `/auth/register` 返 403(login/refresh 不受影响);默认开、只认显式 off 值(`false/0/no/off`)防误锁。运营者一个开关把公网节点转私有。**残留**:邮箱验证/验证码/邀请制仍无(找回已带来邮件底座,验证可后续叠)。
- ~~🆕 **打包 Noto Sans SC 走 OFL 1.1 但没随附 OFL.txt**~~ ✅ 已做(核实于 2026-07-30)—— `clients/mica_flutter/fonts/OFL.txt` 在库里,`NOTICE.md:11-12` 也从「应当随附」改成了如实陈述「the full licence text ships beside it as `OFL.txt`」。

## 上一批「最该做」(2026-07-22 排,当批已全部完成)

> 数据安全里程碑已收口后,重心转向「公网自托管的硬底线」——发出去前一次事故就不可挽回的类型。

1. ~~**分享页安全三件套**~~ ✅ 完成(200c3b1/81ff653)—— export_html 白名单净化(strip_unsafe_attrs)+ 分享响应 CSP + 渲染前校验 view 存活。存储型 XSS→token 接管 与「删了还在公网」两个高危都堵上。
2. 🟡 **备份可信化 —— 原标「✅ 完成」不成立**(2026-07-30 更正)。死人开关 ✅、`/api/ready` 探活 ✅、
   `rustic check` + 恢复演练 ✅(已实跑),但当时那句「pg_dump 异地 DR」**是假的**:节点从未设
   `MICA_BACKUP_PGURL`,异地一份 DB 快照都没有。见「数据生命周期」小节的 🔴 与 `docs/ops/dr-plan.md`。
3. ~~**AI 配置授权 + 收口 base_url**~~ ✅ 完成(200c3b1)—— base_url 钉死服务端配置,密钥外泄 + SSRF 堵上。
4. ~~**CI 锁住数据面回归**~~ ✅ 完成 —— api-server 测进 CI(postgres service)+ auth.rs `pool()` CI-assert(缺库即 fail)+ 页树守卫补测 + real_store_smoke。
5. ~~**客户端兜底三件**~~ ✅ 完成 —— 崩溃上报(runZonedGuarded)+ 单实例守卫(CreateMutexW)+ 本地损坏兜底(LocalDocCorruptException,不再自毁恢复点)。
6. ~~**限流 + 收紧 CORS + Token 撤销收口**~~ ✅ 2026-07-22 完成:认证端点(含 refresh)per-IP 令牌桶 + Argon2 并发门、CORS prod 拒跨源、access JWT 24h→1h、修 prod 误认作 dev。WS 建连限流有意不做(已鉴权低威胁,见 CLAUDE.md「不要过度设计」);per-user token-version 即时吊销可选。
7. ~~**文档内查找/替换**~~ ✅ 2026-07-22 完成(9fe9ae8):查找侧原已具备,补齐替换 + F3。至此本「最该做」清单全部清空——下一批优先级见下方各小节(反链、表格、虚拟化等)。

---

**整体判断**(2026-07-22 校准后):上面「发出去前必须补的底线」——安全(分享页/AI 密钥/限流)、备份可信化、CI 回归网、客户端桌面丢数据三路径——**均已落地**(本轮对着代码逐条核实,勾除了 18+ 项 roadmap 陈旧误报的已做项)。剩的高价值真·未做偏「基建/成熟度」:更新器 Authenticode 签名、协议版本协商、恢复演练排期、op 模型表 GC、长文档虚拟化;产品广度上**虚拟化 + 表格 + 反链**决定它像不像一个成熟笔记。

## 生产运维与备份 🆕

> 2026-07-22 新增小节。节点是单机 docker(阿里云),生产当前处于「盲飞 + 静默失败」态。

- 🟢 ~~**备份恢复演练:已有脚本 + 已实跑一次,仍未自动化**~~ —— **〔2027-01-01：该工作流已随旧 rustic 链路下线并删除，演练改回手工，见 `docs/ops/dr-plan.md` §12〕** **2026-08-29 自动化了**:`.github/workflows/dr-drill.yml`,一次 `workflow_dispatch` 从零建机器、灌上生产数据、断言、销毁,**11 分 50 秒无人值守全绿**(判据含 `nonempty` 与「对象两端字节数相等」)。触发方式**定为手动**(用户 2026-08-29 拍板):不挂 `schedule:` —— 每跑一次都开一台按量付费机器,而且 Let's Encrypt 每周只发 5 张重复证书,定时跑会把额度耗在没人看的运行上。以下为历史 —— ~~纯手动、无脚本承载~~ ✅:`deploy/restore-drill.sh` + `just restore-drill <basename>`,一条命令恢复进一次性库 → 断言 → DROP(不碰 `mica`、不重启容器),并顺带跑 `rustic check`。三条硬门槛:恢复错误 0、`documents` > 0、**可读页数 > 0**(走每次读都要走的 `views→documents→document_yrs_base` join,要求 `length(state)>0 AND content_text<>''`)—— 因为一次产出空 `state` blob 的恢复能通过所有「表在不在」式断言。**首次实跑(这条路径此前从未被走过)**:错误 0、`_sqlx_migrations`=15、S5 删掉的三张表都回来了、行数与备份时记录逐项一致、32 FK + 19 PK、3331 可读页;`rustic check` 170 snapshot 全过。**残留 = 自动化,~~而它被一条刻意的安全边界挡着~~ —— 那道边界 2026-08-25 拆了,这条阻塞随之消失**:原文的理由是「CI 那把 key 不是 shell key,`~mica-deploy/.ssh/authorized_keys` 用 `restrict,command=/usr/local/sbin/mica-deploy` 钉死,只能执行 `deploy <version> <sha>`;要让 Actions 定时跑演练得在节点上装一条新的 pinned 命令 + 一把新 key,那是该由用户决定的生产侧凭据变更」。改用 Ansible 后 `DEPLOY_SSH_KEY` 已经是一把有 shell 的 root key(这笔取舍的完整账见 `docs/ops/cd-plan.md` §4.1),**「装新 pinned 命令」这件事不再需要**:一个 `ansible/restore-drill.yml` + 一条 `schedule:` workflow 就够,不碰节点凭据。**没顺手做,因为它不在这次改造范围里**,而且「多久跑一次」是运维决策(一次真实恢复演练会占满节点 IO),该由用户定。在那之前:发版落还原点后手动 `just restore-drill` 一次,以及 `rustic check` 进每周节拍,每季度恢复一个 workspace diff 并记日期。(S)`[等用户]`
- 🟡 ~~**provisioning 层不存在:「给台新机器就能起全套」今天做不到**~~ —— **2026-08-29
  端到端做到了并实测**(v0.13.40/41)。`ansible/provision.yml`(docker + Traefik +
  第三方镜像)+ `deploy.yml`(现在吃得下全新节点)+ `dr/aliyun/`(tofu 开机器与 DNS)
  + 凭据可从备份还原,**在一台全新阿里云 ECS 上从零到浏览器里看见完整数据 ≈ 10 分钟**;
  逐步实测记录与四个撞上的坑在 `docs/ops/dr-drill.md`,RTO 在 `docs/ops/dr-plan.md` §3。
  **①②已完成(2026-08-29)**:~~跑在 CI 里~~ → `.github/workflows/dr-drill.yml`(2027-01-01 已删除),
  11 分 50 秒无人值守全绿;~~缺 restore-objects~~ → v0.13.43 补上,且把「两端对象数
  与字节数必须相等」做进命令(`rclone copy` 传了 0 个也退出 0)。
  〔以下为历史,留档〕~~仓库里只有 `deploy/docker-compose.yml`~~ ~~2026-08-25 起多了
  `ansible/`,但它只管「部署」,不管 provisioning:Traefik、`/data/mica` 目录、`.env`、
  部署密钥、ACR 登录仍然全是当年手工装的,没有一条能重放的路径。~~(受限部署账号 `mica-deploy` 和
  `/usr/local/sbin/mica-deploy` 已随本次改造从节点删除,不再是待纳管的东西 ——
  取而代之的是 root 的 `authorized_keys` 里一行带 `restrict` 的 CI 密钥。)
  **Traefik 那一片的具体形状**(2026-08-06 从原「证书过期无人看守」条并入,该条已删):配置
  本体在仓库外未纳管;ACME **平时自动续期,不需要盯** —— 唯一已知的卡死场景是**改过 DNS 之后**
  进 issuance backoff、一直挂着 TRAEFIK DEFAULT CERT,处置是重启 Traefik
  (`docs/ops/deploy.md` 的 “Behind Traefik” 一节)。原条目标题写成「证书过期无人看守」,
  读起来像随时会炸,**实际触发窗口只在你主动改 DNS 时存在**,那时人本来就在盯 —— 这是它被
  删掉的原因。同源的第二个症状:**一个 `vX.Y.Z` tag 焊住三条节奏不同的发布线** ——
  0.13.6 为送一行 compose 配置付了一次完整 Windows 构建 + 给所有桌面用户推了个空更新,
  0.13.7 因单个 `images (cli)` job 挂掉整版作废。症状、拆分方案与优先级在 `docs/ops/cd-plan.md`。
  ~~**刻意不含实施**:最关键的一步(手工走一遍 provisioning 并记下每条命令)还没人做过,
  没走过就写 IaC 等于把猜测固化。~~ —— **2026-08-29 走了,而且它是对的**:手工那一遍
  当场撞出四件只有真跑才知道的事(`get.docker.com` 在国内 ECS 上连接重置、
  `registry-1.docker.io` 完全不可达、凭据哪儿都没备、起栈顺序会把库先建满)。
  先写 IaC 的话,这四件会被原样固化成"看起来对"的代码。(L)
  **2026-08-06 缩掉一块**:要人肉配的凭据从三样降到**零**(v0.13.16)—— `JWT_SECRET`
  服务端首启自铸存库;`POSTGRES_PASSWORD` 默认(两份 compose 都不发布 postgres 端口,安全);
  **S3 那对也默认了 —— 这一个不安全,是用户当天明确拍板的取舍**:rustfs `:9000` 有意对外,
  默认值又在公开仓库里,装机不改就是可写的桶,因此生产用着默认值会 `warn!`。
  同批还补了自动建桶(以前是埋在 Traefik 章节的手工 `mkdir`,快速上手看不到 → 全栈 healthy
  但上传全 404);实现走 S3 接口(`bucket::ensure_bucket`),不绑 RustFS,换 MinIO/OSS/S3 都成立 ——
  方案与调研见 `docs/ops/bucket-provisioning-plan.md`。主干没动(Traefik / 受限部署账号仍无可重放路径),
  但「新机器起栈」现在只要填 `SERVER_IP` + `MICA_VERSION`。

## 导入 / 批量整理 🆕

- ✅ **完成(2026-10-30)**:`a436b060`。`mica_interchange::normalize_archive` 抽成服务端 `plan_import` 的前半段,新 FFI `unpack_import_zip` 走同一读取与规范化(去外层包装、展开嵌套 zip),再进现有的本地文件夹导入;没有页面的归档在创建工作区之前就拒绝。Web 无 FFI,入口仍隐藏。真实 FFI 库测试 `local_zip_import_test.dart`。**未在 Windows 桌面上点过一次界面入口**(本轮只有 Linux 容器)。
  以下为原条目原文:

- 🟡 **本地模式的 zip 导入入口。** 0.13.21 把它从「空实现、点了没反应」改成了**隐藏**,
  因为客户端没有 zip 读侧(只有 `buildStoreZip` 打包侧,解包在服务端 Rust 里)。要放出来
  得新增一个解包 FFI;资产那半已经就绪(`from_markdown_with_assets` + 本地 CAS),
  剩下的只是「把 zip 解成 `List<ArchiveFile>`」这一步。

- ✅ **完成(2026-10-30)**:`8c48d09e`。用户 2026-10-30 拍板三处都接:`mica_list_comments` / `mica_delete_comment`、`mica_list_members` / `mica_remove_member`、`mica_delete_file`,删除都要 `confirm: true`,权限判定仍在服务端。本地服务端端到端验过(删别人评论、owner 不可移除 403、移除后访问 404、删文件后读取 404)。
  以下为原条目原文:

- 🆕 **MCP 的删除面还剩三处没接**(2026-08-26 盘点,服务端路由都已存在)——
  ① 评论:`DELETE .../comments/{id}` 有,MCP 连读都没有;② 移除成员:`remove_member` 有;
  ③ 删文件:`DELETE .../files/{id}` 有,不过**影响最小** —— `blob_gc` 是周期 mark-and-sweep,
  把图片从页面里编辑掉之后没人引用的 blob 会被回收,所以缺的是「立即删」不是「删不掉」。
  ①②其实不是"删除能力强弱",是 **MCP 要不要覆盖协作面**这个更大的问题,值得单独拍板。(S)


- 🟡 **`_selectedMarkdown` 恒为 null。** 0.13.21 删掉了唯一给它赋值的孤儿方法,状态本身
  和依赖它的显示还留着 —— 拆要动外壳 widget,单独做。

- ~~🟡 **工作区级完整导出/导入(面向用户,不是灾备)**~~ ✅ **完成** —— 导出 v0.13.44
  (manifest v2),导入 2026-09-02。**批注(comments)一项拍板不做**,理由在下面。

  **交付了什么**:一个 zip 带走整个工作区 —— `manifest.json`(每页 id / 父 / 顺序 /
  图标 / 类型)+ 每页 `.md` 正文 + 每页 `.mica.json` 块模型 + `assets/`;导入端重建
  结构、正文、附件、页面间链接、图标。核心承诺(用户带得走自己的数据、且不依赖 Mica
  也能读)已经兑现。

  **逐项量下来,原描述里有两条是错的**(2026-09-02 实测):

  - `position` **不用做**。导入按 manifest 的 pre-order 建页,`insert_page` 自己盖
    `Uuid::now_v7()`,兄弟顺序天然一致 —— 三个同级页面同一毫秒创建、连跑 10 次都对
    (`import_pg::manifest_v2_icons_and_sibling_order_reach_the_views_table` 钉着)。
  - 「v1 不记 id,所以**任何**指向页面的东西都过不了 round trip」**是错的**。页面间
    链接一直能 round-trip:导出改写成相对 `.md` 路径,导入侧 `resolve_ref` 解回新页面。
    id 重映射救的从来不是链接。

  真正在丢数据的只有 **`icon`** 一个:导出写了、导入丢了,而且静默 —— 缺图标和从没
  设过看起来一模一样。已接(planner + 落库两侧都有测试,都做过变异验证)。

  ### 批注为什么不做(2026-09-02,用户拍板)

  **产品理由**:批注是**过程**不是**内容**。同类里 Outline 的 JSON 导出**不含**评论,
  AppFlowy 也不导。而这条功能的核心承诺是"用户带得走自己的数据",结构/正文/附件/
  链接/图标齐了就已经兑现;批注是收益最小、代价最大、且**失败模式最难看**的一块 ——
  一条落在错位置的批注,比没有这条批注更糟。

  **技术发现(真做的话必须先翻过这三堵墙,别从零再撞一遍)**:

  1. **它和 view id 不是一回事。** `comment_threads.document_id → documents(id)`,挂在
     **文档**上;manifest 记的是 **view id**(`TreeNode.id`),文档 id 是 `object_id`,
     **manifest 里根本没写**。所以它和「按 id 重映射」不能顺手合成一件事。
  2. **锚点字节不可搬运。** 锚是 yrs `StickyIndex::encode_v1`,由某份具体 `Doc` 的
     `TextRef` 产生,编的是**那份文档历史里的位置**。导入建的是全新 yrs 文档
     (`seed_base_tx`,全新 payload),client id / clock 与原文档无关 —— 搬字节过去
     要么 `decode_v1` 失败,要么落在任意位置。`doc.rs` 自己写着「Never guess a
     position — a wrong highlight is worse than none」。**导入端必须重新锚定**:
     导出侧 `resolve_range` 能把 sticky 解成 `(block, offset)`,导入侧
     `sticky_for_range` 能在新文档里重造 —— 所以归档要存 `(block, offset)`,不存字节。
  3. **重新锚定需要块身份,而块 id 现在不稳定。** 导入端走
     `import_markdown(&page.markdown, root_block_id)`,从 markdown 现生成新块 id;
     `.mica.json` 里那份带 id 的块模型**没有任何消费方**。于是有岔路:
     **A** 导入端改从 `.mica.json` 建文档(块 id 保住,但导入主路径整个换掉,且要先
     拍板 `.md` 与 `.mica.json` 谁是权威);**B** 靠「第 n 个块 + `quote`」对齐重锚
     (代价小,少数线程会变 `orphaned` —— 而 `orphaned` 本来就是表里的既有状态,
     它的设计意图正是"锚不上就挂着 quote 显示,不硬猜")。当时倾向 B。
  4. ⚠️ **不管将来怎么做,一条红线**:0014 迁移把 comments 放 Postgres 而非放进 yrs
     文档,好处之一是 "a comment can never leak into an export"。放进 manifest /
     sidecar **不违反**这条,但**绝不能进 `.md` 正文** —— 一旦漏进去,round-trip 红线
     当场破,而且要等到有人 export→import→export 才发现。

    这里剩下的是导入端。2026-08-30 先判"不做",当天被
    推翻。**推翻的理由值得写在最前面,因为错的是问题本身**:我一直在回答「运维方要不要
    它」(不要,运维方有 `pg_dump`),而同类产品做它是在回答「**用户**要不要」。对云上的
    用户,"你有 pg_dump 啊"意味着**把多租户数据库和对象存储的凭据交给他、让他自己写脚本
    捞自己那份** —— 不可能,也不该。Outline 的 JSON 导出正是为此存在,而我上一轮甚至自己
    写过这句话,又用"Mica 只自托管"把它折价掉了 —— **那个前提是我替用户假设的。**

    **导出那半已经做完了(v0.13.44)**:`manifest.json` 升到 v2
    (`crates/interchange/src/export_tree.rs`),每条带 `id / parent_id / position / icon`
    —— 不再只是 path + title,能说出「这是同一个页面」。每个文档旁另有一份
    `<page>.mica.json`(`{schema_version, root_block_id, blocks[], assets}`)。
    两半刻意在一件事上不一致并配了测试:内部页面链接在 markdown 里改写成相对 `.md` 路径
    (给人跟),在 JSON 里保持 `mica://page/<viewId>`(给导入端按 id 重映射)——
    把 JSON 也改写掉就丢掉了它存在的全部理由。

    **三家实证**:
    - **Outline**(Node + Postgres + 自托管,和我们同构):有 `FileOperationFormat.JSON`。
      zip 里是 `metadata.json`(`exportVersion: 1`)+ 每个 collection 一个 JSON,记
      `id / parentDocumentId / documentStructure / icon / color / 作者 / 时间戳` +
      **`data` = ProseMirror JSON**。注意它 `findByPk(id, {includeState: true})` 加载了
      CRDT state **却不导出**,只导编辑器模型 —— 主动躲开版本耦合。连 markdown 那档都叫
      `outline-markdown`,承认是方言。
    - **AppFlowy**:**根本没有 `.appflowy` 格式**。入口是 `ImportAppFlowyDataFolder`,
      直接打开另一个安装的数据目录(SQLite + collab KV)。而且它**不保 id** ——
      `OldToNewIdMap::exchange_new_id` 给每个对象重新生成,再用 `replace_document_ref_ids`
      把文档里所有 `mention`/`page_id`/`view_id` 重写过去。**拿着完整原生数据也选择重新 id。**
    - **Joplin**:JEX 是真格式(`tarCreate` 打包它自己的 raw item,item 自带 id)。

    **为什么它们有而我们不需要**:前两家都是 local-first,**存储本身就是唯一权威副本**,
    没有服务端转储可用。我们是 server-first,那条无损路径叫 `pg_dump` + 对象,已端到端
    验证(11′50″)。**另外正文保真那一轴我们用的是另一个答案**:markdown round-trip 是
    带记分牌的不变量(641/641 + `commonmark_scoreboard.rs`),Outline 导 ProseMirror JSON
    正是因为它没付这笔账 —— 抄它等于把已解决的问题再解决一遍。

    **剩下的缺口(2026-09-02 逐项实测后收窄,比原先小得多)**:

    - ✅ **`icon` 已接**(2026-09-02)。它是唯一一个**已证实在丢数据**的字段:导出写了、
      导入丢了,而且静默 —— 缺图标和从没设过看起来一模一样。
    - ❌ **`position` 不用做,实测。** 导入按 manifest 的 pre-order 创建页面,`insert_page`
      自己盖 `Uuid::now_v7()`,兄弟顺序天然就是 manifest 顺序。原以为要读 `position`,
      实际不用 —— 三个同级页面同一毫秒创建、连跑 10 次顺序都对,由
      `import_pg::manifest_v2_icons_and_sibling_order_reach_the_views_table` 钉着。
    - ⚠️ **「重新生成 id 并重写内部链接」的动机要重估。** 本条原先写着「v1 不记 id,所以
      **任何**指向页面的东西都过不了一次 round trip」—— **那句是错的**,2026-09-02 实测:
      页面间链接已经能 round-trip,导出改写成相对 `.md` 路径、导入侧 `resolve_ref` 解回
      新页面。所以 id 重映射救的不是链接,而是**路径表达不了的引用**(指向归档之外的
      页面、comments)。范围比原描述小很多。
    - 🟡 **comments 进 manifest + 导入端读它** —— 这才是本条真正剩下的主体。

    Markdown 与 `assets/` 保持**原样保留**(那是"不依赖 Mica 也能读"的一半),不要动。

    **为什么重新生成 id 而不是保住**:保 id 的危险只存在于"导回同一个实例" —— 导入建的是
    全新的 yrs 文档,state vector 与原来无关,客户端会拿本地缓存的同 id 旧文档去和一段
    无关历史合并。用户导出是**导到别处**,重新 id 之后这个风险自动消失,设计还更简单。
    (灾备要的"导回同一实例"由 DB + 对象负责,不走这条路。)

    ⚠️ **它不替代灾备,两件事两个消费者**:靠它"恢复"出来的实例没有账号(`users` /
    `server_secrets` 不在里面,也不该在 —— 那是运维方的东西,不是用户的)。运维侧恢复
    仍以**数据库 + 对象**为准(`docs/ops/dr-plan.md` §3)。**把这两件事混成一件,正是这条
    条目第一版判断错的原因。**

    **工作量比看上去小,大头不在正文**:`crates/markdown` 的 `Block`
    (`{id, type, text, data, children}` + 外层 `schema_version` / `root_block_id`)
    **已经是 `Serialize`/`Deserialize` 且带 schema 版本号** —— 它是导入/导出/MCP 共用的
    中间表示。Outline 要专门写 `DocumentHelper.toProsemirror(document).toJSON()` 那一步,
    我们不用写。**views 树那一半也已经写进 manifest v2 了**,剩下的纯粹是导入端:
    读它重建 + 重新生成 id + 重写内部链接,外加 comments 进 manifest。

    **导出时现解 CRDT,不要为它加一列 JSONB**。对照:Outline 的 Document 同时有
    `state`(`DataType.BLOB`,Yjs 二进制,权威)和 `content`(`DataType.JSONB`,注释自己
    写着 "a snapshot at the last time the state was saved");我们是 `state`(bytea)+
    `content_text`(text,只有文字)。**看起来我们做少了,其实是刻意的** —— 宽投影多一处
    要跟 CRDT 同步的表示(红线 #1 双表示),Outline 用 `@SkipChangeset` 承认了它是滞后的。
    而导出所需的解码路径本来就存在(不然 markdown 导不出来)。
    **加宽只在需要"在数据库里按结构查询"时才值得**(例如全库找某类块)—— 那是搜索需求,
    不是导出需求,别为了导出去加一列。

    **优先级取决于云服务什么时候上** —— 自托管时它是"锦上添花"(运维方本来就有库),
    **一旦提供托管,它就是必答题**:用户带不走自己的数据,是产品问题不是技术问题。(M)


## 路线图维护历史（2026-11-11 归档）

## 接下来最该做的

> **2026-08-07 重写。** 上一版这节比它索引的整个待办总账还长,而且引用的东西大半已经不存在
> ——「37 条 / 33 条」的计数、「未核实的 2 条」、对表格与 `/metrics` 的排序,指向的条目当天
> 都已归档或删除。**它自己最后一句就是规矩**:「改完条目就回来对一遍这份清单」——
> 而 08-06 那轮改了十几条,一次都没回来对过。**同一个失败,第三次。**
>
> 这一次连结构一起改:不再复述正文,因为**正文只剩 3 条,复述它没有信息量**。

> **08-07 当天复核过一次(这是上面那条规矩第一次真的被执行)。** 中途总账是 5 条:v0.13.16
> 上线冒烟测进了两个真 bug(换头像不同步、页内查找吞按键),当天都修完并搬进
> [`roadmap-done.md`](roadmap-done.md),于是又回到 3 条。**这一节的内容因此仍然成立** ——
> 但成立是核对出来的,不是默认的。

> **2026-08-27 复核:上面那句"只剩 3 条"当时是真的,现在是假的,而且假了两周多。**
> 08-08 起陆续进了多标签页、浮层 tooltip、搜索 ILIKE、MCP 删除面等条目,**没有一条回来
> 改过这个数**。逐条数下来是 **13 条**,不是 3 条。
>
> 这正是本节末尾那段自己写下的失败,**第四次**。所以这一版不再写总数结论,改成**当场数**:
> 下面的清单按小节顺序列出正文里所有未关闭的条目,谁读谁都能对着正文核。数字会烂,
> 「照着正文数一遍」不会。

> **2026-09-02 复核:表里 11 条,正文里 9 条,而且错在三个方向。** 第 1、2 条(provisioning、
> 备份演练自动化)08-29 就随整节搬去存档了,第 10 条(搜索 `ILIKE`)v0.13.32 就做完了 ——
> **三条已关的还挂在表上**;08-30 加进正文的「工作区级完整导出/导入」**从来没进过表**,
> 而它恰好是当下最该做的一条。**同一个失败,第五次。**
>
> 这次不再只改数字。上面那句「照着正文数一遍」是对的,但没人执行 —— 所以把执行时机
> 钉死:**这张表只在两个时刻重数,发版时(`release.md` 步骤 5)和有人问「下一步做什么」时。**
> 平时不动它,也别信它。

**未关闭条目(2026-10-30 晚,重数,3 条)**:

| # | 条目 | 量 | 卡在 |
| --- | --- | --- | --- |
| 5 | 导入完成发邮件 | M | — |
| 14 | `mica-md` SDK 对外发布(crate / npm) | S | **等用户**批准并亲自发布(严格 HTML 档已加) |
| 11 | yrs fuzz | — | 0.28.0 已接入;等剩余 panic 修复以启用四条 property |

> 表里**只列未关闭的**,关掉的整条搬去 [`roadmap-done.md`](roadmap-done.md)。
> 划掉但留在表里试过一次(2026-08-27),当场就发现不行:下一个读表的人数到的还是原来那个数,
> 正是这份文档要治的毛病换了个形状。

**2026-08-27 当天 6 和 7 都关掉了,总账 13 → 11。** 两条的过程完全不一样,值得记:

- **6** 本来就该是"照搬已有写法",实际也是 —— 一小时内完成,两个意外都写在那条里了。
- **7** 的成本**全在验证侧**,不在改动侧。原以为是"抽空跑一次",实际是 Playwright 送不进
  Flutter web 的「修饰键 + 点击」,我为此白烧五次 web 构建去追一个不存在的 bug
  (`lessons.md`「自动化测试也会造假阴性」)。最终**由用户手动验完四项**并关闭。
  **对清单本身的两条教训**:
  ① `(S)` 标的是"改动小",不是"验起来容易" —— 这份表里没有一栏表达后者;
  ② 我一度把这条的状态写成「**卡在工具**」。那回答的是"为什么还没做完",而读表的人要的是
  "做完了没有"。**理由不能塞进状态栏** —— 这正是本节末尾那段说的老毛病,换了个形状再犯一次。

**剩下 3 条**(2026-10-30:3/7/8/9 做完,12 改为导出规则修复后删除):14 等用户;11 等上游覆盖剩余 panic;5 有明确做法但没人提需求。

〔13「工作区级完整导出/导入」当天开工当天关闭:导出 v0.13.44 已上线,导入端 2026-09-02
补齐(icon),批注一项用户拍板不做 —— 整条存档在 `roadmap-done.md`。逐项量下来,原描述
里 `position` 和「链接过不了 round trip」两条都是错的,量完之后这条比看上去小得多。〕

**顺带**:那批未发版提交已随 **v0.13.30** 上线(2026-08-27)—— 彩排文案、跨工作区标签页、
reorder 性能、删 Dart `moveView`、工具链钉死、侧栏多选 + 原子批量搬运,以及**页面标题从
`views.name` 列搬进文档**这条完整的链(P1/P2/P3,见 `docs/features/page-title-plan.md`)。
**v0.13.31**(2026-08-28)接着上线:musl 发版腿修复 + 彩排固化进 Deploy + release-only
自动干跑(三条都是 0.13.30 发版当天暴露的 CD 缺口)、Esc/点侧栏外清空多选、
**侧栏页面树实时更新**(MCP/CLI/别的设备增删页面,树自己跟上;migration 0025)、
字号改成 13–22px 整数挡位。后三条都是用户当场提的需求,表里从来没有过对应条目。
〔数未发版提交用 `git log --oneline $(git describe --tags --abbrev=0)..main`,别凭印象 ——
写成 13 之前我先写成过 6,数的是本次会话的提交,忘了 tag 之后还压着别的。〕

**这份清单为什么反复烂**(记在这里,因为它比清单内容更有用):读的人**以为它是结论的索引,
于是不会去对条目**。三轮实例:08-03「yrs base 无 GC 是最该先动的」(那条早已实测为假并归档);
08-04 复读抓到三处(「安全整档已关」实际还剩 4 条、「表格补齐」实际全是有意不做、
`/metrics` 排了两次);08-06 改完十几条后整节没同步。**规矩不变,只是显然不够**:
改完条目就回来对一遍,它引用的每个结论都要能在条目里找到同样的话。
