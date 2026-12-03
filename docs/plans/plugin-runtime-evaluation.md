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

## 接入条件与复测

Windows L2 已安装包的集成回放使用同一台机器、未优化测试构建。交错测量 15 次空线程创建并等待退出，以及读 SQLite 包、启动工作线程、执行[真实渲染客体](../../contracts/plugins/v1/runtime.md)、解析响应和在原会话领取结果。空线程的 P50 / P95 为 18.604 / 98.632 ms，完整调用为 150.522 / 555.694 ms。测量时同机正在进行多项 Cargo 构建，500 ms 客体执行限额从进入后台解释器开始计时。用 `cargo test --locked -p mica-client --lib measure_installed_guest_and_idle_worker -- --ignored --nocapture` 可重新打印原始微秒值。

```text
空线程 µs   7268 551 36887 24485 18604 95901 1341 2016 98632 407 46840 3370 65462 63250 16127
安装包 µs   58815 222090 150522 157543 160793 31016 555694 134325 208628 50202 93264 327232 225755 93820 105296
```

建议把执行放到后台线程，在耗尽分片或宿主调用返回时检查取消状态；每个调用另设累计 fuel 和截止时间，避免无限续加分片。准入时限制模块字节数和验证开销，按 Store 限制线性内存、内存个数、表和实例数，并独立限制宿主返回值、JSON 树深度及节点数。64 KiB 限制是该实验对单一线性内存的配置。宿主分配、线程栈、模块翻译和缓存仍需各自计量。任意访盘、网络、启动函数和 WASI 导入都应由对应的执行边界处理。首版以空 Linker 开始，仅显式注册 P01 已约定并完成鉴权的函数。

正式选型要在同机 release 客户端上对照空载、打开含时间线的长文档、快速切页和禁用插件，记录安装包增量、首屏、输入延迟、内存峰值和取消后资源回收。增加读块渲染与写入命令的权限隔离测试、过期会话调用丢弃测试，并验证 Web 构建的依赖图。P06 的集成验收仍依赖 P02/P03。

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
