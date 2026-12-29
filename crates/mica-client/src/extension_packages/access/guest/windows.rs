//! Windows-only interpreter. Each invocation owns its memory, worker permit and Store.
use crate::{t, tf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use wasmi::{
  Config, EnforcedLimits, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
  TypedFunc, TypedResumableCall, WasmParams, WasmResults,
};

use super::MAX_MESSAGE_BYTES;

const MAX_MODULE_BYTES: usize = 2 * 1024 * 1024;
const MEMORY_BYTES: usize = 16 * 1024 * 1024;
const FUEL_SLICE: u64 = 100_000;
const MAX_SLICES: u8 = 80;
const MAX_WORKERS: usize = 4;
const DEADLINE: Duration = Duration::from_millis(500);
const PREPARE_DEADLINE: Duration = Duration::from_millis(1000);
static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

pub(super) struct WorkerPermit;
impl WorkerPermit {
  pub(super) fn acquire() -> Result<Self, String> {
    ACTIVE_WORKERS
      .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
        (n < MAX_WORKERS).then_some(n + 1)
      })
      .map(|_| Self)
      .map_err(|_| crate::t!(super::WORKER_BUSY).into())
  }
}
impl Drop for WorkerPermit {
  fn drop(&mut self) {
    ACTIVE_WORKERS.fetch_sub(1, Ordering::AcqRel);
  }
}

struct Budget<F> {
  deadline: Instant,
  slices_left: u8,
  check_call: F,
}
impl<F: Fn() -> Result<(), String>> Budget<F> {
  fn check(&self) -> Result<(), String> {
    (self.check_call)()?;
    if Instant::now() >= self.deadline {
      return Err(t!("插件运行超时").into());
    }
    Ok(())
  }
  fn call<P: WasmParams, R: WasmResults>(
    &mut self,
    func: TypedFunc<P, R>,
    store: &mut Store<StoreLimits>,
    args: P,
  ) -> Result<R, String> {
    self.refill(store)?;
    let mut result = func
      .call_resumable(&mut *store, args)
      .map_err(|e| e.to_string())?;
    loop {
      self.check()?;
      match result {
        TypedResumableCall::Finished(value) => return Ok(value),
        TypedResumableCall::HostTrap(_) => return Err(t!("插件宿主调用失败").into()),
        TypedResumableCall::OutOfFuel(next) => {
          if next.required_fuel() > FUEL_SLICE {
            return Err(t!("插件指令超过单次计算限额").into());
          }
          self.refill(store)?;
          result = next.resume(&mut *store).map_err(|e| e.to_string())?;
        }
      }
    }
  }
  fn refill(&mut self, store: &mut Store<StoreLimits>) -> Result<(), String> {
    self.check()?;
    self.slices_left = self
      .slices_left
      .checked_sub(1)
      .ok_or(t!("插件计算量超过限额"))?;
    store.set_fuel(FUEL_SLICE).map_err(|e| e.to_string())
  }
}

fn compile(module: &[u8]) -> Result<(Engine, Module), String> {
  if module.len() > MAX_MODULE_BYTES {
    return Err(t!("插件模块过大").into());
  }
  let mut config = Config::default();
  config
    .consume_fuel(true)
    // Validate and translate before entering a resumable call. Lazy compilation
    // can consume a function's entire fuel slice before a resumable point exists.
    .compilation_mode(wasmi::CompilationMode::Eager)
    .allow_start_fn(false)
    .enforced_limits(EnforcedLimits::strict())
    .set_max_recursion_depth(256)
    .set_max_stack_height(64 * 1024);
  let engine = Engine::new(&config);
  let module = Module::new(&engine, module).map_err(|e| e.to_string())?;
  if module.imports().next().is_some() {
    return Err(t!("插件 v1 不允许外部导入").into());
  }
  Ok((engine, module))
}

struct Prepared {
  store: Store<StoreLimits>,
  memory: wasmi::Memory,
  alloc: TypedFunc<i32, i32>,
  call: TypedFunc<(i32, i32), i64>,
}

// Compilation rejects start functions. This step validates initial memory,
// tables, data segments and ABI exports without calling guest code.
fn instantiate(engine: Engine, module: Module) -> Result<Prepared, String> {
  let mut store = Store::new(
    &engine,
    StoreLimitsBuilder::new()
      .memory_size(MEMORY_BYTES)
      .table_elements(8192)
      .tables(1)
      .memories(1)
      .instances(1)
      .build(),
  );
  store.limiter(|limits| limits);
  let instance = Linker::new(&engine)
    .instantiate_and_start(&mut store, &module)
    .map_err(|e| e.to_string())?;
  let memory = instance
    .get_memory(&store, "memory")
    .ok_or(t!("缺少 memory 导出"))?;
  let alloc = instance
    .get_typed_func::<i32, i32>(&store, "mica_alloc")
    .map_err(|e| e.to_string())?;
  let call = instance
    .get_typed_func::<(i32, i32), i64>(&store, "mica_call")
    .map_err(|e| e.to_string())?;
  Ok(Prepared {
    store,
    memory,
    alloc,
    call,
  })
}

pub(crate) fn validate_release_module(bytes: &[u8]) -> Result<(), String> {
  let (engine, module) = compile(bytes)?;
  instantiate(engine, module).map(drop)
}

pub(super) fn execute(
  module: &[u8],
  input: &[u8],
  check_call: impl Fn() -> Result<(), String>,
) -> Result<Vec<u8>, String> {
  let mut budget = Budget {
    deadline: Instant::now() + PREPARE_DEADLINE,
    slices_left: MAX_SLICES,
    check_call,
  };
  budget.check()?;
  if input.len() > MAX_MESSAGE_BYTES {
    return Err(t!("插件输入过大").into());
  }
  let (engine, module) = compile(module)?;
  budget
    .check()
    .map_err(|e| tf!("插件准备阶段：{e}", "Preparing the plugin: {e}"))?;
  let Prepared {
    mut store,
    memory,
    alloc,
    call,
  } = instantiate(engine, module)?;
  budget
    .check()
    .map_err(|e| tf!("插件准备阶段：{e}", "Preparing the plugin: {e}"))?;
  // Translation belongs to bounded module preparation. All guest code, including
  // allocation, still shares the original invocation deadline and total fuel.
  budget.deadline = Instant::now() + DEADLINE;
  let length = i32::try_from(input.len()).map_err(|e| e.to_string())?;
  let pointer = budget.call(alloc, &mut store, length)?;
  memory
    .write(&mut store, pointer as u32 as usize, input)
    .map_err(|e| e.to_string())?;
  let result = budget.call(call, &mut store, (pointer, length))? as u64;
  let offset = (result >> 32) as usize;
  let bytes = result as u32 as usize;
  if bytes > MAX_MESSAGE_BYTES {
    return Err(t!("插件输出超过限额").into());
  }
  let mut output = vec![0; bytes];
  memory
    .read(&store, offset, &mut output)
    .map_err(|e| e.to_string())?;
  budget.check()?;
  Ok(output)
}
