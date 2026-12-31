# 09 — 撤销/重做、实时协作与远端合并

> **适用范围**：桌面端、Web、移动端。

## 核心不变量

1. **单一 CRDT 文档核心与单历史栈**：每篇文档底层唯一由 `mica_core::MicaDoc`（`yrs`）承载；撤销（`Mod+Z`）与重做（`Mod+Y` / `Mod+Shift+Z`）必须兼容协作前向操作语义，绝不把远端协作者的修改一并撤销掉。
2. **本地未提交编辑受代际保护**：远端快照或增量更新到达时，严禁覆盖用户正在输入且尚未确认落盘的本地块文本与 marks（文本与 marks 偏移必须成对保留或成对采用，绝不可混拼）。
3. **异步提交绑定归属与代际**：跨 `await` 回写共享状态或持久化文档时，必须校验当前账号/服务器源/页面 ID 与编辑代际（遵循 `docs/dev/async-review-checklist.md`），防止切页慢请求写串页面。

---

## 能力与交互规格

### 撤销与重做
- **`CAP-09-01` 400ms 输入聚合与结构边界切分**：连续打字在静默窗口（约 `400ms`）内合并为一个撤销批次；遇到回车拆块、粘贴、删除块、切换块类型、表格结构操作、AI 批量改写等结构操作时立即切分批次，确保一键撤销精确回退一步。
- **`CAP-09-02` 全操作可撤销**：普通文本编辑、格式 toggle、块删除（含代码块 `(0,0)` 删除与框选批量删除）、底部自动追加行、表格单元格编辑与行列增删、粘贴、AI 块级改写，均进入统一 Undo/Redo 栈并正确维护 `can_undo` / `can_redo` 按钮灰显状态。

### CRDT 实时协作与远端合并
- **`CAP-09-03` 增量 yrs 更新广播与接收**：本地编辑输出最小 `yrs` v1 增量 update，通过 WebSocket 与离线 outbox 同步到云端；远端 peer 的 update 应用时不回声触发本地持久化死循环。
- **`CAP-09-04` 远端合并不丢光标（`SelectionReconcile`）**：
  - 远端在光标所在块之前插入/删除块，或在光标所在块内修改文字时，按 `block_id` 与文本 diff 自动重映射本地选区起止偏移。
  - 若远端删除了本地光标所在的块，按旧文档邻接关系优先跳到后继存活块开头，再回退到前驱存活块末尾（不机械停留在已移位的旧数字下标）。
- **`CAP-09-05` 离线优先与失败重试**：断网时所有本地编辑照常写入本地 SQLite / IndexedDB 持久化与同步 outbox；网络恢复后按指数退避自动重连重放，写队列失败必须明确向用户报错而非静默吞掉编辑，并在恢复连接或切换页面时自动重试。离开的页面若还有服务器没确认的改动，由后台连接补发，不用再打开那一页。
- **`CAP-09-06` 同页协作光标**：正文按块 ID 和 UTF-16 偏移，在实际排版行上显示远端连接的光标和名称。表格、代码等独立编辑控件只收到块级位置，标记显示在块边。移到其他块、离开房间、切页或连接断开时移除旧标记。
- **`CAP-09-07` 服务端多副本协作**：同一数据库上运行多个 API 副本时，连到不同副本的人仍能实时看到彼此的修改（含加密页面）、在线人数和光标；某个副本停止或通知中断后，打开着的页面自动补齐缺失内容，已离开者的光标随之消失。
- **`CAP-09-08` 同步完成前写的内容不丢**：打开云端页面先显示缓存，同步文档随后到达。此前在正文或表格里写的内容并入同步文档并发给服务端，别的设备改过的地方不被旧缓存覆盖；同一段文字或同一单元格两边都改过时，两份都留。光标留在原来的文字里，接着打的字不换位置。同步完成前就切到别的页面，改动仍会发给原页面；换了账号则不发，并提示没有保存。每次按键当场记在本机（桌面 `typing.db`，网页 IndexedDB），保存好或服务器确认后才删：程序崩溃、被强制结束或后台页面被系统清掉，最后一个字也在。本地页面下次启动时补上；云端页面在登录同一账号后自动补发，不用再打开那一页。标签页崩溃时，其他开着的标签页立即接手，不会和还开着的标签页重复发送。加密页面的记录用工作区密钥加密后才写入。

---

## 历史踩坑与反例

- 本机连接出现在房间的全量成员列表时须过滤自身连接。另一台设备即使登录同一账号，也可以有独立的光标。远端光标仅作显示，不能移动本地选区或拦截编辑手势。

- **反例 1（双撤销栈互相打架）**：当 L3 编辑器控件自带一套本地撤销栈、L2 `EditorSession` 又维护一套 CRDT 撤销栈时，`Mod+Z` 会出现回退不同步甚至文档错乱。必须在单栈 `EditorSession` 统一管理。
- **反例 2（文本留本地、marks 用远端导致格式错位）**：远端合并时保留了本地文本却无条件采纳了远端 `data.marks`，因为 marks 是字符偏移，导致加粗和链接凭空漂移到错误文字上。
- **反例 3（对已接入云端 CRDT 同步的页面再次调用 `load_markdown` 制造因果断层丢数据）**：重新点击当前已打开的云端页面（或执行 AI 覆写）时，`open_doc_internal` 先调用 `br.load_markdown(&md)` 在内存中新建了一个随机 `client_id` 且自带 `0..N` 初始化 clock 的合成 `MicaDoc`，随后 `doc_sync.open_cloud_doc` 因 `is_active_for == true` 直接返回、`inner.ready` 仍为 `true`；用户后续编辑发出的增量 diff 从 clock `N+1` 起步、永久缺失 `0..N`，服务端与其它端把全部后续编辑卡死在 `yrs` `pending_updates` 中表现为「页面变空」。必须做到：① 已激活云端文档严禁调用 `load_markdown` 覆写；② `MicaDocumentBridge` 严格维护 `crdt_synced` 血缘标志，仅 `load_crdt_doc` 水合后的会话才允许发送 `on_crdt_diff`；③ `DocSyncController::push_local_diff` 在入队前校验本地 diff 不引入 `has_pending_updates()` 因果断层；④ Web 端与 `SyncEngine` 共享同一 53-bit `client_id`，且 `Ready` 到达前对新建空白页的早期编辑通过 `pre_sync_dirty` 重放保留。
- **反例 4（`ensure_root_in_doc` 调用 `set_blocks(root_id, &[root])` 误删整篇文档）**：`MicaDoc::set_blocks` 会删除不在切片中的所有已有块；若文档的 `meta.root` 缺失或指向不存在的块，首次编辑触发 `ensure_root_in_doc` 会清空 `blocks_map` 中全部存量块。必须使用非破坏性的 `MicaDoc::ensure_root_block`，且 `EditorSession::from_doc` 在 `meta.root` 为空时优先恢复已有 `page` / 含子块节点。
- **反例 5（同步到达时丢掉刚打的字）**：缓存页面编辑后，只有服务端页面为空才补回改动，非空页面里的字直接被同步文档盖掉；光标也只在两边块完全一致时才保留，Markdown 不记空段落，差一个空段落就让后续的字落到页面开头。必须按「缓存原文 → 编辑后」的差异三方合并，光标按首尾相同的块对应。
- **反例 6（退出时没有收尾）**：应用没有监听退出，关掉标签页时还没同步完的字、桌面端最后 300ms 内的编辑都只在内存里。退出时必须同步落盘；网页端用单独的存储键，不和别的标签页各自持有的设置快照互相覆盖。
- **反例 7（保存只等停顿）**：每次按键都重新计时，不停打字就一直不保存，崩溃时丢掉的是整段而不是最后几个字。等停顿的保存必须有上限（本地页面 1 秒）。
- **反例 8（崩溃只丢一点点）**：隔一段时间存一次总有空档，靠等待时间猜别的标签页还在不在又让补发变慢。按键必须当场记下；标签页是否还在由浏览器的 Web Locks 判断，不用计时（只有纯 HTTP 站点没有这个能力，退回等 30 秒没有动静）。
- **反例 9（离开页面就没人发了）**：重新打开有本机副本的页面，立刻可写，改动先进本机队列；连接还没建立就切走，队列要等下次打开这一页才发，其他设备一直看不到。离开页面时必须把没确认的改动交给后台补发，确认后才删记录。加密页面在首次拉取前不知道服务器缺什么，不能算作已送达。
- **反例 10（同步文档没有撤销记录）**：同步前打的字并入同步文档后，撤销历史从空白开始，`Mod+Z` 撤不掉刚打的字。并入必须记为可撤销的一步。
- **反例 11（创建副本漏掉刚写的字）**：副本由服务器按自己的内容复制。请求前必须等这个工作区的改动送达；等不到就说明原因，不给一份缺内容的副本。
- **反例 12（副本带回的旧列表盖掉新文件夹）**：创建副本后会顺带取一次页面列表。取列表期间新建的文件夹不在里面，照用就会让它从侧边栏消失，这时在它下面新建的页面会落到根目录。期间有别的改动时不得使用这份列表，要等改动结束后重新取。

---

## 验收清单

| 编号 | 优先级 | 适用端 | 纯 Rust 状态 | 验证入口 |
| --- | --- | --- | --- | --- |
| `CAP-09-01` / `02` 单栈 Undo/Redo 与全操作覆盖 | P0 | 全端 | ✅ | `mica-editor::insert_text_split_and_backspace_merge_with_undo_redo` + `ai_block_edits_apply_atomically_and_reject_stale_snapshot` |
| `CAP-09-03` 增量 yrs 合并与无回声 | P0 | 全端 | ✅ | `mica-editor::crdt_two_peer_remote_merge_preserves_local_caret_and_undo` + `mica-core::root_invariant` + `mica-editor::ensure_root_in_doc_never_wipes_existing_blocks_when_root_missing` + `mica_rust::doc_sync_session::tests::synthetic_markdown_session_suppresses_crdt_diff_until_load_crdt_doc_binds_lineage` |
| `CAP-09-04` 远端合并选区重定位 | P0 | 全端 | ✅ | `mica-editor::reconcile_selection_tracks_remote_insert_and_block_shift` |
| `CAP-09-06` 同页协作光标 | P1 | Web ✅ / 桌面 🟡 | Chromium 双会话已实测，桌面通过无头回归 | `e2e/web_e2e.mjs` 场景 4、`remote_cursor_moves_between_prose_blocks_and_leaves` |
| `CAP-09-08` 同步完成前写的内容不丢 | P0 | 全端 | ✅ | `doc_sync_session::tests::regression_typing_before_the_synced_document_arrives_is_kept_and_sent` + `doc_sync_session::tests::regression_a_cell_typed_before_the_synced_document_arrives_is_kept_and_sent` + `doc_sync_session::tests::regression_typing_on_a_page_left_before_it_synced_is_handed_over` + `mica-client::table_cells_written_on_both_sides_all_stay` + `continuous_save::regression_a_local_page_is_saved_while_typing_goes_on` + `continuous_save::regression_the_last_key_before_a_crash_is_there_after_a_restart` + `typing_log::tests::regression_the_last_key_before_a_crash_is_kept_on_a_synced_page` + `typing_log::tests::regression_the_last_key_before_a_crash_is_kept_on_a_syncing_page` + `typing_log::tests::an_encrypted_page_is_logged_only_sealed` + `e2e/input_keys.mjs`（Chromium，CPU 限速 6 倍）+ `editor_bridge::tests::regression_what_was_typed_before_the_page_synced_can_be_undone` + `e2e/bad_timing.mjs` + `e2e/bad_timing_encrypted.mjs` |
| `CAP-09-07` 服务端多副本协作 | P1 | 服务端 | ✅ | `an_update_reaches_the_other_replica_once` + `an_encrypted_update_reaches_the_other_replica` + `whatever_was_missed_makes_the_clients_catch_up` + `presence_is_shared_and_removed` |
| `CAP-09-05` 本地 SQLite / IndexedDB 离线存储与云同步重试 | P0 | 桌面/Web | ✅ | `storage_and_sync`（`cap_09_05_multi_cycle_disconnect_backoff_outbox_and_remote_convergence` 多轮断连/重启 SQLite outbox/退避与并发合并回归）+ `doc_sync_session::tests::per_page_sync_receipt_tracks_pending_offline_and_server_ack` + 真实 Chromium `e2e/web_e2e.mjs` `[5]` & `[18]`（断网编辑 → `mica_sync_v1` outbox → 关页重连 → 服务端 Postgres Markdown API 收敛确认）+ `e2e/bad_timing.mjs` |

---

## 插件编辑与协作

- 静态模板在原页面的插入点生成 Markdown，标题和列表保留各自的块类型。取消表单保持原文，成功后一次撤销恢复插入前的内容。
- 动态命令取得的选区绑定块 ID、UTF-16 位置和原文。协作者在其他段落的编辑保留；目标内容变化后，旧提议失效。创建页面的操作 ID 随设备队列持久化，数据库回执用于重连后识别同一次创建。即使页面已写入而侧栏读取遇到断线，设备也会保留请求，恢复后显示服务器确认的页面和标题。
- 桌面、Web 与 Android 的界面及协作实测分别记在 [P05、P11、P14 验收清单](../plans/plugin-system-v1-tasks.md)。

## 演进记录

- **2026-12-31（坏时机测试，`CAP-09-01`/`05`/`08`）**：新增 `e2e/bad_timing.mjs`，在六种网络下把主要操作各走一遍，查出并修复反例 9、10、11，以及编辑尚未计入「已改动」时，迟到的旧正文会盖掉刚打的字。
- **2026-12-29（`CAP-09-07`，API 多副本）**：协作房间原先只在单个进程内广播。现在页面更新由数据库触发器（迁移 0055）随写入通知其他副本，在线状态由副本经 PostgreSQL NOTIFY 转发；监听连接断开时改用 `try_recv` 识别，重连后让打开的页面重新对齐。k3s 上 2 个 API 副本、4 个浏览器边编辑边滚动升级，请求无失败，按键全部保存。
- **2026-11-30**：将当前文档房间的远端位置接入虚拟列表行，使用本地正文光标的排版坐标绘制。

- **2026-11-23**：沉淀单栈 CRDT 撤销、本地脏块保护与 `SelectionReconcile` 契约。
- **2026-11-27**：根治云端 CRDT 因果断层导致页面变空事故（`PCIe-Switch`）：① `open_doc_internal` 对已由 `doc_sync` 接管的同页重开不再调用 `load_markdown`，AI 插入当前页改为 CRDT 原地追加；② `MicaDocumentBridge` 增加 `crdt_synced` / `pre_sync_dirty` 血缘守卫，禁止合成 Markdown 会话发射 `on_crdt_diff`，并在 `Ready` 到达时自动重放新建空白页的早期编辑；③ `DocSyncController::push_local_diff` 拒绝引入 `has_pending_updates()` 因果断层的本地 diff，且 Web 端与 `SyncEngine` 共享同一 53-bit `client_id`；④ 新增非破坏性 `MicaDoc::ensure_root_block`，彻底移除 `EditorSession::ensure_root_in_doc` 中的整文档 `set_blocks` 清空隐患。
- **2026-12-13（E2EE 实时密文 CRDT WebSocket 同步与压实闭环）**：`DocSyncController` 识别 `e2ee_v1` 工作区后自动切换至 `mica_sync::e2ee::E2eeSyncEngine` 经由 `/ws/workspaces/{ws}/documents/{doc}` 的 `e2ee.*` 密文帧通道双向同步（本地 diff 经 `MCE1` 加密后走 `e2ee.push`、远端 `e2ee.snapshot`/`e2ee.batch`/`e2ee.update` 内存解密合入 `MicaDocumentBridge`，按阈值自动调度 `e2ee.compact` 压实并汇报 `referenced_file_ids`，断线走 `4401` 单飞续期与指数退避重连）；本地 `VaultStore` 仅落 `MCE1` 密文且修复了 `seal_local_ciphertext` 的 AAD 一致性（由 `doc_sync_session::tests::e2ee_doc_sync_controller_roundtrips_ciphertext_ws_frames_and_persists_only_ciphertext` 回归验证）。
- **2026-12-13（`CAP-09-05` 真实浏览器断网重连服务端收敛黑盒收口）**：在 `e2e/collab_share_and_ux.mjs` `[18]` 补齐真实 Chromium 断网编辑 → 校验 `mica_sync_v1` outbox 非空 → 断网状态下关闭标签页 → 恢复网络重开页面 → 直查服务端 `GET /api/workspaces/{ws}/documents/{doc}/markdown` 确认离线编辑真实落库 Postgres，完成 `CAP-09-05` 收口转 ✅。
- **2026-12-26（显式逐页同步收据，`CAP-09-05`）**：在 `doc_sync_session.rs` 消费 `SyncEffect::AcceptedSeq(seq)` 与实时 `pending_local_count()`，新增纯函数 `format_sync_receipt_badge` 严格区分「已存本机 · N 条改动待同步」「正在同步（N 条待确认）…」「已实时同步 · 云端已确认 #seq (HH:MM:SS)」「有改动没有同步，只保存在本机」，绝不在本地存在未确认改动时宣称云端已确认。
- **2026-12-30（`CAP-09-08`）**：同步完成前在非空页面里打的字，不再被随后到达的同步文档盖掉（反例 5）。
- **2026-12-30（退出时保留未发改动，`CAP-09-08`）**：同步完成前关掉页面或程序，改动下次登录后补发（反例 6）。桌面端退出尚未实机验证。
- **2026-12-30（崩溃也不丢字，`CAP-09-08`）**：每次按键当场记在本机，保存或确认后才删；其他标签页崩溃时立即接手（反例 8）。本地页面连续打字时最多 1 秒存一次（反例 7）。
- **2026-12-31**：创建副本不再盖掉同时新建的文件夹（反例 12）；公式和图表在同步内容到达的瞬间被点开，不再丢掉这次点击。
- **2026-12-31（`CAP-09-08`）**：加密页面也纳入坏网络测试（`e2e/bad_timing_encrypted.mjs`）：写完就切走、换工作区、锁定、刷新，以及两人同时写。
