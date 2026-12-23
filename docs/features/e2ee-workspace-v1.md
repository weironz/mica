# 可选端到端加密工作区（E2EE Workspace v1）协议设计文档

> **状态**：Phase 1（M1–M5）已实现并通过全量单元、无头 UI E2E 与 PostgreSQL 16 真库验证  
> **适用范围**：`crates/mica-crypto`（新增）、`crates/mica-core`、`crates/mica-sync`、`crates/mica-client`、`crates/api-server`、`clients/mica_rust`（桌面端 / Web / 移动端）  
> **前置基线**：Migration `0042_plugin_page_creations.sql`、`WS_PROTOCOL_VERSION = 1`、`blob_gc.rs`

> **本文是实现前的设计稿**，下文帧示例与「一期不做多人」等边界以此处为准（2026-12-22 对照代码核对）：
>
> - **帧字段**：字段平铺在帧顶层；拉取用 `after_rid`，水位用 `latest_rid`（示例里的 `since_rid` / `head_rid`），每批上限 256 帧。权威定义在 `crates/api-server/src/routes/e2ee/ws_e2ee.rs` 与 `crates/mica-sync/src/e2ee.rs`。
> - **连接**：加密工作区的文档 WebSocket 必须带 `e2ee=1`（否则 426）与 `client=web|desktop`。
> - **多人与轮换**：三期已支持成员密钥分发与 `key_epoch` 轮换。历史密文仍以旧 epoch 密钥封装，客户端保留全部已取得的历史密钥；遇到没有的 epoch 先停在该处拉取自己的密钥包裹，不跳过。
> - **拒收**：`error` 帧为 `key_epoch_mismatch` 时附带当前 `key_epoch`，客户端换用新密钥重新封装未确认的编辑。只读成员不能推送或压实。
> - **压实**：发起前先拉取追平到最新 `rid`，再提交快照。
> - **密钥延续**：轮换后仍能读旧内容的密钥链、设备配对的核验码协议、账号身份与备份码，以
>   [e2ee-key-continuity.md](e2ee-key-continuity.md) 为准，取代本文 §2.4 的配对流程。

---

## 1. 目标、安全模型与一期边界

### 1.1 设计目标

为 Mica 引入**工作区级可选的端到端加密能力（`encryption_mode = 'e2ee_v1'`）**：

1. **零知识服务端**：加密工作区的文档正文（`MicaDoc` CRDT 增量与快照）、白板状态（`mica-board`）、目录树节点名称与图标、历史版本及图片/文件附件，离开客户端前即完成加密；服务端、数据库与对象存储仅持有密文与最小路由元数据。
2. **对现有工作区零影响**：普通明文工作区（`encryption_mode = 'none'`）保持 100% 既有同步、搜索、公开分享、多人协作、云端 AI 与远程 MCP 路径不变。
3. **全栈纯 Rust 单一实现**：新增零 C 依赖纯 Rust crate `crates/mica-crypto`，桌面端 / WebAssembly / Android / iOS / CLI 共享完全同一份密码学原语、信封编解码与 AAD 构造逻辑。
4. **对标 Quiet.md 的无门槛多端体验**：默认通过「已信任设备扫码 / 一键授权」同步密钥，不强制用户记住复杂主密码，同时以 256-bit 恢复码作为全部设备丢失时的唯一兜底。

### 1.2 威胁模型与信任边界

- **防护目标**：
  - 数据库泄露 / 备份文件泄露 / 对象存储（S3）桶泄露；
  - 诚实但好奇的服务器运维方或被入侵的 API 进程被动窃听；
  - 恶意服务端主动篡改密文、将 A 文档密文调包至 B 文档、或试图将加密工作区降级为明文工作区（通过 AEAD + 强绑定 AAD + 客户端工作区模式钉扎防御）。
- **明确的非目标 / 固有边界**：
  - **Web 端信任边界弱于原生客户端**：浏览器中的 WASM 由服务端下发，若服务端被攻陷并下发恶意前端代码或站点存在 XSS，无法阻止浏览器内明文被窃取。产品 UI 需明确提示「桌面/移动端签名客户端为最高安全边界」，并在账号设置中允许用户禁止 Web 端解锁加密工作区。
  - **结构元数据不隐藏**：服务端仍可见 `workspace_id`、`document_id`、`view_id`、`parent_view_id`、`position`、`object_type`、`is_deleted`、密文大小、修改时间及 `file_id` UUID 引用关系（这是保留树结构不变量与安全 Blob GC 的必要最小集合）。
  - **一期不做多人团队 E2EE**：Phase 1 加密工作区仅允许单人（`owner`）多设备使用；多成员动态进出与 Epoch 密钥轮换（或 MLS）留待 Phase 2 按需评估。
  - **不支持明文工作区原地转加密 / 加密工作区原地降级**：避免历史明文版本、旧日志与派生索引残留导致“假加密”；需迁移时通过客户端导出/导入至新工作区完成。

### 1.3 加密工作区功能降级矩阵

| 能力 | 普通工作区（`none`） | 加密工作区（`e2ee_v1` 一期） | 说明 |
| --- | :---: | :---: | --- |
| 实时多端 CRDT 同步 & 离线编辑 | ✅ | ✅ | 改为密文追加日志 + 客户端压实 |
| 文档缩略图 & 拟物文件夹卡片 | ✅ | ✅ | 客户端本地解密缓存生成 |
| 无限白板 & 内嵌画板 | ✅ | ✅ | 密文存储 |
| 版本历史 & 命名检查点 | ✅ | ✅ | 存入 `e2ee_document_versions` |
| 图片上传 / 预览 / 灯箱下载复制 | ✅ | ✅ | 客户端分块加密上传、解密渲染 |
| 全文搜索 & 反向链接 & 关系图 | 服务端 + 本地 | **仅本地索引** | 客户端后台拉齐密文在本地建索引 |
| 公开分享链接 `/s/{token}` | ✅ | ❌ 禁用 | 数据层触发器 + API 双重拒绝 |
| 邀请协作成员 | ✅ | ❌ 一期禁用 | 仅允许 `owner` 单成员 |
| 服务端云端 AI | ✅ | ❌ 禁用 | 服务端不接触明文（未来可扩展客户端直连） |
| 远端无密钥 MCP / CLI | ✅ | ❌ 拒绝 | 须使用持有本地解密密钥的客户端 MCP/CLI |

---

## 2. 密码学选型与密钥层次（`crates/mica-crypto`）

### 2.1 纯 Rust 依赖选型（全部兼容 `wasm32-unknown-unknown`）

| 能力 | Crate | 算法与参数 | 选用理由 |
| --- | --- | --- | --- |
| 对称 AEAD | `chacha20poly1305` | **XChaCha20-Poly1305**（256-bit key, 192-bit random nonce, 128-bit tag） | 192-bit 随机 Nonce 消除离线多设备随机碰撞风险；无 AES-NI 的 ARM 手机与 WASM 上性能稳定且恒定时间 |
| 口令/恢复码 KDF | `argon2` | **Argon2id**（`m = 65536 KiB`, `t = 3`, `p = 1`, 16B random salt） | 抗 GPU/ASIC 离线爆破；移动端/WASM 耗时约 150–400ms 可接受 |
| 子密钥派生 | `hkdf` + `sha2` | **HKDF-SHA256** | 标准域分离，防止跨实体/跨用途密钥复用 |
| 经典密钥交换与签名 | `x25519-dalek` + `ed25519-dalek` | **X25519** + **Ed25519** | 设备身份认证 + ECDH 协商 |
| 后量子混合封装 | `ml-kem` | **ML-KEM-768**（NIST FIPS 203） | 与 X25519 组成混合 KEM，对齐 Quiet.md 抗量子标准，纯 Rust 支持 WASM |
| 内存清零 | `zeroize` | `Zeroize` / `ZeroizeOnDrop` | 密钥离开作用域自动清零堆/栈内存 |
| 随机数 | `rand_core` + `getrandom` | OS CSPRNG / Web `crypto.getRandomValues` | 严禁自建 PRNG |

### 2.2 密钥层次结构

```mermaid
flowchart TD
    CSPRNG["CSPRNG (256-bit)"] --> WMK["Workspace Master Key (WMK, 32B)"]
    WMK --> KCV["KCV = HMAC-SHA256(WMK, 'mica-e2ee-v1/kcv' || ws_id)[0..16]"]
    WMK --> KMeta["K_meta = HKDF(WMK, 'mica-e2ee-v1/meta/' || ws_id || '/e' || epoch)"]
    WMK --> KBoard["K_board = HKDF(WMK, 'mica-e2ee-v1/board/' || ws_id || '/e' || epoch)"]
    WMK --> KDoc["K_doc(doc_id) = HKDF(WMK, 'mica-e2ee-v1/doc/' || ws_id || '/' || doc_id || '/e' || epoch)"]

    RecCode["Recovery Code (256-bit, 8x5 Crockford Base32 + CRC)"] --> Argon["Argon2id (salt_16B, m=64MiB, t=3, p=1)"]
    Argon --> RWK["Recovery Wrap Key (RWK, 32B)"]
    RWK --> Wrap["XChaCha20-Poly1305 Wrap(WMK)"]
    WMK --> Wrap
    Wrap --> ServerWrap["workspaces.e2ee_recovery_wrap (存服务端)"]

    FileRNG["CSPRNG per File (256-bit)"] --> FDEK["File DEK (32B)"]
    FDEK --> BlobEnc["分块 XChaCha20-Poly1305 (64 KiB/chunk) -> S3 Blob"]
    FDEK --> BlockRef["写入图片块 data.e2ee_file_key (随正文被 K_doc 加密)"]
```

- **Key Check Value (`e2ee_kcv`)**：16 字节单向校验值存放在 `workspaces.e2ee_kcv`。客户端拿到 WMK（通过恢复码、本地钥匙串或设备配对）后，本地立刻比对 `KCV`，可在解密任何文档前 100% 确认密钥正确且工作区身份未被篡改。
- **每文档独立密钥 `K_doc`**：即便极端情况下某文档出现实现 bug，也不会波及同工作区其他文档。
- **每文件独立随机 `File DEK`**：文件上传前随机生成 32 字节密钥；`File DEK` 与原始文件名、MIME 类型一起存放在已加密的文档块 `block.data.e2ee_file` 中，不暴露给 `files` 表。

### 2.3 密文二进制信封格式（Envelope v1）与强制 AAD 绑定

所有存入 `bytea` 字段的密文统一采用固定头部格式，便于未来版本演进与魔数校验：

```text
+------------+------------+----------------+----------------------------+------------------+
| magic (4B) | ver (1B)   | key_epoch (4B) | nonce (24B, XChaCha20)     | ciphertext + 16B |
| "MCE1"     | 0x01       | big-endian u32 | CSPRNG random 192-bit      | Poly1305 AEAD    |
+------------+------------+----------------+----------------------------+------------------+
最小长度 = 4 + 1 + 4 + 24 + 16 = 49 bytes
```

**强制 AAD（Associated Authenticated Data）规范**（长度前缀二进制拼接，严禁省略）：

| 加密对象 | 使用密钥 | AAD 绑定字段 | 防御攻击 |
| --- | --- | --- | --- |
| 文档增量更新 | `K_doc` | `"doc_upd" \|\| ws_id \|\| doc_id \|\| key_epoch \|\| client_op_id` | 防跨文档调包、防跨工作区重放 |
| 文档压实快照 | `K_doc` | `"doc_snap" \|\| ws_id \|\| doc_id \|\| key_epoch \|\| base_rid \|\| snapshot_gen` | 防旧快照回滚、防跨文档调包 |
| 历史版本检查点 | `K_doc` | `"doc_ver" \|\| ws_id \|\| doc_id \|\| version_id \|\| key_epoch` | 防版本串改 |
| 目录树节点元数据 | `K_meta` | `"view_meta" \|\| ws_id \|\| view_id \|\| key_epoch` | 防节点名跨视图交换 |
| 工作区名称 | `K_meta` | `"ws_name" \|\| ws_id \|\| key_epoch` | 防工作区名篡改 |
| 工作区独立白板 | `K_board` | `"ws_board" \|\| ws_id \|\| key_epoch` | 防白板跨区调包 |
| 分块附件 Blob（第 `i` 块） | `File DEK` | `"file_chunk" \|\| ws_id \|\| file_id \|\| chunk_idx(u32) \|\| is_final(u8)` | 防块重排、防尾部截断、防跨工作区引用 |

### 2.4 无密码多端配对协议（X25519 + ML-KEM-768 混合封装）

```mermaid
sequenceDiagram
    autonumber
    participant New as 新设备 (未解锁)
    participant API as Mica API Server (不可信中继)
    participant Old as 已信任设备 (持有 WMK)

    New->>New: 生成临时 X25519 密钥对 + ML-KEM-768 密钥对
    New->>API: POST /api/e2ee/pairings { workspace_id, pk_x25519, pk_mlkem768, device_meta_enc }
    API-->>New: 201 { pairing_id, expires_at (+5min) }
    New->>New: 展示 QR 码 / 6位核验码 SAS = SHA256(pairing_id || pk_x25519 || pk_mlkem768)[0..3] % 1000000

    Old->>API: 扫码或轮询 GET /api/e2ee/pairings/{pairing_id}
    API-->>Old: { pk_x25519, pk_mlkem768 }
    Old->>Old: 本地计算同一 6 位 SAS 核验码，用户肉眼比对一致后点击「允许」
    Old->>Old: X25519 ECDH -> ss1; ML-KEM-768 Encaps -> (ct_kem, ss2)
    Old->>Old: K_pair = HKDF(ss1 || ss2, "mica-e2ee-v1/pair/" || pairing_id || ws_id)
    Old->>Old: wrapped_wmk = AEAD_Enc(K_pair, WMK, aad=pairing_id || ws_id)
    Old->>API: POST /api/e2ee/pairings/{pairing_id}/approve { old_pk_x25519, ct_kem, wrapped_wmk }

    New->>API: 轮询 GET /api/e2ee/pairings/{pairing_id}
    API-->>New: { status: "approved", old_pk_x25519, ct_kem, wrapped_wmk }
    New->>New: 解封装恢复 ss1, ss2 -> K_pair -> 解密 WMK -> 校验 workspaces.e2ee_kcv
    New->>New: 将 WMK 写入系统安全存储 (Keychain/DPAPI/Keystore/WebCrypto)
    New->>API: DELETE /api/e2ee/pairings/{pairing_id} (即刻销毁中继记录)
```

> **已被取代**：上图的核验码由公开值直接算出，服务器可以反复更换自己的公钥与配对编号，直到撞出相同的 6 位码，因此不能防中间人。现行流程先承诺、后公开随机数，见 [e2ee-key-continuity.md](e2ee-key-continuity.md) 第 2 步。

### 2.5 各端密钥托管策略

- **桌面端（Windows / macOS / Linux）**：通过系统钥匙串（Windows Credential Manager / DPAPI、macOS Keychain、Linux Secret Service）按 `(account_origin, user_id, workspace_id)` 持久化 `WMK`；内存中使用 `Zeroizing<[u8; 32]>`，登出账号或切换环境立即清零。
- **移动端（Android / iOS）**：存入 Android Keystore / iOS Keychain（生物识别或锁屏解锁保护）。
- **Web 端**：默认优先使用 WebCrypto **non-extractable `CryptoKey`** 包裹存储于 IndexedDB（配合 `session-only` 可选模式：关闭标签页即清零，下次打开通过扫码或恢复码解锁），**严禁**写入 `localStorage` 明文。

---

## 3. PostgreSQL DB Schema 设计（Migration `0043_e2ee_workspaces.sql`）

### 3.1 核心设计决策：独立密文表 + 触发器强隔离

**刻意不复用** `workspace_updates`、`document_yrs_base`、`document_yrs_versions` 存放密文，原因有三：
1. 现有明文路径（搜索索引器、`store::current_payload`、历史导出、`blob_gc.rs`）与 `yrs 0.28.0` 解码器均假设 `state`/`payload` 是合法 lib0 v1 yrs 二进制（且已知 `yrs 0.28.0` 对非 yrs 字节存在上游 panic 风险）；
2. 独立密文表使任何既有 SQL 查询在结构上**不可能误读密文**；
3. 通过 Postgres `BEFORE INSERT / UPDATE` 触发器在数据层强制禁止明文/密文跨区混写与工作区加密模式降级（践行 `AGENTS.md`「业务规则只有一个权威判定点」）。

### 3.2 完整 DDL 草案

```sql
-- 0043_e2ee_workspaces.sql

-- 1. workspaces 扩展：声明工作区加密模式（创建后不可变更）
ALTER TABLE workspaces
  ADD COLUMN encryption_mode text NOT NULL DEFAULT 'none'
    CHECK (encryption_mode IN ('none', 'e2ee_v1')),
  ADD COLUMN e2ee_key_epoch integer NOT NULL DEFAULT 0,
  ADD COLUMN e2ee_kcv bytea,
  ADD COLUMN e2ee_recovery_wrap bytea,
  ADD COLUMN e2ee_recovery_kdf jsonb,
  ADD COLUMN encrypted_name bytea,
  ADD COLUMN e2ee_allow_web_unlock boolean NOT NULL DEFAULT true,
  ADD CONSTRAINT workspaces_e2ee_fields_consistent CHECK (
    (encryption_mode = 'none'
      AND e2ee_key_epoch = 0
      AND e2ee_kcv IS NULL
      AND e2ee_recovery_wrap IS NULL
      AND encrypted_name IS NULL)
    OR
    (encryption_mode = 'e2ee_v1'
      AND e2ee_key_epoch >= 1
      AND octet_length(e2ee_kcv) = 16
      AND e2ee_recovery_wrap IS NOT NULL
      AND e2ee_recovery_kdf IS NOT NULL
      AND encrypted_name IS NOT NULL)
  );

-- 冻结 encryption_mode，严禁降级或原地切换
CREATE FUNCTION prevent_workspace_encryption_mode_change() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.encryption_mode IS DISTINCT FROM NEW.encryption_mode THEN
    RAISE EXCEPTION 'workspaces.encryption_mode is immutable once created'
      USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER workspaces_freeze_encryption_mode
BEFORE UPDATE ON workspaces
FOR EACH ROW EXECUTE FUNCTION prevent_workspace_encryption_mode_change();

-- 2. views 扩展：加密工作区将 name/icon 存入 encrypted_meta，保留结构字段以维持树不变量
ALTER TABLE views
  ADD COLUMN encrypted_meta bytea;

CREATE FUNCTION enforce_views_e2ee_meta() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_mode text;
BEGIN
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = NEW.workspace_id;
  IF ws_mode = 'e2ee_v1' THEN
    IF NEW.encrypted_meta IS NULL THEN
      RAISE EXCEPTION 'e2ee workspace view requires encrypted_meta'
        USING ERRCODE = 'check_violation';
    END IF;
    -- 强制剥离明文标题与图标，避免误落盘
    NEW.name := '';
    NEW.icon := NULL;
  ELSIF NEW.encrypted_meta IS NOT NULL THEN
    RAISE EXCEPTION 'plaintext workspace view must not carry encrypted_meta'
      USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER views_enforce_e2ee_meta
BEFORE INSERT OR UPDATE ON views
FOR EACH ROW EXECUTE FUNCTION enforce_views_e2ee_meta();

-- 3. 加密文档快照表（客户端压实写入）
CREATE TABLE e2ee_document_snapshots (
  document_id       uuid PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
  workspace_id      uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  key_epoch         integer NOT NULL CHECK (key_epoch >= 1),
  base_rid          bigint NOT NULL DEFAULT 0,
  stream_pruned_rid bigint NOT NULL DEFAULT 0,
  snapshot_gen      bigint NOT NULL DEFAULT 0,
  ciphertext        bytea NOT NULL,
  byte_size         integer NOT NULL CHECK (byte_size >= 0),
  updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_e2ee_doc_snapshots_ws ON e2ee_document_snapshots(workspace_id);

-- 4. 加密文档密文增量追加日志（服务端只按 rid 追加与广播，绝不解码）
CREATE TABLE e2ee_document_updates (
  rid           bigserial PRIMARY KEY,
  workspace_id  uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  document_id   uuid NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  actor_id      uuid NOT NULL REFERENCES users(id),
  key_epoch     integer NOT NULL CHECK (key_epoch >= 1),
  client_op_id  uuid NOT NULL,
  ciphertext    bytea NOT NULL,
  byte_size     integer NOT NULL CHECK (byte_size > 0),
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (document_id, client_op_id)
);

CREATE INDEX idx_e2ee_doc_updates_doc_rid ON e2ee_document_updates(document_id, rid);
CREATE INDEX idx_e2ee_doc_updates_ws_rid  ON e2ee_document_updates(workspace_id, rid);

-- 5. 加密历史版本检查点
CREATE TABLE e2ee_document_versions (
  id                  uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  workspace_id        uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  document_id         uuid NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  key_epoch           integer NOT NULL CHECK (key_epoch >= 1),
  is_named            boolean NOT NULL DEFAULT false,
  encrypted_label     bytea,
  ciphertext          bytea NOT NULL,
  referenced_file_ids uuid[] NOT NULL DEFAULT '{}',
  created_by          uuid NOT NULL REFERENCES users(id),
  created_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_e2ee_doc_versions_doc ON e2ee_document_versions(document_id, created_at DESC);

-- 6. 加密文档图片/附件引用表与水位表（供 Blob GC 零误删扫描）
CREATE TABLE e2ee_document_file_refs (
  workspace_id    uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  document_id     uuid NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
  file_id         uuid NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  declared_at_rid bigint NOT NULL DEFAULT 0,
  PRIMARY KEY (document_id, file_id)
);

CREATE INDEX idx_e2ee_doc_file_refs_ws ON e2ee_document_file_refs(workspace_id, file_id);

CREATE TABLE e2ee_document_ref_watermarks (
  document_id          uuid PRIMARY KEY REFERENCES documents(id) ON DELETE CASCADE,
  workspace_id         uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  declared_up_to_rid   bigint NOT NULL DEFAULT 0,
  full_reconciled_rid  bigint NOT NULL DEFAULT 0,
  updated_at           timestamptz NOT NULL DEFAULT now()
);

-- 7. files 表扩展：标记加密 Blob（加密文件的 mime_type 统一为 application/octet-stream）
ALTER TABLE files
  ADD COLUMN is_encrypted boolean NOT NULL DEFAULT false,
  ADD COLUMN chunk_size   integer;

-- 8. 加密独立白板表
CREATE TABLE e2ee_workspace_boards (
  workspace_id uuid PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
  key_epoch    integer NOT NULL CHECK (key_epoch >= 1),
  ciphertext   bytea NOT NULL,
  updated_at   timestamptz NOT NULL DEFAULT now()
);

-- 9. 一次性设备配对信箱（仅存公钥与密文，5 分钟 TTL 自动过期清理）
CREATE TABLE e2ee_device_pairings (
  id             uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
  workspace_id   uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  user_id        uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  new_pk_x25519  bytea NOT NULL CHECK (octet_length(new_pk_x25519) = 32),
  new_pk_mlkem   bytea NOT NULL CHECK (octet_length(new_pk_mlkem) = 1184),
  status         text NOT NULL DEFAULT 'pending'
    CHECK (status IN ('pending', 'approved', 'consumed', 'expired')),
  old_pk_x25519  bytea,
  ct_kem         bytea,
  wrapped_wmk    bytea,
  created_at     timestamptz NOT NULL DEFAULT now(),
  expires_at     timestamptz NOT NULL
);

CREATE INDEX idx_e2ee_pairings_user_expires ON e2ee_device_pairings(user_id, expires_at);

-- 10. 强隔离触发器：拒绝在加密工作区写入明文同步、公开分享、邀请与第二成员
CREATE FUNCTION reject_plaintext_ops_in_e2ee_workspace() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_id uuid;
  ws_mode text;
BEGIN
  IF TG_TABLE_NAME IN ('workspace_updates', 'workspace_invitations', 'workspace_boards') THEN
    ws_id := NEW.workspace_id;
  ELSE
    SELECT workspace_id INTO ws_id FROM documents WHERE id = NEW.document_id;
  END IF;
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = ws_id;
  IF ws_mode = 'e2ee_v1' THEN
    RAISE EXCEPTION 'operation on % is forbidden for e2ee_v1 workspace %', TG_TABLE_NAME, ws_id
      USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER trg_no_plaintext_updates_in_e2ee
  BEFORE INSERT ON workspace_updates
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_plaintext_base_in_e2ee
  BEFORE INSERT OR UPDATE ON document_yrs_base
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_plaintext_versions_in_e2ee
  BEFORE INSERT ON document_yrs_versions
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_shares_in_e2ee
  BEFORE INSERT ON document_shares
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_invitations_in_e2ee
  BEFORE INSERT ON workspace_invitations
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

CREATE TRIGGER trg_no_plaintext_board_in_e2ee
  BEFORE INSERT OR UPDATE ON workspace_boards
  FOR EACH ROW EXECUTE FUNCTION reject_plaintext_ops_in_e2ee_workspace();

-- Phase 1 单成员硬门禁：加密工作区最多 1 个成员（owner）
CREATE FUNCTION enforce_e2ee_single_member_v1() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
  ws_mode text;
  member_cnt integer;
BEGIN
  SELECT encryption_mode INTO ws_mode FROM workspaces WHERE id = NEW.workspace_id;
  IF ws_mode = 'e2ee_v1' THEN
    SELECT count(*) INTO member_cnt FROM workspace_members WHERE workspace_id = NEW.workspace_id;
    IF member_cnt >= 1 THEN
      RAISE EXCEPTION 'e2ee_v1 workspace supports single owner only in Phase 1'
        USING ERRCODE = 'check_violation';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;

CREATE TRIGGER trg_e2ee_single_member_v1
  BEFORE INSERT ON workspace_members
  FOR EACH ROW EXECUTE FUNCTION enforce_e2ee_single_member_v1();
```

---

## 4. WebSocket 密文帧协议设计

### 4.1 连接升级与版本协商

- **复用现有路由**：`GET /ws/workspaces/{workspace_id}/documents/{document_id}?v=1&e2ee=1`
- **旧客户端拦截**：若目标工作区为 `e2ee_v1` 而客户端未声明 `e2ee=1`，服务端在升级前返回 HTTP `426 Upgrade Required` 与 JSON 错误码 `E2EE_CLIENT_REQUIRED`，避免旧客户端连入后误发明文帧。
- **单帧上限**：继续遵循 `MAX_INCOMING_MESSAGE = 4 MiB`（`ws.rs:79`）；若单次压实快照超过 3 MiB（base64 后接近上限），走专用 REST 端点 `POST /api/workspaces/{ws}/documents/{doc}/e2ee/compact`（支持二进制 body，复用独立上限控制）。
- **Presence 帧**：加密工作区仍允许 `presence.update`（一期单人多设备只传设备别名或关闭光标广播，绝不带正文内容）。

### 4.2 帧定义（全部使用 `e2ee.*` 命名空间，与明文 `sync.*` 严格隔离）

#### 1. 服务端首帧 `e2ee.hello`（升级后主动下发）
```json
{
  "type": "e2ee.hello",
  "payload": {
    "workspace_id": "uuid",
    "document_id": "uuid",
    "key_epoch": 1,
    "base_rid": 1200,
    "head_rid": 1245,
    "stream_pruned_rid": 1200,
    "snapshot_gen": 7,
    "tail_count": 45,
    "tail_bytes": 184320
  }
}
```

#### 2. 客户端拉取 `e2ee.pull`（首次打开或断线重连）
```json
{
  "type": "e2ee.pull",
  "id": "req-1",
  "payload": {
    "since_rid": 1180
  }
}
```
- **分支 A（增量追平）**：当 `since_rid >= stream_pruned_rid` 时，服务端只返回 `rid > since_rid` 的密文帧列表 `e2ee.batch`（分页上限每批 128 帧 / 2 MiB，含 `has_more` 标志）：
```json
{
  "type": "e2ee.batch",
  "id": "req-1",
  "payload": {
    "updates": [
      {
        "rid": 1201,
        "key_epoch": 1,
        "client_op_id": "uuid",
        "ciphertext": "<base64 MCE1 envelope>"
      }
    ],
    "head_rid": 1245,
    "has_more": false
  }
}
```
- **分支 B（全量快照自举）**：当 `since_rid == 0` 或 `since_rid < stream_pruned_rid` 时，服务端返回 `e2ee.snapshot`（携带当前加密快照）紧跟 `rid > base_rid` 的 `e2ee.batch`：
```json
{
  "type": "e2ee.snapshot",
  "id": "req-1",
  "payload": {
    "key_epoch": 1,
    "base_rid": 1200,
    "snapshot_gen": 7,
    "ciphertext": "<base64 MCE1 envelope or null if brand new doc>"
  }
}
```

#### 3. 客户端推送密文增量 `e2ee.push`
```json
{
  "type": "e2ee.push",
  "id": "push-42",
  "payload": {
    "key_epoch": 1,
    "client_op_id": "uuid-v4",
    "ciphertext": "<base64 MCE1 envelope of yrs update>",
    "added_file_ids": ["file-uuid-1"]
  }
}
```
- **服务端原子事务处理**：
  1. 校验权限与 `key_epoch == workspace.e2ee_key_epoch`、校验魔数 `"MCE1"` 与最小长度 `>= 49B`（**不解密**）；
  2. 校验 `added_file_ids` 均属于本 `workspace_id`；
  3. `INSERT INTO e2ee_document_updates (...) ON CONFLICT (document_id, client_op_id) DO NOTHING RETURNING rid`（断网重发天然幂等，若冲突查回既有 `rid`）；
  4. 追加写入 `e2ee_document_file_refs` 并更新 `e2ee_document_ref_watermarks.declared_up_to_rid = GREATEST(..., rid)`——仅当此前没有未申报的密文帧，否则水位不动（见 §6）；
  5. 向发件人回 `e2ee.ack`，向房间内其他连接广播 `e2ee.update`（包含新分配的 `rid` 与原始 `client_op_id`，便于接收方用同一 AAD 验证解密）。

```json
// 回给发件人
{
  "type": "e2ee.ack",
  "id": "push-42",
  "payload": {
    "rid": 1246,
    "client_op_id": "uuid-v4",
    "tail_count": 46,
    "tail_bytes": 188416
  }
}

// 广播给房间内其他在线设备
{
  "type": "e2ee.update",
  "payload": {
    "rid": 1246,
    "key_epoch": 1,
    "client_op_id": "uuid-v4",
    "ciphertext": "<base64 MCE1 envelope>"
  }
}
```

#### 4. 客户端发起压实 `e2ee.compact`（小快照走 WS，大快照走同语义 REST）
```json
{
  "type": "e2ee.compact",
  "id": "cmp-9",
  "payload": {
    "key_epoch": 1,
    "expected_snapshot_gen": 7,
    "compacted_up_to_rid": 1246,
    "ciphertext": "<base64 MCE1 envelope of full MicaDoc state>",
    "referenced_file_ids": ["file-uuid-1", "file-uuid-2"]
  }
}
```
- 成功返回 `e2ee.compact_ack { snapshot_gen: 8, base_rid: 1246, pruned_rows: 46 }`；
- 若并发冲突（`expected_snapshot_gen` 过期或 `compacted_up_to_rid > max_rid`），返回 `e2ee.compact_conflict { current_snapshot_gen: 8, current_base_rid: 1246 }`，客户端直接放弃本次压实，不报错不阻塞编辑。

---

## 5. 客户端压实状态机与并发安全证明

### 5.1 为什么压实不会丢数据？

在普通工作区，服务端用 `yrs::merge_updates_v1` 实时折叠；在 E2EE 工作区，服务端看不懂 `yrs`，因此采用**单调 `rid` 水位 + 乐观 CAS 压实**：

- **核心不变量**：
  1. 压实快照必须代表 **精确包含 `rid <= compacted_up_to_rid` 全部更新** 的 `MicaDoc` 状态；
  2. 服务端执行 `DELETE FROM e2ee_document_updates WHERE document_id = $1 AND rid <= $2`，**绝不删除 `rid > compacted_up_to_rid` 的并发增量**；
  3. 同一事务中通过 `WHERE document_id = $1 AND snapshot_gen = $expected_gen` 做原子 CAS，防止旧状态快照覆盖新快照；
  4. 同步更新 `stream_pruned_rid = GREATEST(stream_pruned_rid, compacted_up_to_rid)`，确保任何落后于 `stream_pruned_rid` 的离线设备下次重连时必然拉取新快照 + 尾部增量，绝不会缺帧。

### 5.2 状态机（`crates/mica-sync` 新增 `E2eeCompactionController`）

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Scheduled: "tail_count >= 128 或 tail_bytes >= 1 MiB\n且 本地 outbox 为空 且 synced_rid == head_rid"
    Scheduled --> Idle: "收到新本地编辑 或 收到他人 compact_ack\n(取消抖动定时器)"
    Scheduled --> Building: "随机抖动退避到期 (1.5s ~ 6.0s)"
    Building --> InFlight: "加密完整 MicaDoc 快照 + 扫描全部 file_ids\n发送 e2ee.compact"
    Building --> Idle: "期间产生未同步编辑 (放弃并重置)"
    InFlight --> Idle: "收到 e2ee.compact_ack\n更新本地 base_rid & snapshot_gen"
    InFlight --> Cooldown: "收到 e2ee.compact_conflict 或网络超时\n(放弃本次压实，拉取最新快照)"
    Cooldown --> Idle: "退避 30s 结束"
```

### 5.3 并发场景推演：设备 A 压实的同时设备 B 正在输入

```mermaid
sequenceDiagram
    participant A as 设备 A (发起压实)
    participant S as API Server + Postgres
    participant B as 设备 B (并发离线/在线写入)

    Note over S: 当前 base_rid=100, tail=[101..230], gen=3
    A->>A: 已解密并合并 rid 1..230，构造加密快照 Snap(1..230)
    B->>S: e2ee.push (新编辑)
    S->>S: 分配 rid=231，写入 e2ee_document_updates(rid=231)
    S-->>B: e2ee.ack (rid=231)
    A->>S: e2ee.compact { expected_gen=3, compacted_up_to_rid=230, Snap(1..230) }
    S->>S: BEGIN TX: 校验 gen==3 通过；更新快照 base_rid=230, gen=4；仅 DELETE rid <= 230；rid=231 完好保留！COMMIT
    S-->>A: e2ee.compact_ack { gen=4, base_rid=230 }
    S-->>A: e2ee.update (rid=231)
    A->>A: 解密并应用 rid=231 -> A 拥有完整状态 (1..231)
    Note over S: 新设备 C 稍后接入：拉取 Snap(1..230) + batch[rid=231] -> 数学收敛至完全一致状态！
```

### 5.4 损坏帧 / 解密失败自愈红线

- 若客户端对某条 `e2ee.update` 解密失败（AEAD Tag 校验不通过或 AAD 不匹配）：
  - **绝对禁止**静默跳过继续压实（否则压实快照会永久抹掉该帧数据！）；
  - 立即停止压实并标记文档为 `DecryptionError`，提示用户「校验密钥或重新同步」，同时在本地保留未确认编辑不丢字。

---

## 6. Blob GC 改造方案（对接 `crates/api-server/src/blob_gc.rs`）

### 6.1 风险根源

现有 [blob_gc.rs](../../crates/api-server/src/blob_gc.rs) 的 `referenced_file_ids(db, workspace_id)` 通过读取 `document_yrs_base.file_ids`（或解码 `document_yrs_base.state` 与 `document_yrs_versions.state`）得到存活文件集合。对于 `e2ee_v1` 工作区：
- `document_yrs_base` 为空；
- 服务端无法解密 `e2ee_document_snapshots.ciphertext` 与 `e2ee_document_versions.ciphertext`。
若不改造，GC 会将所有加密图片判定为 `unreferenced`，30 天宽限期后物理删除！

### 6.2 改造方案：双通道显式声明 + Fail-Closed 熔断

在 `referenced_file_ids(db, workspace_id)` 入口首先查询 `workspaces.encryption_mode`：
- 若为 `'none'`：**走 100% 既有逻辑，零改动**；
- 若为 `'e2ee_v1'`：走新增分支 `referenced_file_ids_e2ee(db, workspace_id)`：

1. **写侧规则（保证永不低估存活集）**：
   - **增量推送（`e2ee.push`）**：客户端把应用本次变更后整页引用的 `file_id` 放入 `added_file_ids`；后台写入（`POST .../e2ee/updates`：分屏、属性、导入）同样携带该字段，旧客户端缺省则视为未申报。服务端只执行**并集追加**（`INSERT INTO e2ee_document_file_refs ... ON CONFLICT DO NOTHING`）并推进 `e2ee_document_ref_watermarks.declared_up_to_rid`；**水位不得越过未申报的帧**，否则其图片会被误判为无人引用。存在这种缺口时，服务端在拉取的最后一批带上 `refs_incomplete: true`，客户端随即安排一次压实，把整页引用补报齐。（删除图片时不在增量帧删引用，保守保留直到压实对账！）
   - **压实对账（`e2ee.compact`）**：客户端扫描完整 `MicaDoc` 全部块，上报当前精确存活列表 `referenced_file_ids`。服务端在同一事务内：
     - 删除 `e2ee_document_file_refs` 中 `document_id = $1 AND declared_at_rid <= $compacted_up_to_rid AND file_id <> ALL($referenced)` 的已移除引用（**保留并发期间 `declared_at_rid > compacted_up_to_rid` 新追加的图片引用！**）；
     - 插入所有 `referenced_file_ids`；
     - 更新 `full_reconciled_rid = compacted_up_to_rid`。
   - **命名版本（`e2ee_document_versions`）**：创建加密命名检查点时，客户端一并上报该版本引用的 `referenced_file_ids uuid[]`，服务端校验归属当前工作区后持久化。
   - **回收站宽限**：与明文路径一致，查询 `views` 时**包含 `is_deleted = true`**（仍在回收站的加密页，其图片永远不会被回收；只有彻底清空回收站 `DELETE FROM views` 级联删除文档后，图片才进入 30 天 `unreferenced_since` 宽限期）。

2. **GC 读侧逻辑与 Fail-Closed 熔断（`referenced_file_ids_e2ee`）**：
   ```text
   1. 查出本工作区所有 object_type = 'document' 的 live + trashed 文档集合 D。
   2. 完整性校验（任何一条不满足立即返回 None，跳过整个工作区）：
      a) 检查每个 d ∈ D：若 d 在 e2ee_document_updates 中存在 rid > COALESCE(w.declared_up_to_rid, 0)
         说明存在未申报文件引用的密文帧 -> 返回 None 熔断！
      b) 检查每个 d ∈ D：若 d 有快照但无 watermark 记录 -> 返回 None 熔断！
   3. 存活集合 =
        UNION(e2ee_document_file_refs.file_id WHERE document_id ∈ D)
      ∪ UNION(unnest(e2ee_document_versions.referenced_file_ids) WHERE document_id ∈ D AND is_named = true)
   4. 返回 Some(存活集合)，交回既有 sweep_workspace 30 天宽限期逻辑。
   ```

3. **加密附件上传与渲染链路**：
   - 上传：客户端生成 32B 随机 `File DEK`，按 64 KiB 分块用 `XChaCha20-Poly1305` 加密（AAD 绑定 `ws_id || file_id || chunk_idx || is_final`），通过既有预签名上传流程写入 S3，`files.is_encrypted = true`、`files.mime_type = 'application/octet-stream'`、`files.chunk_size = 65536`。
   - 块存储：文档图片块 JSON 记录：
     ```json
     {
       "file_id": "uuid",
       "e2ee_file": {
         "ver": 1,
         "dek": "<base64 32B>",
         "chunk_size": 65536,
         "mime": "image/png",
         "name": "screenshot.png",
         "plain_size": 245120
       }
     }
     ```
     整个块随 `MicaDoc` 被 `K_doc` 加密，服务端永远看不到 `dek`、原始文件名和真实 MIME。
   - 渲染/下载：L3 `ImageContext` 拉取加密 Blob 后在内存分块解密（校验 `is_final` 防截断），桌面端落入仅当前用户可读的本地缓存或直接以内存字节渲染，复制/下载/灯箱操作自动复用解密后明文字节。

---

## 7. 本地存储与检索架构（L2 `mica-client`）

- **桌面端本地 SQLite Vault**：
  - 本地离线缓存中，加密工作区的 `local_view` 名称、`doc_snapshot` 与 `doc_update` 保持与云端一致的**密文镜像**（防本机未授权进程直接打开 `store.db` 扫出明文），仅在用户解锁该工作区（从系统钥匙串读出 `WMK`）后在内存中解密供编辑器、侧栏与内存检索使用。
- **本地全文检索（取代服务端检索）**：
  - 解锁加密工作区后，L2 后台增量同步并解密该工作区所有文档，在内存中构建与现有 `crates/mica-client/src/search.rs` 一致的全文搜索、标题检索与反向链接索引（无需把明文写入 SQLite FTS 表）。
- **离线未解锁态 UX**：
  - 新设备登录云端账号后，加密工作区在工作区切换器中显示🔒锁图标；点击进入时展示「解锁加密工作区」引导页：
    - 方式 A（推荐）：**从已登录设备扫码 / 一键授权**（走 §2.4 混合抗量子配对）；
    - 方式 B：**输入恢复码解锁**（本地 Argon2id 解开 `e2ee_recovery_wrap` 并校验 `e2ee_kcv`）。

---

## 8. 分阶段实施路线与验收清单（Phase 1）

| 里程碑 | 交付内容 | 核心验收门禁 |
| --- | --- | --- |
| **M1：`crates/mica-crypto`** | 密钥派生树、`MCE1` 信封、AAD 编解码、64 KiB 分块文件流加解密、恢复码生成与校验、X25519 + ML-KEM-768 混合配对 | 固定测试向量、跨平台 `wasm32` 编译、篡改 1 bit / 换文档 AAD / 截断末尾块均 100% 拒收 |
| **M2：DB 迁移 `0043` + 服务端通道** | `0043_e2ee_workspaces.sql`（独立表 + 隔离/不可降级触发器）、创建加密工作区 API、WS `e2ee.*` 通道与 CAS 压实端点、一次性配对中继 API | Postgres 真库测试：明文表拒写、分享/邀请/第二成员拒写、降级拒写、并发压实零丢帧、旧客户端返回 `426` |
| **M3：Blob GC 改造 + 加密附件** | `referenced_file_ids_e2ee` + Fail-Closed 熔断、加密附件分块上传/解密渲染与灯箱下载复制 | `blob_gc` 真库回归：新增图片不误删、并发压实期间新传图片不误删、命名版本图片不误删、未声明水位触发整区熔断、彻底删除后正常回收 |
| **M4：L2 客户端同步与检索内核** | `mica-sync` 密文流模式 + `E2eeCompactionController`、`VaultStore` 密文缓存、系统钥匙串 / WebCrypto 托管、加密工作区本地全文搜索与反链 | 双客户端离线编辑 + 并发压实收敛测试、断网重发 `client_op_id` 幂等测试、跨重启恢复测试 |
| **M5：L3 UI 交互与能力文档** | 创建加密工作区向导（强制恢复码确认）、锁态解锁页（扫码/一键允许/恢复码）、明确禁用公开分享/云端 AI/成员邀请并展示锁标提示、同步 `docs/capabilities/` | 无头 E2E 覆盖创建→备份恢复码→编辑→重启解锁→新设备配对→搜索→图片灯箱完整闭环 |

---

## 9. 已拍板产品决策（2026-12-12 确认）

1. **恢复码形态（已确认：方案 A）**：服务端保存经 Argon2id 加密包裹的 `e2ee_recovery_wrap` 与 `e2ee_recovery_kdf`，支持后续在不重加密全部文档的前提下轮换恢复码，且客户端解锁后本地校验 `e2ee_kcv`。
2. **Web 端解锁开关（已拍板）**：`workspaces.e2ee_allow_web_unlock` 默认为 `true`（默认内存会话解锁，严禁明文写入 `localStorage`）；工作区设置中提供「允许在浏览器中解锁」开关，关闭后由服务端与 Web 壳双向硬拒绝浏览器解锁。
3. **本地 SQLite 缓存落盘策略（已确认）**：桌面端本地 `store.db` 对加密工作区仅落密文镜像，解锁后仅在内存中解密使用，防止本机备份或云盘扫出明文。
