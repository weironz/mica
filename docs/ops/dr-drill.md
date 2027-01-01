# 容灾恢复演练 —— 手工走一遍（工作表）

> **时效状态（2026-11-28 更新）**：
> - **2026-08-29**：在旧版 `rustic + rclone` 链路上全程手工走通整机重建，测得首个真实 RTO **≈ 10 分钟**，并现场发现并修掉了 4 个阻塞问题（见文末复盘）。
> - **2026-11-21**：生产备份已收口到 **Databasus (`v3.70.1`) + Zerobyte (`v0.44.2`) + 瘦身版 `mica-backup` (`v0.15.6`)**（详见 [`backup.md`](backup.md)）。
> - 本文档已按 **Databasus + Zerobyte** 现行恢复链路重写：**步骤 0–3、5、8** 沿用原基础设施/部署/核验链路，仍标 **`[已验证 2026-08-29]`**；涉及新备份与还原链路的 **步骤 4、6、7** 已诚实标为 **`[待复演 — 2026-11-28 按 Databasus + Zerobyte 重写]`**。
>
> **下次演练前请记住**：演练的价值不是“确认能用”，而是提前撞出在真实灾难时才会暴露的前提失效。

---

## 演练前：三条纪律

1. **用测试子域，不要用 `mica.cloudcele.com`。** Let's Encrypt 对同一组域名每周只发 5 张重复证书，反复演练会撞上限 —— 届时机器起来了却**没有 TLS**。演练用 `mica-dr.cloudcele.com` + `mica-s3.dr.cloudcele.com`，**由 tofu 建**（`dr/aliyun/dns.tf`），`destroy` 时一起收走。
2. **只读生产备份仓库，严禁触碰或写入。** 不 SSH 改生产配置、不改生产 DNS、**绝不在演练机启用 Databasus 定时备份或 Zerobyte 保留清理（`forget --prune`）或 `./dc --profile backup up -d backup`**。
3. **每步记真实耗时与卡点。** 用 `date` 或计时器记下来，填回下文各步骤「实测 / 耗时」栏。

---

## 演练前：准备最小凭据集（缺一样就会卡在半路）

> 通用前置条件检查见 [`dr-plan.md` §9](dr-plan.md)。以下是本次恢复演练必须异机持有的最小密钥与资源清单：

| 需要 | 来源与核对位置 | 缺了会怎样 |
| --- | --- | --- |
| **Databasus 解密密钥 `secret.key`** | 密码库（生产原路径 `/data/backup-services/databasus-data/secret.key`、宿主机副本 `/root/.databasus-recovery/secret.key`） | 无法解密 `mica-backup/mica_pg/` 中的 PostgreSQL 备份 |
| **Zerobyte / restic 口令 `restic.pass`** | 密码库（宿主机副本 `/root/.zerobyte-recovery/restic.pass`；同时打开 `mica_s3/` 与 `mica-md/`） | 仓库完整但永远打不开 |
| **OSS 只读凭据（AccessKey ID / Secret）** | 密码库 / GitHub Secrets（对应 OSS 桶内 `mica-backup/mica_pg/`、`mica-backup/mica_s3/`、`mica-backup/mica-md/`） | 连不上阿里云 OSS，取不回任何备份 |
| **实例凭据 `.env.secrets`** | **真恢复**：从密码库取回生产 `/data/mica/.env.secrets`；<br>**纯数据演练**：可仅在当场用 `openssl rand -hex 32` 临时生成隔离凭据，避免演练机留存生产 JWT / 邮件 / PAT 密钥 | 未在起栈前就位会导致 `postgres` `initdb` 口令不匹配 |
| **阿里云可用额度 ≥ 100 元** | `aliyun bssopenapi QueryAccountBalance --region cn-shenzhen` | 按量付费 ECS 创建失败（`NotEnoughBalance`，2026-08-29 实测拦截过一次） |
| **DR SSH 私钥 + 测试域名解析权** | 密码库（SSH 私钥）与阿里云 DNS | 机起得来进不去，或签不出 TLS 证书 |

参考非机密配置（渲染进 `/data/mica/.env`；与 [`ansible/host_vars/mica-prod.yml`](../../ansible/host_vars/mica-prod.yml) 一致）：

```env
MICA_REGISTRY=registry.cn-shenzhen.aliyuncs.com/willspace
DOMAIN=<测试域名>
S3_DOMAIN=s3.<测试域名>
S3_BUCKET=mica
S3_REGION=us-east-1
MICA_EXPORT_HOST_DIR=/data/mica/export
TZ=Asia/Shanghai
BACKUP_HOUR=3
BACKUP_ON_START=0
MICA_VERSION=v0.15.6
```

> 说明：`RUSTFS_S3_ACCESS_KEY_ID` / `RUSTFS_S3_SECRET_ACCESS_KEY`、`MICA_BACKUP_PASSWORD` 与 `MICA_BACKUP_PGURL` 已于 2026-11-21 随 `rustic/rclone` 从 `deploy/docker/docker-compose.yml` 彻底下线，新装机不再填写。

---

## 步骤

### 0. `[已验证 2026-08-29]` 开一台按量付费 ECS

已声明在 [`dr/aliyun/`](../../dr/aliyun/README.md)：

```powershell
# 本机先开 pwsh（PowerShell 7）；setx 只对新开终端生效
setx ALICLOUD_ACCESS_KEY "..." ; setx ALICLOUD_SECRET_KEY "..."
```

```bash
cd dr/aliyun && tofu init && tofu plan
tofu apply && tofu output
```

| 项 | 选什么 | 为什么 | 2026-08-29 实测 |
| --- | --- | --- | --- |
| **地域** | **深圳（`cn-shenzhen`）** | 必须与 OSS 备份同地域（可使用低成本高带宽内网 `https://s3.oss-cn-shenzhen-internal.aliyuncs.com`） | `cn-shenzhen-b` |
| 付费方式 | 按量付费 | 演练完即销毁 | 按量付费 |
| 规格 | 2 vCPU / 4 GiB | 匹配生产 2 核 | `ecs.c5.large` |
| 镜像 | Ubuntu 26.04 LTS x64 | 按 `image_name_regex` 匹配 | `ubuntu_26_04_x64_20G` |
| 系统盘 | 40 GiB ESSD | 足够容纳 Docker 镜像 (~4G) + 恢复卷 (~1.5G) + 临时 `.dump`/还原文件 | 40G ESSD |
| 公网与带宽 | 公网 IPv4 + 峰值 ≥ 5 Mbps（按流量） | ACME 验证与浏览器核验可达 | 5 Mbps 按流量 |
| 安全组 | 放行 22 / 80 / 443 入方向（演练时把 `ssh_cidr` 收窄到当前出口 IP） | ACME TLS-ALPN-01 需 443；SSH 需 22 | 已放行 |
| 密钥对 | 创建时即选中注入 | 事后无法补 | 免密登录成功 |

连通性核验（sshd 启动比实例就绪慢 ~20s，前两次若 `Connection closed` 等一会重试即可）：

```bash
ssh root@<公网IP> 'cat /etc/os-release | head -2; nproc; free -h | head -2; df -h /'
```

> 💰 **演练结束当天必须 `tofu destroy`**：否则会留下持续计费的按量实例或残留记录。

---

### 1. `[已验证 2026-08-29]` DNS 先行（必须在起 Traefik 之前）

```bash
# Linux/macOS
dig +short mica-dr.cloudcele.com
dig +short mica-s3.dr.cloudcele.com
```

```powershell
# Windows 绕开本地缓存直接查权威侧
Resolve-DnsName mica-dr.cloudcele.com -Server 223.5.5.5
Resolve-DnsName mica-s3.dr.cloudcele.com -Server 223.5.5.5
```

**判据**：两条 A 记录均已解析到新机公网 IP 再继续。

> ⚠️ **真实恢复切回主域名时**：不要把 `mica.cloudcele.com` 交给测试目录的 `dns.tf`，避免 `destroy` 误删生产解析；另阿里云免费版 DNS 最小 TTL 600s，切换回源需计入 10 分钟传播尾巴。

---

### 2-3. `[已验证 2026-08-29]` 安装 Docker 底座与 Traefik

Windows 控制端通过 [scripts/ansible-in-docker.sh](../../scripts/ansible-in-docker.sh) 执行，不绕路：

```bash
DR_HOST=$(cd dr/aliyun && tofu output -raw public_ip) \
  sh scripts/ansible-in-docker.sh ansible/provision.yml -e target=mica-dr
```

**判据**：`PLAY RECAP` `failed=0`；`traefik` 容器 `healthy`；`curl -I https://traefik.<测试域名>/` 返回 `401`（证明 TLS 证书已签出且 basic auth 生效）。

> 2026-08-29 已固化进 `provision.yml` 的三条坑：走阿里云 docker-ce 镜像、配置 pull-through 镜像代理（避免 `registry-1.docker.io` 超时）、Traefik `.env` htpasswd `$` 转义为 `$$`。

---

### 4. `[待复演 — 2026-11-28]` 准备 `.env.secrets` —— 必须在首次起栈前

> 🔴 **顺序硬约束**：`POSTGRES_PASSWORD` 与 `S3_ACCESS_KEY_ID` / `S3_SECRET_ACCESS_KEY` 在容器首次初始化卷时生效；先起栈再补凭据会导致库密码不匹配。
> 原 `mica-cli backup restore-config` 已随 2026-11-21 容器瘦身一并下线，`.env.secrets` 现在直接从异机密码库取回（真恢复）或当场随机生成隔离密钥（纯数据演练）。

- **情况 A：真灾难恢复（还原原实例全部会话/JWT/邮件/PAT/对象凭据）**
  将密码库保存的生产 `.env.secrets` 传到新节点并设 `0600`：
  ```bash
  mkdir -p /data/mica
  install -m 600 /tmp/restored-env.secrets /data/mica/.env.secrets
  rm -f /tmp/restored-env.secrets
  ```
- **情况 B：纯数据演练（推荐 —— 演练机无需暴露生产 JWT 与邮件 AK）**
  在演练机当场生成一组临时 `.env.secrets`（第 7 步会把 OSS 还原出来的 RustFS 对象按这组新 `S3_*` key 写入演练机 RustFS，应用层无需原 key）：
  ```bash
  ssh root@<公网IP> 'mkdir -p /data/mica && cat > /data/mica/.env.secrets <<EOF
  JWT_SECRET=$(openssl rand -hex 32)
  POSTGRES_PASSWORD=$(openssl rand -hex 24)
  S3_ACCESS_KEY_ID=mica
  S3_SECRET_ACCESS_KEY=$(openssl rand -hex 24)
  EOF
  chmod 600 /data/mica/.env.secrets'
  ```

**判据**：`/data/mica/.env.secrets` 已就位、权限 `0600`、至少含 `JWT_SECRET`、`POSTGRES_PASSWORD`、`S3_ACCESS_KEY_ID`、`S3_SECRET_ACCESS_KEY`。

---

### 5. `[已验证 2026-08-29]` 拉起 Mica 基础栈（复用 `ansible/deploy.yml`）

```bash
RELEASE=0.15.6   # 改为当时生产正在跑的 tag（不低于被恢复数据库对应 schema 版本）
git show "v$RELEASE:deploy/docker/docker-compose.yml" > /tmp/compose.yml   # 0.15.27 及更早：deploy/docker-compose.yml
DR_HOST=$(cd dr/aliyun && tofu output -raw public_ip) \
  sh scripts/ansible-in-docker.sh ansible/deploy.yml \
  -e target=mica-dr -e version="$RELEASE" -e compose_src=/tmp/compose.yml
```

**判据**：`./dc ps` 显示 `postgres`、`rustfs`、`api`、`web` 均 `Up`；`https://<测试域名>/api/health` 返回预期版本号。

---

### 6. `[待复演 — 2026-11-28]` 恢复 PostgreSQL（Databasus → `mica-backup/mica_pg/`）

> **生产现状核实（2026-11-28）**：
> - Databasus `v3.70.1` 每日 `20:30 UTC`（北京时间 `04:30`）以 PostgreSQL 18 custom format（`pg_dump -Fc --compress=zstd:5`）将 `mica` 全库流式加密备份到 OSS `mica-backup/mica_pg/`（近 7 天大小约 `123~124 MB`）。
> - 因为使用了 `-Fc` 自定义格式，**解密落地后的文件必须用 `pg_restore` 恢复，不能直接用 `psql <`**。

> 🔴 **顺序与只读纪律**：
> 1. 先 `./dc stop api web` 并重建空 `mica` 库，避免 `api` 启动时 `sqlx::migrate!` 提前建出 schema 造成 `ERROR: type "object_type" already exists`；
> 2. **绝不要**在演练机创建定时备份策略或启动 `mica-backup` 容器，避免污染 OSS 生产备份仓库。

#### 路径 A：通过临时 Databasus 容器直接还原（标准路径）

1. 在演练机准备只读临时 Databasus 目录并写入异机备份的 `secret.key`：
   ```bash
   mkdir -p /data/dr-databasus/databasus-data
   install -m 600 /tmp/secret.key /data/dr-databasus/databasus-data/secret.key
   docker run -d --name dr-databasus --network mica_default \
     -p 127.0.0.1:4005:4005 \
     -e IS_DISABLE_ANONYMOUS_TELEMETRY=true -e TZ=Etc/UTC \
     -v /data/dr-databasus/databasus-data:/databasus-data \
     databasus/databasus:v3.70.1
   ```
2. 通过 SSH 端口转发（`ssh -L 4005:127.0.0.1:4005 root@<公网IP>`）打开 `http://127.0.0.1:4005`：
   - 配置只读 **OSS Storage**（指向 `mica-backup/mica_pg/`），仅作拉取与浏览历史备份，不创建新备份 Schedule；
   - **恢复方式二选一**：
     - 直接从 Databasus 界面下载目标时间点已解密的 `.dump` 文件到演练机 `/data/restore/mica.dump`，再按下方 **路径 B** 重置空库并 `pg_restore`；
     - 或先停 `api`/`web` 并重建空库（下步命令），再在 Databasus 界面执行 Restore 到 `mica-postgres-1:5432`（库名 `mica`）。
3. 恢复完立即移除临时 Databasus 容器：
   ```bash
   docker rm -f dr-databasus
   ```

#### 路径 B：校验并灌入 `.dump`（或应急本地 `pre-*.sql.gz`）

先停掉写入并清空 `mica` 库：

```bash
cd /data/mica
./dc stop api web
docker exec mica-postgres-1 psql -U mica -d postgres \
  -c 'DROP DATABASE IF EXISTS mica WITH (FORCE);' \
  -c 'CREATE DATABASE mica OWNER mica;'
```

- **若从 Databasus 拿到 `-Fc` `.dump` 文件**：先核对清单目录非空，再灌库：
  ```bash
  D=/data/restore/mica.dump
  docker exec -i mica-postgres-1 pg_restore --list < "$D" | grep -E 'TABLE DATA public (views|document_yrs_base|users)'
  docker exec -i mica-postgres-1 pg_restore -U mica -d mica \
    --no-owner --no-privileges --exit-on-error < "$D"
  ```
- **若使用的是 `pre-<version>-<ts>.sql.gz` 明文 gzip dump**（如节点原地回滚）：先验完整性再灌库：
  ```bash
  D=/data/mica/pre-<version>-<ts>.sql.gz
  gzip -t "$D"
  zcat "$D" | grep -c '^COPY public\.'      # >= 21
  zcat "$D" | grep -c 'PostgreSQL database dump complete'   # == 1
  zcat "$D" | docker exec -i mica-postgres-1 psql -U mica -d mica -v ON_ERROR_STOP=1 -q
  ```

启动应用并确认健康：

```bash
./dc start api web
curl -fsS "https://<测试域名>/api/ready"
```

**判据**：`pg_restore` / `psql` 退出码为 `0`（0 ERROR），`api` 启动后 `/api/ready` 返回 `200` 且未重跑破坏性迁移。

---

### 7. `[待复演 — 2026-11-28]` 恢复 RustFS 对象字节（Zerobyte / restic → `mica-backup/mica_s3`）

> **生产现状核实（2026-11-28）**：
> - Zerobyte `v0.44.2` 每日 `03:40`（`TZ=Asia/Bangkok`，即北京时间 `04:40`）将 RustFS 卷全量通过 `restic` 增量备份到 `rclone:aliyun-backups:mica-backup/mica_s3`。
> - 生产中 `aliyun-backups` remote 配置为 `type = s3`、`provider = Alibaba`、`endpoint = https://s3.oss-cn-shenzhen-internal.aliyuncs.com`（同地域深圳 ECS 直连免公网流量费；异地域临时恢复改用 `https://oss-cn-shenzhen.aliyuncs.com`）。
> - 演练恢复**直接复用 `ghcr.io/nicotsx/zerobyte:v0.44.2` 镜像里自带的 `restic` 和 `rclone` 一次性运行**，避免拉起 Zerobyte 常驻调度进程触发生产仓库写锁或 `forget`。

1. 先把 `restic.pass` 与只读 `rclone.conf` 放到 `/data/dr-zerobyte/`（权限 `0600`）：
   ```bash
   mkdir -p /data/dr-zerobyte /data/restore/s3
   # 将 restic.pass 放入 /data/dr-zerobyte/restic.pass (0600)
   # 写只读 [aliyun-backups] remote 到 /data/dr-zerobyte/rclone.conf (0600):
   cat > /data/dr-zerobyte/rclone.conf <<'EOF'
   [aliyun-backups]
   type = s3
   provider = Alibaba
   endpoint = https://s3.oss-cn-shenzhen-internal.aliyuncs.com
   access_key_id = <OSS_READONLY_AK>
   secret_access_key = <OSS_READONLY_SK>
   EOF
   chmod 600 /data/dr-zerobyte/restic.pass /data/dr-zerobyte/rclone.conf
   ```

2. 查看可用快照（**不要只用 `tail`**，看清完整列表）并只读还原到 `/data/restore/s3`：
   ```bash
   ZB_IMG=ghcr.io/nicotsx/zerobyte:v0.44.2
   docker run --rm --entrypoint sh \
     -v /data/dr-zerobyte/restic.pass:/pass:ro \
     -v /data/dr-zerobyte/rclone.conf:/root/.config/rclone/rclone.conf:ro \
     -v /data/restore/s3:/restore \
     "$ZB_IMG" -c '
       restic -r rclone:aliyun-backups:mica-backup/mica_s3 -p /pass snapshots
       restic -r rclone:aliyun-backups:mica-backup/mica_s3 -p /pass restore latest --target /restore
     '
   ```

3. 确认还原目录下 RustFS 桶目录层数（Zerobyte 源路径为 `/var/lib/zerobyte/volumes/onH-LrXX/_data`，先 `find /data/restore/s3 -maxdepth 5 -type d` 找到包含 `mica/` 的根目录 `<RESTORED_DATA_DIR>`），再通过 `--network mica_default` 写入新机的 `rustfs` 桶 `mica`：
   ```bash
   S3_SRC=/data/restore/s3/<查出的实际_data路径>/mica
   S3_AK=$(grep -m1 '^S3_ACCESS_KEY_ID=' /data/mica/.env.secrets | cut -d= -f2-)
   S3_SK=$(grep -m1 '^S3_SECRET_ACCESS_KEY=' /data/mica/.env.secrets | cut -d= -f2-)

   docker run --rm --network mica_default --entrypoint rclone \
     -v "$S3_SRC":/s3-src:ro \
     -e RCLONE_CONFIG_RUSTFS_TYPE=s3 \
     -e RCLONE_CONFIG_RUSTFS_PROVIDER=Minio \
     -e RCLONE_CONFIG_RUSTFS_ENDPOINT=http://rustfs:9000 \
     -e RCLONE_CONFIG_RUSTFS_FORCE_PATH_STYLE=true \
     -e RCLONE_CONFIG_RUSTFS_ACCESS_KEY_ID="$S3_AK" \
     -e RCLONE_CONFIG_RUSTFS_SECRET_ACCESS_KEY="$S3_SK" \
     "$ZB_IMG" sh -c '
       rclone mkdir rustfs:mica || true
       rclone copy /s3-src rustfs:mica --transfers 8 --stats 30s
       echo "=== SOURCE SIZE ===" && rclone size /s3-src
       echo "=== TARGET RUSTFS SIZE ===" && rclone size rustfs:mica
     '
   ```

   **判据**：`rclone size /s3-src` 与 `rclone size rustfs:mica` 两端的**对象总数与总字节数完全相等**（若 `mica` 桶目录是扁平存放，确保上传目标正是 `rustfs:mica` 桶内对象键）。

4. **（可选）抽检脱离 Mica 可读的 Markdown 镜像兜底仓库 `mica-backup/mica-md`**：
   ```bash
   mkdir -p /data/restore/md
   docker run --rm --entrypoint sh \
     -v /data/dr-zerobyte/restic.pass:/pass:ro \
     -v /data/dr-zerobyte/rclone.conf:/root/.config/rclone/rclone.conf:ro \
     -v /data/restore/md:/restore \
     "$ZB_IMG" -c '
       restic -r rclone:aliyun-backups:mica-backup/mica-md -p /pass snapshots
       restic -r rclone:aliyun-backups:mica-backup/mica-md -p /pass restore latest --target /restore
     '
   ls -la /data/restore/md/data/mica-export/manifest.json
   ```

---

### 8. `[已验证 2026-08-29]` 核验（版本号证明不了数据回来了）

**先程序化比库，再开浏览器实际点开验证**：

```bash
Q="select 'users='||(select count(*) from users)||' workspaces='||(select count(*) from workspaces)||' members='||(select count(*) from workspace_members)||' views='||(select count(*) from views)||' docs='||(select count(*) from document_yrs_base)||' nonempty='||(select count(*) from document_yrs_base where length(state)>0 and content_text<>'')||' comments='||(select count(*) from comments);"
# 分别在只读对比生产（一次命令）和演练机上运行并逐项比对
docker exec mica-postgres-1 psql -U mica -d mica -tAc "$Q"
```

浏览器验收（访问 `https://<测试域名>/`）：

- [ ] 能用生产账号密码登录（`users` 表回来，且 `JWT_SECRET` 若为演练随机值只是要求重登，不影响登录验证）
- [ ] 当前登录用户的侧栏工作区数量与生产一致（以按用户统计的 `workspace_members` 为准，而非全表 `workspaces` 行数）
- [ ] 打开一篇**带图片**的页面，图片正常渲染显示（证明第 7 步 RustFS 对象字节恢复正确）
- [ ] 搜索关键词返回预期页面，且历史版本/评论记录完好

---

## 演练收尾与清理

```bash
# 1. 销毁临时还原与恢复密钥暂存目录（尤其含生产 dump 与密钥的文件）
rm -rf /data/restore /data/dr-zerobyte /data/dr-databasus

# 2. 当天销毁演练机与测试 DNS 记录（避免留存生产数据副本与持续计费）
cd dr/aliyun && tofu destroy
```

> 🔴 **真恢复（非演练）后必做**：重新确认生产 `.env.secrets`、Databasus `secret.key`、Zerobyte `restic.pass` 与定时任务恢复调度（并对照 `backup.md` 确认次日 `03:00`～`05:00` 备份与 `HEALTHCHECK_URL` 心跳绿灯）。

---

## 已知会卡住的地方（历史实测 + 新链路注意事项）

| 阶段 | 现象 / 坑点 | 正确处置 |
| --- | --- | --- |
| 第 0 步 | `InvalidAccountStatus.NotEnoughBalance` | 阿里云账户可用额度需 ≥ 100 元，充值后重跑 `tofu apply` 即可续建 |
| 第 0 步 | 实例创建刚完毕 SSH 报 `Connection closed` | sshd 比 ECS 状态慢 ~20s，等半分钟重试即可，不必先改安全组 |
| 第 2 步 | `registry-1.docker.io` / `get.docker.com` 不通 | 由 `ansible/provision.yml` 自动配置阿里云镜像与代理，勿跳过手工装 |
| 第 4 步 | 先起栈再放 `.env.secrets` 导致库密码错 | 必须先就位 `.env.secrets` 再运行 `deploy.yml` |
| 第 5→6 | `ERROR: type "object_type" already exists` | `deploy.yml` 会启动 `api` 并跑 `sqlx::migrate!`；灌库前务必 `./dc stop api web` 并重建空 `mica` 库 |
| 第 6 步 | `psql < mica.dump` 报错乱码或语法错 | Databasus 输出 `-Fc --compress=zstd:5` 自定义格式，必须用 **`pg_restore`** |
| 第 6-7 | 🔴 在演练机起 `backup` profile 或挂上生产定时任务 | **严禁**：会写入生产 OSS 仓库并执行 `forget --prune`；统一使用一次性只读命令或临时独立容器 |
| 第 7 步 | `s3.oss-cn-shenzhen-internal.aliyuncs.com` 超时 | 仅同为 `cn-shenzhen` 阿里云内网 ECS 可用；本机或非深圳机请临时改为公网 `https://oss-cn-shenzhen.aliyuncs.com` |
| 第 7 步 | 图片 404 但数据库恢复成功 | 检查 `restic restore` 还原出的深层子目录，确保复制的是桶根下的对象键到 `rustfs:mica` 桶中，并用 `rclone size` 对齐两端对象数与字节数 |
| 全程 | 短时间内频繁短连接 SSH 被限流断连 | 用单次 `ssh ... bash -s` heredoc 批量执行 |
