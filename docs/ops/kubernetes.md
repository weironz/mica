# Kubernetes 部署（Helm）

Chart 在 [`deploy/kubernetes/mica`](../../deploy/kubernetes/mica)，装的是与 compose 相同的发布镜像：API、Web、PostgreSQL 和 RustFS（S3 兼容存储）。需要 Kubernetes 1.25+、Helm 3、一个 Ingress 控制器和一个默认 StorageClass。

## 安装

准备两个域名，都解析到 Ingress：一个给应用，一个给文件存储。浏览器直接向后者上传和下载文件，所以两个都要能从浏览器访问。

```sh
RELEASE=X.Y.Z   # 从 https://github.com/weironz/mica/releases 选一个版本
git clone --depth 1 --branch "v$RELEASE" https://github.com/weironz/mica && cd mica
```

0.15.27 及更早的版本里没有 `deploy/kubernetes`：改用 `main` 分支的 Chart，`image.tag` 仍填所选版本。

写一个 `values.yaml`：

```yaml
image:
  tag: vX.Y.Z   # 与上面的 $RELEASE 相同
app:
  url: https://mica.example.com
objectStorage:
  publicUrl: https://s3.mica.example.com
ingress:
  className: nginx
  tlsSecretName: mica-tls            # 证书须覆盖上面两个域名
  annotations:
    cert-manager.io/cluster-issuer: letsencrypt
    nginx.ingress.kubernetes.io/proxy-body-size: 1g
```

```sh
helm install mica deploy/kubernetes/mica -n mica --create-namespace -f values.yaml
kubectl -n mica rollout status deploy/mica-api
```

数据库迁移在 API 启动时自动执行；数据库还没就绪时 API 会重启一两次，属正常现象。打开 `app.url`，注册的第一个账号可直接使用，之后公开注册默认关闭。

其他环境变量（管理员邮箱、开放注册、发信等）写进 `api.env`，密码类写进 `api.secretEnv`；名称见 [`.env.prod.example`](../../deploy/docker/.env.prod.example)。全部选项见 [`values.yaml`](../../deploy/kubernetes/mica/values.yaml)。

## 密码

不填时，数据库和存储密码在首次安装时随机生成，存进名为 `mica` 的 Secret，升级时沿用。卸载后这个 Secret 和数据卷都会保留，用同一个名字重装即可恢复；确定不要数据时再手动删除它们。

**Argo CD 等只渲染模板的工具每次都会生成新密码**，会导致 API 连不上数据库。这种情况请自建 Secret 并填 `existingSecret`，需要的键写在 `values.yaml` 里。

## 使用外部数据库或 S3

```yaml
postgresql:
  enabled: false
  externalUrl: postgres://user:password@db.example.com:5432/mica
objectStorage:
  publicUrl: https://s3.example.com
  accessKeyId: "…"
  secretAccessKey: "…"
  rustfs:
    enabled: false
```

外部存储须对 `app.url` 放行跨域的 GET 和 PUT。

## 备份与升级

升级会执行不可回退的数据库迁移，先备份：

```sh
kubectl -n mica exec mica-postgresql-0 -- pg_dump -U mica -Fc mica > mica.dump
kubectl -n mica exec -i mica-postgresql-0 -- pg_restore -l < mica.dump | tail -3   # 能列出内容才算有效
```

文件存储（`data-mica-rustfs-0`）用集群的卷快照备份。改好 `image.tag` 后：

```sh
helm upgrade mica deploy/kubernetes/mica -n mica -f values.yaml
```

PostgreSQL 主版本不能直接改镜像，做法见 [upgrade-infra.md](upgrade-infra.md)。

## 多副本

```yaml
api:
  replicas: 2
web:
  replicas: 2
```

API 副本之间通过 PostgreSQL 的 LISTEN/NOTIFY 同步，不需要 Redis，也不需要会话保持：

- **协作**：页面更新由数据库触发器随写入一起通知，其他副本按编号读出后推给自己的连接；在线状态和光标由副本互相转发。通知连接中断后，打开着的页面会自动从数据库补齐。
- **导入**：任务在接收它的副本上运行，进度每 3 秒写库，任何副本都能查进度和取消。副本停止后，由其他副本从断点继续（正常停止 30 秒内，崩溃 60–90 秒）。
- **AI 设置**：在任一副本修改，其他副本随即重新加载。

需要留意：

- 登录限流按副本分别计数，实际上限约为设定值乘以副本数。要精确限制，请在 Ingress 上配置。
- 每个 API 副本各占一份搜索索引内存，以及最多 10 个数据库连接（`DATABASE_MAX_CONNECTIONS`）外加 1 个通知连接；副本多时检查数据库的 `max_connections`。
- 外部数据库前面若有 PgBouncer，不能用 transaction 模式，它不支持 LISTEN。
- 升级为滚动方式，新副本就绪后才停旧的。正在运行的导入由新副本接着做，不必避开。
- 升级期间新旧版本会短暂同时运行，而数据库迁移由第一个新副本执行。发布说明若写明迁移与旧版不兼容，先把 `api.replicas` 降为 0 再升级。

内置的 PostgreSQL 和 RustFS 仍是单副本，它们停机时 Mica 也会停；需要高可用请用外部服务。

## 限制

- RustFS 管理台不开放。
- 命名空间若启用 `restricted` Pod 安全标准会拒绝这些 Pod：API 需要 `IPC_LOCK`，几个镜像以 root 启动。

## 校验

`scripts/check-helm-chart.sh` 检查 lint、两种部署形态和必填项，CI 会运行。首版在 k3s 1.33 上用 v0.15.24 镜像实测过安装、升级、卸载重装、浏览器上传、实时协作连接和备份还原；多副本在同一环境（单节点）用 2 个 API 副本实测过跨副本协作，以及边编辑边滚动升级。
