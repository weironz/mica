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

## 资源与取消

Windows 通过后台工作线程执行（每进程最多同时四个）。模块上限 2 MiB，请求与响应分别为 256 KiB，每个实例允许一个内存（上限 16 MiB）、一个表（上限 8,192 个元素）。组件树最多 2,048 个节点，至多 16 层。模块启用验证及 wasmi 严格结构限制。每个调用最多获得 80 个 100,000 fuel 分片，时限为 500 ms，分配函数也使用同一预算。不可分割的操作若超过一个分片会被拒绝。

每个分片检查预算、取消、权限撤回与调用的生命周期。后台线程在模块验证前后及实例化、输出复制边界检查耗时；解析和验证阶段以 2 MiB 输入及引擎结构限制约束单步工作量。500 ms 是协作检查的截止时间，实际停止延迟包括当前验证步骤与操作系统调度。禁用插件、切换会话或关闭视图后，返回值不能覆盖旧界面。

## 回放

[客体源码](runtime/guest.rs)与[编译后的真实 Wasm](runtime/guest.wasm)共用一组测试。安装、启用后通过 L2 调用入口取回渲染树；错误回归覆盖模块导入、无限循环、内存上限、超长/越界输出、错误 JSON、会话与授权。该 fixture 的私有测试输入仅供宿主测试使用。

```bash
rustc --edition=2024 --target wasm32-unknown-unknown --crate-type cdylib -C opt-level=s -C panic=abort -C strip=symbols contracts/plugins/v1/runtime/guest.rs -o contracts/plugins/v1/runtime/guest.wasm
source scripts/lib-local.sh && source scripts/lib-receipt.sh
cargo_receipt 7 cargo test --locked -p mica-client --lib extension_packages::access::guest::tests
```

若系统使用 LLVM 提供的 WebAssembly 链接器，可在上述 rustc 命令额外传入 `-C linker=wasm-ld`。参考[选型实测](../../../docs/plans/plugin-runtime-evaluation.md)与[任务清单](../../../docs/plans/plugin-system-v1-tasks.md)。
