# 为 Mica 编写扩展

v1 的安装单元是一个 `.micaext` 文件。用户在「设置 → 扩展」导入并启用包，再给需要数据的贡献授权。纸感主题只要 TOML 和 JSON，读书模板只要 TOML 和 Markdown。Windows 上的计算型视图、围栏预览和动态命令使用 Wasm。每个平台的实测状态见[任务清单](../plans/plugin-system-v1-tasks.md)。

## 用数据文件做主题或模板

以仓库根为工作目录。纸感样例的 `manifest.toml` 声明两款主题，每款各有浅色、深色和字体建议。复制该目录、修改发布者与包 ID，再编辑 `themes/paper.json`。颜色用 `#RRGGBB` 或 `#RRGGBBAA`；缺省颜色继承宿主。桌面开发时可在扩展设置选择该目录。修改源文件后重新加载，设备使用经过校验的快照。[纸感主题](../../examples/extensions/paper/manifest.toml) · [主题 schema](../../contracts/plugins/v1/theme.schema.json)

```sh
node scripts/pack-extension.mjs examples/extensions/paper paper.micaext
```

打包目录只放清单与资源，输出放到目录之外。打包工具计算清单和每个资源的 SHA-256。含有源代码的目录也可以在输出路径后逐个列出清单引用的相对资源路径。安装时 Mica 会验证路径、摘要、大小、清单和平台兼容性。

模板命令声明 `commands[].template`、`entrypoints` 和 `editor.insert`，资源写普通 Markdown。比如 `# {{书名}}` 会生成单行输入框，重复使用 `{{书名}}` 会复用同一个值。在命令面板、斜杠菜单和右键菜单分别用 `palette`、`slash`、`context` 声明入口。[读书模板](../../examples/plugins/reading-workflow/package/templates/reading.md) · [清单与设置字段](../../contracts/plugins/v1/README.md) · [清单 schema](../../contracts/plugins/v1/manifest.schema.json)

## 编译带 Wasm 的作者包

公开 Rust SDK 提供 `mica_plugin_sdk::export_guest!(handle)`。处理函数接收一个 v1 JSON 请求，返回一个 JSON 结果。日历使用 `export_guest!(json_bytes = handle)`，按自己的字段类型直接解码请求并写出 JSON，可减少大型视图的计算量。模块实例仅服务一次调用，把要恢复的视图状态放在协议允许的导航字段里。SDK 和样例各自拥有 Cargo workspace，作者可复制 SDK 和样例到新目录，并在作者包的 Cargo.toml 中将 `mica-plugin-sdk` 指向该 SDK 的位置。[Rust SDK](../../sdk/plugins/rust/src/lib.rs) · [ABI 与执行限额](../../contracts/plugins/v1/runtime.md) · [视图及命令消息](../../contracts/plugins/v1/wire.md)

以读书工作流为例，下列命令在 Git Bash 中运行。独立工作流只依赖公开 SDK。应用端更新插件时读取包内的 Wasm。

```sh
rustup target add wasm32-unknown-unknown
cargo build --manifest-path examples/plugins/reading-workflow/Cargo.toml --locked --target wasm32-unknown-unknown --release
cp examples/plugins/reading-workflow/target/wasm32-unknown-unknown/release/mica_reading_workflow.wasm examples/plugins/reading-workflow/package/plugin.wasm
node scripts/pack-extension.mjs examples/plugins/reading-workflow/package reading-workflow.micaext
```

| 作者样例 | 实际用途 | 权限边界 |
| --- | --- | --- |
| [纸感与高对比主题](../../examples/extensions/paper/manifest.toml) | 在外观设置中试用、取消或采用主题 | 无文档权限 |
| [笔记日历](../../examples/plugins/calendar/manifest.toml) | 标签中查看月份，侧栏中查看近期页面，在设备设置选择每页 5、10 或 15 条 | 读取已授权范围的页面摘要，打开时再次检查授权 |
| [历史时间线](../../examples/plugins/timeline/manifest.toml) | 预览 `mica-example-timeline-events` 围栏；切回源码可继续编辑 | 仅收到此块的源码、主题与宽度 |
| [读书工作流](../../examples/plugins/reading-workflow/package/manifest.toml) | 填写读书笔记、把选区转为摘录、追加感想、在选定文件夹新建页面 | 各条命令分别申请插入、读取和替换选区或创建页面 |

日历和时间线的资源与清单位于同一层。用对应作者项目的 Cargo.toml 执行上述构建后，将产物分别复制为 `calendar.wasm` 和 `timeline.wasm`。从源码目录打包时显式列出这一个资源。

```sh
node scripts/pack-extension.mjs examples/plugins/calendar calendar.micaext calendar.wasm
node scripts/pack-extension.mjs examples/plugins/timeline timeline.micaext timeline.wasm
```

从一个新目录复现全部四个包可用 `node scripts/test-plugin-examples.mjs <新目录>`。脚本只复制公开 SDK、样例源文件和打包工具，输出保存在该目录的 `packages/` 中。

## 调试、升级与恢复

先检查扩展设置中包 ID、版本、启用状态、可用贡献和当前工作区授权。解析错误包含出错字段或资源。视图运行错误显示在该视图，命令失败通过编辑器状态反馈。渲染扩展的原始围栏文本保存在笔记中，可以在停用插件的设备上继续编辑。[公开契约与 fixture](../../contracts/plugins/v1/README.md)

修改版本后重新打包，在测试设备安装新版。签名目录升级会比较发布身份与权限，权限扩大需重新确认。目录签名使用离线发行工具；作者包中的摘要用于校验内容，发行信任来自配置的目录公钥。[目录签名、升级与回滚](../../contracts/plugins/v1/catalog.md)
