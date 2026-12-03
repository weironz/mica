# 页面摘要查询

授权绑定当前安装版本、贡献、账号和工作区。列表需要 `pages.metadata.read`。从列表打开页面时，宿主同时检查 `pages.metadata.read` 与 `pages.open`，并根据当时的目录归属重新查找页面。撤权、关闭视图或切换账号会使正在返回的结果失效。

## 查询与分页

宿主的 `SessionAccess::page_summaries` 接受 `Query`。文件夹授权根由宿主从本机授权记录读取。插件可以传 `filter.folder` 进一步限制到指定文件夹的后代。查询只返回同工作区、仍在可访问目录树中的文档。每条数据含页面视图的 `id`、`title`、`created_at` 和 `updated_at`。

| 字段 | 约定 |
| --- | --- |
| `filter.page_id` | 只查指定页面，仍须在授权目录内 |
| `filter.title_contains` | 区分大小写的字面子串，最多 1024 个 UTF-8 字节 |
| `filter.sort` | `title`、`created`、`modified`，默认 `modified` |
| `filter.descending` | 默认升序，设为 `true` 后主排序键降序 |
| `filter.date_field` | `created` 或 `modified`，默认 `modified`，可独立于排序键选择 |
| `filter.from`、`filter.until` | RFC 3339 时间，前含后不含，可以只给一端。未知日期排除在有日期范围的结果之外 |
| `limit` | 每页 1–200 条，默认 50 |
| `cursor` | 将上一页的 `next` 原样带入同一查询。工作区、文件夹授权根或筛选条件发生变化时从第一页重新查询 |

标题按 UTF-8 字节序排序。相同标题或相同时间按页面 UUID 升序。缺少日期的条目在日期排序时列在末尾。分页读取实时数据，页面被移动、删除或编辑后，后续请求按当时的数据计算。

## 数据覆盖范围与日期

返回的 `coverage` 说明结果的来源。 `local_vault` 为本地库数据，`cloud_workspace` 为服务器按当前工作区成员关系计算的结果，`cached_only` 表示该账号在本机已有的页面元数据。服务器连接中断后，由调用者明确选择设备缓存，并向用户显示缓存状态。

创建日期取页面的创建时间。修改日期合并页面元数据更新与已保存的正文修改。旧版 SQLite 元数据缺失时保留空日期，能够从已保存快照确认修改时间的页面可返回该时间。云端缓存保留服务器给出的时间。所有日期在协议中均为 RFC 3339，日历按用户时区计算月初、月末边界后传入查询。
