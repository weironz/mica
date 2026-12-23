# Windows 插件运行时选型实验

2026-12-04 · [P06 验收范围](plugin-system-v1-tasks.md) · [插件系统设计](plugin-system.md)

**推荐先用 wasmi 2.0.5 实现 Windows 宿主原型。** 它的解释器提供可恢复的 fuel 耗尽回调，后台执行器可以按计算片段检查取消状态；Rust API 可限制单个线性内存。Wasmtime 51.0.0 同样支持 fuel、内存限制，还能以 epoch 中断正在运行的客体。若真实渲染负载在解释器上超出预算，再用相同输入复测 Wasmtime。正式接入前还须确认新增依赖、宿主 ABI 与设备性能预算。[wasmi 源码与发布资产](https://github.com/wasmi-labs/wasmi/releases/tag/v2.0.5) · [Wasmtime 源码与发布资产](https://github.com/bytecodealliance/wasmtime/releases/tag/v51.0.0) · [Wasmtime Config](https://docs.rs/wasmtime/51.0.0/wasmtime/struct.Config.html)

## Windows 实测

Windows 26H2，build 26300.9974，Intel Core i7-12700H，x64。两边使用完全相同的二进制 guest，无宿主导入。正常样例为单函数、一个初始内存页，执行一条常量指令并丢弃结果。启动测量从创建 CLI 进程到它退出，每轮创建新进程，包含程序装载、引擎创建、验证、模块翻译和执行。先各预运行一次，再交错运行 15 轮。Wasmtime 关闭编译缓存及并行编译。OS 文件缓存保持默认，测量时同机正在编译 Mica，尾延迟会受调度影响。

| 官方 x64 资产 | 下载字节 | EXE 字节 | 新进程 P50 | 新进程 P95¹ |
| --- | ---: | ---: | ---: | ---: |
| wasmi 2.0.5 minimal | 530,503 | 1,176,576 | 161.808 ms | 587.745 ms |
| Wasmtime 51.0.0 | 12,560,257 | 40,201,216 | 319.483 ms | 730.872 ms |

¹ 使用 nearest rank，15 个样本的 P95 为最大值。CLI 自带功能不同；核算 Mica 安装包增量时需比较相同 release profile 的宿主开关构建。第一次默认配置试跑时，Wasmtime 新进程超过探针的 8 秒保护超时。表中是两端完整重跑后的交错样本。两组原始毫秒值按各自启动顺序如下。

```text
wasmi    219.515 165.899 75.354 370.546 587.745 180.116 87.691 380.677 107.589 65.589 274.561 79.565 93.859 161.808 138.676
Wasmtime 288.654 319.483 96.563 467.370 488.022 730.872 457.048 422.450 140.748 355.603 289.070 287.884 404.675 237.067 133.123
```

| 边界实验 | 观测 |
| --- | --- |
| 无导入的无限循环，100,000 fuel | 两个 CLI 都报 fuel 耗尽。wasmi 退出码 1，Wasmtime 退出码 3。分别耗时 108.423、158.692 ms，包含进程启动 |
| Wasmtime，64 KiB 线性内存上限 | 初始一页的客体请求再增一页，收到 -1 并正常退出。移除上限后增长成功，客体按实验约定触发 unreachable，两边默认配置的对照组均观测到该 trap |
| Wasmtime，5 ms 执行时限 | 同一无限循环收到 interrupt，退出码 3。包含冷进程启动共 135.305 ms |


## Wasmi 嵌入探针

接入 Mica 时，Windows 未优化的测试构建还需显式选择 wasmi 的 `auto-dispatch` feature。仅保留 `std,validate` 会在长循环中耗尽宿主线程栈。Wasmi 的构建脚本按目标和优化级别选择调度实现，未优化构建使用可移植解释循环。下面的独立 release 探针保留初次测量配置。

使用项目固定的 Rust 1.100.0，在独立目录编译 release 探针，EXE 为 **1,517,056 字节**。每次在已运行的进程中重新创建引擎、验证同一小模块、创建 Store 和实例，再调用入口；31 次的 P50 为 **46.3 µs**，P95 为 **93.6 µs**。测量排除读盘、UI 调度和 JSON 编解码。

另用单独线程在运行无限循环期间发布取消标记。工作线程每 100,000 fuel 获得一次可恢复的挂起点，检查标记后释放该调用。31 次从发布标记到释放调用的 P50 为 **89.9 µs**，P95 为 **138.6 µs**，最大 **171.4 µs**。这一数字只覆盖无宿主调用的客体循环；首次验证、阻塞中的宿主 API 以及资源整体回收仍需单独计时。一次性设置 64 KiB 线性内存上限后，增长测试在 Rust 宿主中正常返回，确认一页以上申请受到限制。协议采用受校验的 `Module::new`，构建显式开启 `validate`。[wasmi 可恢复调用实现](https://github.com/wasmi-labs/wasmi/blob/v2.0.5/crates/wasmi/src/engine/resumable.rs) · [wasmi Store API](https://docs.rs/wasmi/2.0.5/wasmi/struct.Store.html)

## 已安装日历的运行预算

首次 P08 性能回放从 Windows 设备扩展库加载 107,856 字节的 Rust 日历，SHA-256 为 `d66e3d6d165c22014c1fcd359e5b8ed592eb393d9c0c40ecac7bbe5f59db7ae9`。后台先验证并翻译模块，再开始计量客体分配与执行。准备时限为 1,000 ms，客体执行时限为 500 ms，两者均在可恢复边界检查。日历按月份预分组摘要，日历每页读取 20 条，侧栏默认每页读取 10 条。加入上限设置与有类型的 JSON 读写后，客体为 124,962 字节（SHA-256 为 `f415143a2861585c633444fffae127a764070f49d0eb24f86a5fda0eb6e44635`），设备可选择 5、10 或 15 条。相同 20 条摘要的探针中，预算检查回调由 92 次降为 38 次；执行时限与燃料配额相同。[示例](../../examples/plugins/calendar) · [宿主约束](../../contracts/plugins/v1/runtime.md)

Windows 未优化测试二进制与其他本机构建争用 CPU 时，日历曾触发执行截止时间。同一二进制用单测试线程回放，9 项宿主和视图测试通过，耗时 5.00 s，其中日历覆盖 21 条获准笔记、目录外笔记排除和两种分页。以下命令从实际安装包运行这组回归。正式客户端的首屏和输入延迟由 P14 在 release 构建中独立测量。

```bash
source scripts/lib-local.sh
source scripts/lib-receipt.sh
cargo_receipt 9 cargo test --locked -p mica-client --lib extension_packages::access::guest -- --test-threads=1
```

## Web 空载宿主与长文对照

2026-12-04 在同一台 Windows x64 笔记本上对比插件开发前的 `96e7cffa` 和候选 `a9e75d84`。两版都用 Rust 1.100.0 的 `web` profile、`opt-level=z`、LTO、单一 codegen unit 和 wasm-bindgen 0.2.129 构建。每次都启动全新的 Chromium 158.0.8127.89 会话，视口 1280 × 820，两个版本均未安装或启用任何样例。测试通过同一环回 HTTP 代理、同一账号和 PostgreSQL 服务读取同一份 251,757 字节混排 Markdown 和五个切页页面。每轮先恢复同一文档的原始 Markdown，再登录、滚动 60 次、输入 40 个普通字符、切页 50 次。[基准脚本](../../benchmarks/web_perf.mjs) · [六轮原始数据、构建 SHA-256 及整机负载](../reviews/assets/plugin-web-benchmark.json)

每版各预热一次，正式顺序为基线、候选、候选、基线、基线、候选。下表列出各版三次结果的中位数与最小至最大值。主模块字节数为浏览器收到的本地未压缩 Wasm 响应。

| 指标 | 基线中位数（范围） | 候选中位数（范围） |
| --- | ---: | ---: |
| 主 Wasm 模块 | 11,504,266 B | 12,477,927 B |
| 冷启动至登录邮箱可输入并完成填值 | 2,965 ms（1,986–3,308） | 2,611 ms（2,316–4,311） |
| 点击登录至第一个编辑页显示已同步 | 6,822 ms（5,987–10,227） | 9,001 ms（8,090–13,015） |
| 打开 2,000 块长文 | 6,290 ms（5,827–11,480） | 5,968 ms（5,324–9,020） |
| 滚动平均帧率 | 33.3 FPS（32.7–36.7） | 35.1 FPS（34.5–42.1） |
| 滚动帧间隔 P95 | 83.3 ms（66.7–83.4） | 83.3 ms（83.3–83.4） |
| 超过 50 ms 的滚动帧占比 | 12.08%（11.44–15.08） | 16.20%（9.95–18.42） |
| 普通字符输入 P50 | 43.7 ms（37.4–46.9） | 50.1 ms（49.9–50.3） |
| 普通字符输入 P95 | 72.6 ms（59.9–95.2） | 94.5 ms（91.3–116.9） |
| 切页 P95 | 2,659 ms（1,612–2,988） | 2,310 ms（2,116–3,030） |

输入计时从浏览器捕获 `keydown` 到第二次 `requestAnimationFrame` 回调，包括宿主调度和页面绘制机会。正常在线回放保留自动同步。登录至同步的计时包括鉴权、进入工作区、打开文档和建立同步连接。两者均以用户侧事件为准。

本机为 Core i7-12700H、16 GB 内存、Windows 10.0.26300。首对样本各有 24 个 Rust 编译进程，后两对各有 3 个。六轮系统 CPU 占用中位数在 71.5%–82.6% 之间。候选主模块增大 973,661 B（8.46%）。三对在线输入 P95 分别增加 21.7、34.6 和 18.7 ms，三轮中位数增加 30.2%。登录至同步中位数也增加 31.9%，其中一对逆序回放的候选用时较短。这两项差异待确认。

### 普通段落逐键复测

专项在同一 Chromium 进程打开两个独立会话，分别载入两版优化产物。每次都先确认同一长文已同步、两端段落原文一致、设备未安装样例，再停止转发网络数据。每种网络条件做四对，每对按 AB、BA 交替顺序各输入 40 个字符。每次切换后把被测标签页置于前台；逐键测量从 `keydown` 到第二次动画帧回调的时间，最后核对每版正文确实新增 160 个字符。下表汇总各版全部按键，分位数按与长文基准相同的下标取值。专项脚本（`benchmarks/web_plugin_typing.mjs`，一次性对照用，已删除，见 Git 历史） · [640 个逐键值、每批负载及浏览器调用计数](../reviews/assets/plugin-web-typing.json)

| 条件 | 指标 | 基线 | 候选 |
| --- | --- | ---: | ---: |
| 关闭连接，两个编辑器均显示离线 | P50 / P95 | 91.3 / 497.7 ms | 131.2 / 514.7 ms |
| 同上，分批 P95（按对次序） | 1 / 2 / 3 / 4 | 119.1 / 532.7 / 510.1 / 177.6 ms | 198.9 / 553.1 / 424.8 / 544.2 ms |
| 保持连接，阻断收发和 API 转发 | P50 / P95 | 128.5 / 195.6 ms | 43.9 / 61.0 ms |
| 同上，分批 P95（按对次序） | 1 / 2 / 3 / 4 | 171.7 / 165.1 / 212.6 / 192.0 ms | 66.1 / 56.6 / 53.3 / 61.0 ms |

离线时两版在采样窗口均无扩展库打开、扩展库事务或新 Wasm 实例，断开后也未观察到 HTTP 请求或发出的 WebSocket 帧。候选总体输入 P95 增加 3.4%，四对中有一对候选更快。各批整机 CPU 中位数为 63.0%–100%，可用内存为 680–1,268 MiB。保持连接但阻断转发时，基线与候选分别尝试发送 318、17 个 WebSocket 帧，发起 0、14 次 HTTP 请求。候选在按键采样窗口共打开扩展库 2 次并发起 2 次事务，两版均无新 Wasm 实例。此组各批 CPU 中位数为 62.8%–74.9%，可用内存为 1,678–2,848 MiB。同步状态和整机负载都影响两个专项的可比性，在线输入及首次同步的差异仍待同负载复测。

普通字符进编辑会话时会重新检查光标前是否有斜杠查询，有查询才匹配插件命令。设备命令注册表监听扩展变更和会话切换，未订阅正文修改。原子块入口仅为代码围栏查询插件渲染器，普通段落保持文本渲染；主题颜色仍会从内存中的主题状态读取。本次运行未观察到每键访问扩展库或创建 Wasm 实例，还不能把在线差异归因于某个插件宿主调用。[输入路径](../../clients/mica_rust/src/editor_keys.rs) · [命令注册](../../clients/mica_rust/src/extension_commands.rs) · [原子块分派](../../clients/mica_rust/src/atomic_blocks.rs) · [围栏渲染](../../clients/mica_rust/src/extension_renderers.rs) · [主题颜色](../../clients/mica_rust/src/mica_theme.rs)

### 空载复测（2026-12-07）

2026-12-07 在同一台主机上于**零编译进程空载状态**（系统 CPU 中位数 15.4%–15.6%、可用内存 >3.3 GiB）重跑完整 6 轮在线长文 A/B（每版各 1 轮预热后按 `基线、候选、候选、基线、基线、候选` 交替）及 `offline`/`freeze` 两组 160 键逐键隔离复测。两端均使用相同的 `--profile web` + `wasm-bindgen 0.2.129` + `binaryen 123` `wasm-opt -Oz` 管线产物（基线 `96e7cffa` 为 9,861,843 B，候选 `03ee8f13` 为 10,710,529 B，+8.61%；与 `1fd1dd03` 及当前 `HEAD` 的 `wasm32` 字节码一致），Chromium 为 `158.0.8127.108`。[完整原始数据与主机负载](../reviews/assets/plugin-web-idle-benchmark.json)

| 指标 | 基线中位数（范围） | 候选中位数（范围） | 变化 |
| --- | ---: | ---: | ---: |
| 主 Wasm 模块（`wasm-opt -Oz`） | 9,861,843 B | 10,710,529 B | +848,686 B（+8.61%） |
| 冷启动至登录邮箱可填 | 396.30 ms（396.28–401.29） | 396.02 ms（301.62–422.15） | -0.28 ms |
| 点击登录至第一个编辑页显示已同步 | 1,760.88 ms（1,713.30–1,794.28） | 1,763.15 ms（1,761.08–1,810.50） | +2.27 ms（+0.13%） |
| 打开 2,000 块长文 | 30.41 ms（26.36–30.66） | 28.67 ms（23.66–28.86） | -1.74 ms |
| 滚动平均帧率 / 帧间隔 P95 / >50 ms 占比 | 60.0 FPS / 17.0 ms / 0.00% | 60.0 FPS / 16.9 ms / 0.00% | 无退化（零掉帧） |
| 在线普通字符输入 P50 / P95 | 15.1 / 33.6 ms | 20.4 / 34.0 ms | P95 +0.4 ms（+1.2%） |
| 50 次切页 P95 | 170.54 ms（167.10–174.24） | 171.68 ms（170.84–176.50） | +1.14 ms（+0.67%） |
| 50 次切页堆增量 | +0.56 MB | +0.57 MB | +0.01 MB |
| 逐键隔离（`offline` 160 键）P50 / P95 | 29.7 / 34.0 ms | 31.5 / 33.8 ms | P95 -0.2 ms |
| 逐键隔离（`freeze` 160 键）P50 / P95 | 24.6 / 34.0 ms | 30.7 / 33.7 ms | P95 -0.3 ms |

`offline` 与 `freeze` 两组逐键采样窗口中，基线与候选的扩展库打开次数、扩展库事务数与新 Wasm 实例数**全部为 0**。结论明确：2026-12-04 观测到的在线输入 P95（+30.2%）与登录首同步（+31.9%）差值完全来源于当时后台 3–24 个 `rustc` 编译进程的 CPU/内存争抢，Web 空载宿主无性能回归。

## Windows 正式安装包与长文帧耗时对照

2026-12-04 在同一台 Windows x64 笔记本（Core i7-12700H、16 GB 内存、Windows 10.0.26300）上，使用相同 release profile 和 Inno Setup 6 打包工具，对照插件开发前的 `96e7cffa` 与候选 `03ee8f13`。两版都安装到独立目录后测量包体、冷启动、长文编辑滚动以及四类样例的真实生命周期。冷启动脚本（`benchmarks/windows_plugin_startup.ps1`，一次性对照用，已删除，见 Git 历史） · [长文帧耗时探针](../../clients/mica_rust/examples/plugin_frame_bench.rs) · 正式包 UI 冒烟脚本（`scripts/smoke-windows-plugin-packages.ps1`，一次性对照用，已删除，见 Git 历史） · [原始数据与摘要](../reviews/assets/plugin-windows-benchmark.json)

| 指标 | 基线 `96e7cffa` | 候选 `03ee8f13` | 变化 |
| --- | ---: | ---: | ---: |
| 安装后的 `mica-rust.exe` | 72,931,840 B | 77,891,072 B | +4,959,232 B（+6.80%） |
| Inno Setup 安装包 | 19,444,950 B | 20,571,581 B | +1,126,631 B（+5.79%） |
| 空配置冷启至首次非零布局（7 轮中位数与范围） | 888.81 ms（342.34–1,480.65） | 720.20 ms（126.78–786.04） | -168.61 ms |
| 冷启峰值工作集（7 轮中位数与范围） | 69.08 MB（67.52–80.23） | 70.21 MB（69.63–71.61） | +1.12 MB |
| 1,000 段长文输入 P50（3 轮中位数与范围） | 132.00 ms（131.68–139.80） | 136.77 ms（127.33–140.52） | +4.77 ms |
| 1,000 段长文输入 P95（3 轮中位数与范围） | 169.50 ms（152.15–211.41） | 175.02 ms（143.15–180.25） | +5.52 ms |
| 1,000 段长文虚拟列表滚动 P50（3 轮中位数与范围） | 6.33 ms（4.77–10.05） | 4.62 ms（3.47–6.43） | -1.71 ms |
| 1,000 段长文虚拟列表滚动 P95（3 轮中位数与范围） | 9.50 ms（6.74–156.88） | 8.71 ms（5.70–110.14） | -0.79 ms |

冷启动按基线与候选交替顺序执行 7 轮，每轮均创建全新的 `APPDATA`、`LOCALAPPDATA` 与 `MICA_DATA_DIR`。长文探针在 1,000 段中英文混排文档末尾连续输入 35 个字符，再经虚拟列表滚动 35 步（实际挂载行从 `935..999` 覆盖至 `820..999`），两版各交替跑 3 轮。

在同一份正式安装的 `03ee8f13` `mica-rust.exe` 上，通过 Windows UI Automation 和系统文件选择器跑完四类样例的完整生命周期。过程依次安装并启用 `example.paper`、`example.calendar`、`example.timeline` 与 `example.reading-workflow`，应用纸感主题、授权日历切换日期字段并翻月、导入 Markdown 围栏并渲染时间线预览、执行读书工作流追加与撤销，以及在默认知识库新建「读书笔记」。重启进程后从磁盘目录树重新打开该笔记，确认「摘录」与「阅读感想」两节正文保留。随后导入含时间线与 1,000 段落的长文，从导入到预览显示用时 `566 ms`，三轮长短页往返切换用时分别为 `165 / 173 / 175 ms`（长页到短页）和 `173 / 158 / 174 ms`（短页到时间线预览）。停用时间线扩展后，预览移除并回退为代码块编辑，进程线程数由活跃时的 25 降回 24，重新启用后恢复预览。最后四个扩展均升级至 `1.0.1`、启停并清除设置卸载。

## 接入条件与复测

Windows L2 已安装包的集成回放使用同一台机器、未优化测试构建。交错测量 15 次空线程创建并等待退出，以及读 SQLite 包、启动工作线程、执行[真实渲染客体](../../contracts/plugins/v1/runtime.md)、解析响应和在原会话领取结果。空线程的 P50 / P95 为 18.604 / 98.632 ms，完整调用为 150.522 / 555.694 ms。测量时同机正在进行多项 Cargo 构建，500 ms 客体执行限额从进入后台解释器开始计时。用 `cargo test --locked -p mica-client --lib measure_installed_guest_and_idle_worker -- --ignored --nocapture` 可重新打印原始微秒值。

```text
空线程 µs   7268 551 36887 24485 18604 95901 1341 2016 98632 407 46840 3370 65462 63250 16127
安装包 µs   58815 222090 150522 157543 160793 31016 555694 134325 208628 50202 93264 327232 225755 93820 105296
```

建议把执行放到后台线程，在耗尽分片或宿主调用返回时检查取消状态；每个调用另设累计 fuel 和截止时间，避免无限续加分片。准入时限制模块字节数和验证开销，按 Store 限制线性内存、内存个数、表和实例数，并独立限制宿主返回值、JSON 树深度及节点数。64 KiB 限制是该实验对单一线性内存的配置。宿主分配、线程栈、模块翻译和缓存仍需各自计量。任意访盘、网络、启动函数和 WASI 导入都应由对应的执行边界处理。首版以空 Linker 开始，仅显式注册 P01 已约定并完成鉴权的函数。

同机 release 客户端的包体增量、冷启动、长文编辑滚动与四类样例生命周期对照见上节，Web 构建依赖图与权限隔离、过期会话丢弃回归均已随 P03、P06 和 P14 落地。

## 原始测量入口

在空的临时目录中解压两个官方 zip，保留各自的顶层目录。下载包的 SHA-256 取自 GitHub Release asset digest，并经本地 Get-FileHash 校验。wasmi 为 `db70156ae945ccf7b346e314c75e7629738fdec4c8605b932dbf4b92725f7ed7`；Wasmtime 为 `d2f5853a1cded9b1256b45cd57686b6855e69049ef07fd4ad78feb78dfa3aada`。

将下段保存为 `probe.py` 后运行 `python probe.py`。它生成三个客体以及 `results.json`，保留全部样本、退出状态与错误文本。无界循环仅对配置了 fuel 或截止时间的运行器执行，外层子进程也有超时。

<details>
<summary>CLI 比较与 guest 生成脚本</summary>

```python
"""Usage: python probe.py in the directory containing the two extracted CLI archives."""
import json, math, statistics, subprocess, time
from pathlib import Path
root = Path(__file__).resolve().parent
bins = {name: next(root.glob(f'{prefix}-*/{name}.exe')) for name, prefix in [('wasmi','wasmi-v2.0.5'),('wasmtime','wasmtime-v51.0.0')]}

def module(name, body):
    # One () -> () function, one unbounded memory of one page, entrypoint _start.
    prefix = bytes.fromhex('0061736d01000000 010401600000 03020100 0503010001 070a01065f73746172740000')
    code = b'\x00' + bytes.fromhex(body) + b'\x0b'
    path = root / f'{name}.wasm'
    path.write_bytes(prefix + bytes([10, len(code)+2, 1, len(code)]) + code)
    return path

normal = module('ok', '41 2a 1a')  # i32.const 42; drop
loop = module('loop', '03 40 0c 00 0b')  # loop; br 0; end
# Return only when growing by one page is refused; successful growth traps.
growth = module('growth', '41 01 40 00 41 7f 47 04 40 00 0b')
engines = {
    'wasmi': [str(bins['wasmi']), '--fuel', '100000'],
    'wasmtime': [str(bins['wasmtime']), 'run','-C','cache=n','-C','parallel-compilation=n','-W','fuel=100000'],
}

def run(cmd):
    begin=time.perf_counter_ns()
    done=subprocess.run(cmd, capture_output=True, timeout=45)
    return round((time.perf_counter_ns()-begin)/1e6,3), done.returncode, done.stderr.decode(errors='replace')
def capture(name, args, expected):
    elapsed, code, err=run(args)
    if (code == 0) != expected:
        raise RuntimeError((name, elapsed, code, err))
    return {'ms':elapsed,'code':code,'stderr':err[-1000:]}
result = {'first_ms':{}, 'times_ms':{}, 'summary':{}, 'checks':{}}
for name,cmd in engines.items():
    result['first_ms'][name] = capture(name+' warmup',cmd+[normal],True)['ms']
    result['times_ms'][name] = []
for i in range(15):
    order=list(engines) if i%2==0 else list(reversed(engines))
    for name in order:
        result['times_ms'][name].append(capture(name,engines[name]+[normal],True)['ms'])
for name,cmd in engines.items():
    times=sorted(result['times_ms'][name])
    result['summary'][name]={'p50_ms':statistics.median(times),'p95_ms':times[math.ceil(.95*len(times))-1], 'exe_bytes':bins[name].stat().st_size}
    result['checks'][name+'/budget']=capture(name,cmd+[loop],False)
    result['checks'][name+'/allow-growth']=capture(name,cmd+[growth],False)
wt=[str(bins['wasmtime']),'run','-C','cache=n','-C','parallel-compilation=n','-W']
result['checks']['wasmtime/64KiB']=capture('size',wt+['max-memory-size=65536',growth],True)
result['checks']['wasmtime/5ms']=capture('deadline',wt+['timeout=5ms',loop],False)
output=json.dumps(result,ensure_ascii=False,indent=2)
(root/'results.json').write_text(output,encoding='utf-8')
print(output)
```

</details>

再建立独立目录 `wasmi-embed/src`。使用下列清单与源文件，运行 `cargo +1.100.0 run --release --manifest-path wasmi-embed/Cargo.toml -- .`。运行目录是前述三个客体的所在位置。该探针仅启用 standard library 和 Wasm 验证，不接入 WASI。

<details>
<summary>wasmi Rust 嵌入探针</summary>

```toml
[package]
name="wasmi-embed"
version="0.1.0"
edition="2024"
[dependencies]
wasmi={version="=2.0.5", default-features=false,features=["std","validate"]}
```

```rust
use std::{sync::OnceLock, time::{Instant, Duration}};
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder, TypedResumableCall};

fn invoke(bytes: &[u8], cancel: bool) -> Result<u128, Box<dyn std::error::Error>> {
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, bytes)?;
    let mut store = Store::new(&engine, StoreLimitsBuilder::new().memory_size(65536).build());
    store.limiter(|limits| limits);
    store.set_fuel(100_000)?;
    let instance = Linker::new(&engine).instantiate_and_start(&mut store, &module)?;
    let entry = instance.get_typed_func::<(), ()>(&store, "_start")?;
    if !cancel { entry.call(&mut store, ())?; return Ok(0); }
    let issued = OnceLock::<Instant>::new();
    let mut state = entry.call_resumable(&mut store, ())?;
    std::thread::scope(|scope| {
        scope.spawn(|| { std::thread::sleep(Duration::from_millis(5)); issued.set(Instant::now()).unwrap(); });
        loop {
            let TypedResumableCall::OutOfFuel(next) = state else { return Err("expected fuel yield".into()); };
            if let Some(when) = issued.get() { drop(next); return Ok(when.elapsed().as_nanos()); }
            store.set_fuel(100_000)?;
            state = next.resume(&mut store)?;
        }
    })
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let ok = std::fs::read(root.join("ok.wasm"))?;
    let growth = std::fs::read(root.join("growth.wasm"))?;
    let spin = std::fs::read(root.join("loop.wasm"))?;
    invoke(&growth, false)?;
    println!("memory: denied growth beyond 65536");
    for cancel in [false, true] {
        let mut times = Vec::new();
        for _ in 0..31 {
            let start = Instant::now();
            let ns = invoke(if cancel { &spin } else { &ok }, cancel)?;
            times.push(if cancel { ns } else { start.elapsed().as_nanos() });
        }
        times.sort_unstable();
        println!("{} p50_ns={} p95_ns={} samples={:?}",if cancel {"cancel"} else {"cold"},times[15],times[29],times);
    }
    Ok(())
}
```

</details>
