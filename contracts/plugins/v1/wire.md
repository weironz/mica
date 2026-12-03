# 插件 v1 的资源与消息

清单的 `api_version = 1` 选择本协议。主题、原生视图和调用消息使用 UTF-8 JSON，对象字段名与 `type` 值使用小写蛇形。可选字段缺省时使用本页定义的默认值。读取器可忽略新增的可选对象字段；遇到无法识别的操作或组件类型，应将该次调用报告为不兼容。包大小、运行时预算、权限和结果归属由客户端验收。下列六个文件同时是作者可用的示例和往返测试的输入。

## 主题文件

参见[纸感主题示例](wire/theme.json)。`light` 和 `dark` 均可选，每个变体支持 `colors` 和 `syntax` 两个对象。颜色为 sRGB 的 `#RRGGBB`，可在末尾追加两位 alpha。未提供的颜色继承宿主主题，遇到未来新增的角色名时宿主继续使用它认识的角色。

| 字段 | v1 支持的键或值 |
| --- | --- |
| `colors` | `surface`、`sidebar`、`overlay`、`text`、`text_muted`、`border`、`focus`、`selection`、`link`、`quote`、`code_background`、`success`、`error` |
| `syntax` | `keyword`、`string`、`comment`、`number`、`function`、`type`、`punctuation` |
| `body_fonts`、`heading_fonts` | 按优先顺序列出设备字体或系统回退族，选择第一个可用值。用户显式字体与辅助功能偏好优先 |

## 原生视图

参见[阅读清单组件树](wire/view.json)。每个节点使用 `type` 标识组件，文本按纯文本处理。宿主解释图标名称并绘制原生控件。布局容器的子项按数组顺序排列。

| 类型 | 必需字段 |
| --- | --- |
| `text`、`icon`、`empty`、`divider` | 分别为 `text`、`name + label`、`message`、无 |
| `row`、`column`、`list` | `children` 组件数组 |
| `grid` | `columns`（1–255），`children`。宿主可依据设备与组件预算拒绝过宽的网格 |
| `button` | 可访问名称 `label` 与本视图的 `action` ID |
| `select` | `label`、`action`、`options`（各项为 `value` 和 `label`），可选 `selected` 指定当前值 |

动作由用户操作触发。宿主把动作 ID 路由回发起视图的贡献实例；显示按钮本身不产生写入，新页面或编辑提案仍经相应命令校验。

## 围栏渲染

[渲染请求](wire/render-request.json)包含已注册的 `fence`、本块 `source`、可用逻辑像素宽度 `width_px`、浅深模式 `appearance`（`light` 或 `dark`）及可选宿主语义色 `colors`。[渲染结果](wire/render-result.json)的 `type` 为 `view` 时携带 `root`。整棵组件树仅允许只读节点，任何层级出现按钮或选择器都会导致输出校验失败。插件也可以返回 `{"type":"error","message":"日期格式无效"}`。宿主在该块显示错误，仍可切换回围栏源码。

## 工作流命令

[调用请求](wire/command-request.json)必含 `command`。按上下文可提供不透明编辑目标 `target`、用户选择的目标目录句柄 `folder`、选区快照 `selection_markdown`、单独授权的当前页快照 `page_markdown`，以及短表单字符串键值 `fields`。宿主只发放本次命令有权使用的输入。空的选区快照与没有授权读取选区是两种状态，后者省略字段。

| 单次返回的 `type` | 数据与语义 |
| --- | --- |
| `insert_markdown`、`replace_selection`、`append_markdown` | `target`、`markdown`；分别请求在插入点插入、替换原选区、在目标之后追加。[插入结果示例](wire/command-result.json) |
| `create_page` | `folder`、`title`、`markdown`；宿主在用户选择的目录下创建一页 |
| `open_page`、`open_view` | 分别提供 `page_id`、`view_id`；打开时检查当前权限或贡献归属 |
| `cancelled`、`error` | 用户取消或插件报告失败；`error` 附可读的 `message` |

JSON 每次只表示一个提案。请求中的句柄只在对应调用及权限范围内有效。插件返回的字符串不会延长授权，也不指定账号、服务器、操作去重键或 CRDT 事务。宿主记录这些信息并在执行时核对。该协议定义稳定的数据形状，放行规则、资源预算、安装与交互细节按[开发任务](../../../docs/plans/plugin-system-v1-tasks.md)推进。
