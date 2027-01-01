# Mica 路线图 — 未完成事项

> 这份文件只放没做完的事；完成项整条搬入 [roadmap-done.md](roadmap-done.md)。
> 维护规矩：
> 1. 完成即搬走，不能只打勾；发版和询问下一步时逐条复核。
> 2. 「无 X」「不校验 Y」等否定式条目须对照代码核实，不能靠记忆。
> 3. 核实结论写在条目内（日期 + 依据）；不另维护容易失真的重复计数表。
> `[等用户]` 表示仅用户能解锁的发布、策略或实机验证；不是尚未排期。
> 2026-11-28 复核：安装包的隔离与上一版覆盖升级冒烟（`scripts/smoke-installer.ps1 -UpgradeFrom` / `scripts/release-canary.sh`）已于 2026-11-25 闭环，`mica-board 0.1.0` / `mica-md 0.1.0`（crates.io + npm）已于 2026-11-28 全部公开发布并移入 [roadmap-done.md](roadmap-done.md)；当时仅余 yrs 一项外部依赖。

## yrs 输入兜底

- `[需后端]` 等上游修复剩余普通 panic 后，重新验证并启用 `proptest_yrs.rs` 四条 ignored property。
  2026-10-08 之后已接入官方 yrs 0.28.0；异常分配和非法 UTF-8 已有默认回归，
  但 `block.rs:92` 仍可 panic。跟踪 [#415](https://github.com/y-crdt/y-crdt/issues/415)。
  服务端 `guarded_from_update` / `guarded_apply`、FFI `contain_yrs_panic`、CRC 与损坏缓存自愈继续保留。
  不据依赖升级改变注册策略，也不宣称任意输入全面安全。

## 停发旧名命令行文件

- `[等用户]` 命令行在 0.15.27 之后由 `mica-cli` 改名为 `mica`。为了让旧版 `mica-cli update` 还能找到新版，
  每次发布同时附上旧文件名 `mica-cli-X.Y.Z-*`。等旧版基本没人用时停发：删掉 `ci.yml` / `release.yml` /
  `release-artifacts.sh` / `release-publish.sh` / `release-canary.sh` 里的旧名。之后旧版更新会报 404，重跑安装脚本即可。

## 备份恢复新链路手工复演

- `[等用户]` 按 [dr-drill.md](../ops/dr-drill.md) 在空机上手工走一遍 Databasus + Zerobyte 恢复链路，
  重点是标为 `[待复演]` 的步骤 4、6、7，并记录新链路的 RTO。需要异机保存的 `secret.key`、`restic.pass`
  和 OSS 只读凭据。2027-01-01 核实：旧链路的自动演练工作流已删除，新链路尚无实机演练记录。
