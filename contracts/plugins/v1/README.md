# Mica 扩展清单 v1

在包根目录保存 UTF-8 编码的 `manifest.toml`。可以从[主题](theme.toml)、[独立视图](view.toml)、[围栏渲染器](renderer.toml)、[模板命令](workflow.toml)或[混合包](reading.toml)开始。消息与资源的 JSON 格式见[调用协议](wire.md)。

| 根字段 | 含义 |
| --- | --- |
| `id`、`name` | 稳定 ID 使用 `publisher.package`，两段均以小写 ASCII 字母开头，可含数字、连字符，末尾不能为连字符。`name` 为非空显示名称。发布者命名空间由 ID 的第一段提供；验证实际发布身份在安装与分发时进行。 |
| `version`、`api_version` | 包版本使用 SemVer 字符串。协议主版本为整数 1。 |
| `module` | 可执行贡献所需的包内模块相对路径。数据模板与主题单独使用时可省略。所有资源路径用 `/` 分隔，各段须可移植，不得越出包根目录。 |
| `platforms` | 可选的非空平台列表，取值为 `windows`、`macos`、`linux`、`web`、`android`。实际可用性取包、贡献与宿主支持范围的交集。 |
| `required_features` | 依赖特定宿主能力时显式列出，v1 识别 `themes`、`views`、`renderers`、`commands`。新增可选字段向前兼容，未知必需能力会拒绝装入。 |

每个包至少声明一项贡献，贡献 ID 在包内跨类型唯一。各贡献都可以进一步声明 `platforms` 和 `permissions`。缺省权限为空；权限声明仅表示所需操作，用户授权和写入时的最终校验由宿主承担。

| 贡献 | 字段 | 可申请的权限 |
| --- | --- | --- |
| `[[themes]]` | `id`、`path` 指向主题 JSON | 无 |
| `[[views]]` | `id`、`placement`（`tab` 或 `sidebar`），需模块 | `pages.metadata.read`、`pages.open` |
| `[[renderers]]` | `fence` 形如 `mica-example-reading-timeline`，前缀取包 ID 并将点替换为连字符。`id` 可省略，缺省使用围栏标识，需模块 | 无额外权限，输入为当前块 |
| `[[commands]]` | `id`、非空 `entrypoints`（`palette`、`slash`、`context`、`view`）。静态命令声明 Markdown `template`，动态命令使用模块 | 静态模板须声明 `editor.insert`。动态命令按需选择 `pages.metadata.read`、`pages.open`、`pages.create`、`editor.selection.read`、`editor.page.read`、`editor.insert`、`editor.replace` |

在仓库根目录运行 `node scripts/test-plugin-protocol.mjs`。脚本用同一个 Rust 入口在本机和 Wasm 虚拟机分别回放本目录的清单和 JSON 消息，比较执行回执。[开发任务与平台范围](../../../docs/plans/plugin-system-v1-tasks.md)

## 本地安装包

精选目录的签名工具、构建参数、升级与恢复入口见[随版目录、发布签名与恢复](catalog.md)。

日历与页面列表的授权、日期过滤、游标和离线覆盖范围见[页面摘要查询](page-summaries.md)。

动态贡献的模块导出、JSON 调用格式和运行限额见[Windows 客体 ABI](runtime.md)。

文件扩展名为 `.micaext`，内容为 UTF-8 JSON。将整个清单作为字符串写入 `manifest`，在 `manifest_sha256` 写入该字符串 UTF-8 字节的 SHA-256 十六进制摘要。`resources` 是从清单相对路径到资源对象的映射，每个对象的 `base64` 使用标准带填充 Base64，`sha256` 对解码后的原始字节计算。安装时校验清单、每个摘要及资源引用集合。此摘要用于检查包的完整性，目录发布者身份验证属于分发环节。

整个文件最大 16 MiB，清单最大 128 KiB，每个资源最大 8 MiB，最多 256 个资源。资源路径须与清单引用一一对应，同一文件可被多项贡献引用。新安装或内容有变的本地包需要用户启用；设置中显示该设备支持的贡献。桌面开发时可从包含 `manifest.toml` 的目录导入快照。

## 静态模板和短表单

动态命令新建页面的持久化、目录授权和断线重试语义见[工作流新建页面](page-creation.md)。

`commands[].template` 指向 UTF-8 Markdown。用两个花括号声明单行字段，例如 `# {{书名}}`。宿主按首次出现顺序显示输入框，重复的名称共享同一值。每个模板最多 12 个字段，每个值最多 1024 字节；原文与展开后正文分别限 128 KiB。用户填写的值按 Markdown 原文插入，只展开一遍。取消表单保留原文。提交使用 `editor.insert` 授权，在原光标或选区焦点插入；从斜杠菜单启动时会替换输入的命令标记。

## 宿主生成的插件设置

每个 `[[settings]]` 声明一个设备级字段。必填 `id`、`label`、`type` 和与类型匹配的 `default`。可用类型是 `boolean`、`text`（最多 1024 字节单行）、`integer`（必填整数上下限 `min`、`max`）和 `choice`（必填 `options`）。例如笔记日历可声明以下字段。

```toml
[[settings]]
id = "week-start"
label = "一周的首日"
type = "choice"
options = ["周一", "周日"]
default = "周一"
```

每包最多 64 个字段，设备按包保存配置。升级后，未保存的字段或不再满足新约束的值显示新版本默认值。写入时重新核对安装实例和字段类型；两个窗口修改不同字段互不覆盖。运行时请求的 `settings` 只包含本包已声明的有效值。

精选目录的签名工具、构建参数、升级与恢复入口见[随版目录、发布签名与恢复](catalog.md)。

日历与页面列表的授权、日期过滤、游标和离线覆盖范围见[页面摘要查询](page-summaries.md)。

动态命令新建页面的持久化、目录授权和断线重试语义见[工作流新建页面](page-creation.md)。
