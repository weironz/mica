# Windows 可执行扩展 ABI v1

清单中 `module` 指向一个采用 Wasm core 格式的文件。同包视图、命令与围栏共用该模块，宿主在一次调用内创建独立的 Store、内存和实例。每次调用都从已验证的模块初态开始。Web、Android 以及尚未通过动态宿主验收的平台按[清单的逐项平台规则](README.md)装入声明式贡献。

## 客体导出

| 名称 | Wasm 类型 | 含义 |
| --- | --- | --- |
| `memory` | 线性内存 | 在本次调用中交换 UTF-8 JSON |
| `mica_alloc` | `(i32) -> i32` | 分配指定字节数，返回可写起始偏移 |
| `mica_call` | `(i32, i32) -> i64` | 以偏移和字节数读取请求，返回一个 64 位整数，高 32 位为响应偏移，低 32 位为响应字节数 |

指针和长度按无符号 32 位值解释。宿主在复制前核对长度及内存边界；每次调用完成后释放实例。模块导入白名单为空，宿主拒绝带启动段的模块。

## 请求与返回值

请求统一包含 `api_version`（当前为 1）、清单贡献 ID `contribution`、调用 `kind` 和 `input`。同一包内多个贡献按这些字段分派。下面是围栏调用示例。

```json
{"api_version":1,"contribution":"mica-example-probe-timeline","kind":"render","input":{"fence":"mica-example-probe-timeline","source":"2026-12-04 阅读","width_px":280,"appearance":"light"}}
```

| kind | input | 返回 |
| --- | --- | --- |
| `render` | [RenderRequest](wire/render-request.json)，围栏必须与贡献注册值一致 | [RenderResult](wire/render-result.json) 中的只读树或块内错误 |
| `view` | 可选 `action`、`value` 字符串，及 `pages` 数组。行字段为 `id`（UUID）、`title`、`created_at` 和 `updated_at`。日期为 RFC 3339 UTC 字符串，历史记录缺少日期时为 null。宿主仅投影已按目标权限裁切的页面摘要 | 一个 [ViewNode](wire/view.json) |
| `command` | [CommandRequest](wire/command-request.json)，其中 `command` 为贡献 ID | [CommandResult](wire/command-result.json)，由宿主决定是否允许提交 |

宿主接口为 `SessionAccess::run_guest(store, GuestCall { package, contribution, view, target, input })`。有界面挂载时传入该 `ViewLease` 的 ID。在宿主构建输入之前，应先以 P03 的授权范围获取正文或摘要。运行器另外按实际输入字段复核编辑选区、当前页正文、摘要等已授权能力，并在执行完成时检查授权修订、会话归属和安装身份。在归属 UI 的回调中同步调用 `SessionAccess::take_guest_result` 再展示结果。命令结果只是一次修改提案，写入时仍在权威编辑路径中核准写权限、快照和目标。

## 视图交互、查询和导航

宿主首次挂载时发送 `kind: "view"`。输入的 `today` 使用设备本地日期（YYYY-MM-DD）。`navigation` 是可持久化的整数映射，最多 16 个字段，字段名限 1–32 个 ASCII 字母、数字和下划线。宿主按账号、工作区、安装实例及贡献分别保存。按钮和选择器返回当前已挂载的动作 ID，选择器另外返回一个有效选项值。原生列表使用虚拟化，网格支持 1–12 列，选择器至多 128 项。

| 返回类型 | 字段与宿主处理 |
| --- | --- |
| `present` | `root` 为 v1 组件树，`navigation` 为下次调用或重启后恢复的导航状态。原有视图也可直接返回组件树。 |
| `query_pages` | 传入 `limit`（1–200）、可选 `filter`、`navigation` 和 `next`。筛选支持 `title_contains`、`folder`、`page_id`、`sort`（title / created / modified）、`descending`、`date_field`（created / modified）、UTC 时间 `from` 与 `until`。本地日历可在返回值顶层传 `from_local`、`until_local`（YYYY-MM-DD），由宿主转换为含起点、排除终点的时段。请求下一页时保持筛选条件，游标由宿主持有。 |
| `open_page` | `page_id` 为页面摘要中的视图 UUID。宿主重新验证目录、页面状态及当前打开权限，再取文档 ID 执行导航。 |
| `run_command` | 用户操作可返回 `command` 指定同一包内声明 `view` 入口的命令。宿主重新验证命令与目标。需要编辑器的命令只在侧栏关联到当前可编辑笔记时可用。 |

查询需要贡献获得 `pages.metadata.read` 授权。查询完成后，宿主再次调用同一贡献，此次输入带 `coverage`（`local_vault`、`cloud_workspace` 或 `cached_only`）、`has_more` 和当前页 `pages`。日期除 UTC 时间戳外，还提供 `created_local`、`updated_local` 两个可空的本地日期。插件应在这次调用返回视图；每次交互最多触发一次查询。用户可在云端视图中切换到设备缓存。点击笔记还需 `pages.open`。完整调用示例见[日历和近期清单](../../../examples/plugins/calendar/src/lib.rs)，可直接安装[示例包](../../../examples/extensions/calendar.micaext)。

## 资源与取消

Windows 通过后台工作线程执行（每进程最多同时四个）。模块上限 2 MiB，请求与响应分别为 256 KiB，每个实例允许一个内存（上限 16 MiB）、一个表（上限 8,192 个元素）。组件树最多 2,048 个节点，至多 16 层。模块启用验证及 wasmi 严格结构限制。每个调用最多获得 80 个 100,000 fuel 分片，时限为 500 ms，分配函数也使用同一预算。不可分割的操作若超过一个分片会被拒绝。

每个分片检查预算、取消、权限撤回与调用的生命周期。后台线程为验证、预翻译、实例化单独设置 1,000 ms 准备时限，客体代码从分配函数开始共享 500 ms。提前翻译使大函数不会在首次调用时意外消耗不可恢复的执行燃料。解析和验证阶段以 2 MiB 输入及引擎结构限制约束单步工作量。两个时限均为协作检查的截止时间，实际停止延迟包括当前验证步骤与操作系统调度。禁用插件、切换会话或关闭视图后，返回值不能覆盖旧界面。

## 回放

[客体源码](runtime/guest.rs)与[编译后的真实 Wasm](runtime/guest.wasm)共用一组测试。安装、启用后通过 L2 调用入口取回渲染树；错误回归覆盖模块导入、无限循环、内存上限、超长/越界输出、错误 JSON、会话与授权。该 fixture 的私有测试输入仅供宿主测试使用。

```bash
rustc --edition=2024 --target wasm32-unknown-unknown --crate-type cdylib -C opt-level=s -C panic=abort -C strip=symbols contracts/plugins/v1/runtime/guest.rs -o contracts/plugins/v1/runtime/guest.wasm
source scripts/lib-local.sh && source scripts/lib-receipt.sh
cargo_receipt 7 cargo test --locked -p mica-client --lib extension_packages::access::guest::tests
```

若系统使用 LLVM 提供的 WebAssembly 链接器，可在上述 rustc 命令额外传入 `-C linker=wasm-ld`。参考[选型实测](../../../docs/plans/plugin-runtime-evaluation.md)与[任务清单](../../../docs/plans/plugin-system-v1-tasks.md)。
