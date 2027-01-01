# 二进制部署（不用 Docker）

在一台 Linux 服务器上直接运行 Mica：systemd 管理服务端，nginx 提供网页和 HTTPS，PostgreSQL 存数据，RustFS 存图片和附件。其他部署方式见 [`deploy/`](../../deploy/README.md)。

```
浏览器 ── https://mica.example.com ── nginx ─┬─ 网页文件 /opt/mica/web
                                             └─ 127.0.0.1:8080 mica-server ── PostgreSQL
       ── https://s3.mica.example.com ─ nginx ── 127.0.0.1:9000 RustFS
```

## 准备

- 64 位 x86 Linux，带 systemd，glibc 2.35 或更新：Ubuntu 22.04、Debian 12 及以后的版本。
- 两个域名都解析到这台服务器：一个给应用，一个给文件存储。浏览器直接向后者上传和下载文件。
- 防火墙只需放行 80 和 443。

以下命令以 Ubuntu 24.04 为例，在同一个终端里依次执行。先填版本和域名：

```sh
RELEASE=X.Y.Z                    # 0.15.28 或更新，见 https://github.com/weironz/mica/releases
APP_DOMAIN=mica.example.com
S3_DOMAIN=s3.mica.example.com
```

## 1. 安装依赖

```sh
sudo apt-get update
sudo apt-get install -y postgresql nginx curl unzip openssl
```

需要 PostgreSQL 16 或更新。Ubuntu 22.04 和 Debian 12 自带的版本较旧，先启用 [PostgreSQL 官方源](https://www.postgresql.org/download/linux/)，再安装 `postgresql-18`。

## 2. 数据库

```sh
DB_PASSWORD=$(openssl rand -hex 24)
sudo -u postgres psql -c "CREATE ROLE mica LOGIN PASSWORD '$DB_PASSWORD'"
sudo -u postgres createdb -O mica mica
```

表由服务端启动时自动创建和升级。

## 3. 文件存储

已有 S3 兼容存储的跳过这一步，但要在存储那边允许来自 `https://<应用域名>` 的跨域请求（CORS，方法 GET、PUT、HEAD），否则浏览器传不了图片。

```sh
S3_KEY=$(openssl rand -hex 16)
S3_SECRET=$(openssl rand -hex 32)
curl -fsSLo /tmp/rustfs.zip https://github.com/rustfs/rustfs/releases/download/1.0.6/rustfs-linux-x86_64-musl-v1.0.6.zip
sudo unzip -o /tmp/rustfs.zip -d /usr/local/bin
sudo useradd --system --no-create-home --shell /usr/sbin/nologin rustfs
sudo install -d -m 755 /etc/mica
sudo install -m 600 /dev/null /etc/mica/rustfs.env
sudo tee /etc/mica/rustfs.env >/dev/null <<EOF
RUSTFS_VOLUMES=/var/lib/rustfs
RUSTFS_ADDRESS=127.0.0.1:9000
RUSTFS_CONSOLE_ENABLE=false
RUSTFS_ACCESS_KEY=$S3_KEY
RUSTFS_SECRET_KEY=$S3_SECRET
RUSTFS_CORS_ALLOWED_ORIGINS=https://$APP_DOMAIN
EOF
sudo tee /etc/systemd/system/rustfs.service >/dev/null <<'EOF'
[Unit]
Description=RustFS object storage
After=network-online.target
Wants=network-online.target

[Service]
User=rustfs
StateDirectory=rustfs
StateDirectoryMode=0700
EnvironmentFile=/etc/mica/rustfs.env
ExecStart=/usr/local/bin/rustfs
Restart=on-failure
RestartSec=5
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF
sudo systemctl daemon-reload
sudo systemctl enable --now rustfs
```

存储桶由 Mica 启动时自动创建。

## 4. 服务端

```sh
cd /tmp
curl -fsSLO "https://github.com/weironz/mica/releases/download/v$RELEASE/mica-server-$RELEASE-linux-x64.tar.gz"
curl -fsSLO "https://github.com/weironz/mica/releases/download/v$RELEASE/sha256-linux-server.txt"
sha256sum -c sha256-linux-server.txt
sudo tar -xzf "mica-server-$RELEASE-linux-x64.tar.gz" -C /opt
sudo ln -sfn "/opt/mica-server-$RELEASE" /opt/mica
```

`/opt/mica` 指向正在使用的版本，升级和回退时只改这个链接。写配置并启动：

```sh
sudo install -m 600 /dev/null /etc/mica/server.env
sudo tee /etc/mica/server.env >/dev/null <<EOF
APP_ENV=production
HTTP_ADDR=127.0.0.1:8080
DATABASE_URL=postgres://mica:$DB_PASSWORD@127.0.0.1:5432/mica
MICA_APP_BASE_URL=https://$APP_DOMAIN
MICA_REGISTRATION_ENABLED=false
S3_ENDPOINT=https://$S3_DOMAIN
S3_INTERNAL_ENDPOINT=http://127.0.0.1:9000
S3_BUCKET=mica
S3_ACCESS_KEY_ID=$S3_KEY
S3_SECRET_ACCESS_KEY=$S3_SECRET
EOF
sudo cp /opt/mica/mica-server.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now mica-server
curl -fsS --retry 10 --retry-connrefused http://127.0.0.1:8080/api/ready
```

`MICA_APP_BASE_URL` 必须与浏览器地址栏里的一致，否则页面能打开但不同步。登录密钥由服务端自动生成并存进数据库，不用配置。发信、配额、管理员邮箱等其他设置的名称和说明见 [`.env.prod.example`](../../deploy/docker/.env.prod.example)，写进 `/etc/mica/server.env` 后执行 `sudo systemctl restart mica-server`。

## 5. HTTPS 与 nginx

先申请证书。nginx 此时还是默认配置，可以直接应答验证：

```sh
sudo apt-get install -y certbot
sudo certbot certonly --webroot -w /var/www/html --cert-name mica \
  -d "$APP_DOMAIN" -d "$S3_DOMAIN" --deploy-hook 'systemctl reload nginx'
```

用自己的证书时跳过这一步，并把下面的证书路径换掉。

```sh
sudo install -d /etc/mica/nginx/server /etc/mica/nginx/http
sudo tee /etc/mica/nginx/server/https.conf >/dev/null <<'EOF'
listen 443 ssl;
ssl_certificate     /etc/letsencrypt/live/mica/fullchain.pem;
ssl_certificate_key /etc/letsencrypt/live/mica/privkey.pem;
if ($scheme = http) { return 301 https://$host$request_uri; }
location /.well-known/acme-challenge/ { root /var/www/html; }
EOF
sudo tee /etc/mica/nginx/http/s3.conf >/dev/null <<EOF
server {
  listen 80;
  listen 443 ssl;
  server_name $S3_DOMAIN;
  ssl_certificate     /etc/letsencrypt/live/mica/fullchain.pem;
  ssl_certificate_key /etc/letsencrypt/live/mica/privkey.pem;
  client_max_body_size 0;
  location /.well-known/acme-challenge/ { root /var/www/html; }
  location / {
    proxy_pass http://127.0.0.1:9000;
    proxy_http_version 1.1;
    proxy_set_header Host \$http_host;
    proxy_request_buffering off;
  }
}
EOF
sudo cp /opt/mica/nginx.conf /etc/nginx/nginx.conf
sudo nginx -t && sudo systemctl reload nginx
```

这会替换整份 `/etc/nginx/nginx.conf`。自己的设置都放在 `/etc/mica/nginx/`（`server/` 针对 Mica 站点，`http/` 放其他站点），升级时不会被覆盖。同一台服务器上原有的其他站点，先把配置移到 `http/` 再执行。

## 6. 完成

打开 `https://<应用域名>` 注册。第一个账号总能注册，并成为管理员；要让别人也能注册，把 `MICA_REGISTRATION_ENABLED` 改为 `true` 后重启。

然后传一张图片，确认文件存储可用。

## 备份

数据在两处：PostgreSQL，以及 `/var/lib/rustfs` 里的图片和附件。`/etc/mica` 里有密码，也要留一份。备份要复制到另一台机器上。

```sh
sudo install -d -m 700 /var/backups/mica
STAMP=$(date +%Y%m%d-%H%M%S)
sudo -u postgres pg_dump -Fc mica | sudo tee "/var/backups/mica/$STAMP.dump" >/dev/null
sudo tar -czf "/var/backups/mica/$STAMP-files.tar.gz" /var/lib/rustfs /etc/mica
sudo pg_restore --list "/var/backups/mica/$STAMP.dump" | grep -c 'TABLE DATA'
```

最后一行打印备份里有多少张表，应大于 0。先备份数据库再备份文件，这样数据库里提到的文件都在文件备份里。

## 升级

先按上一节备份，再执行（`RELEASE` 填新版本）：

```sh
cd /tmp
curl -fsSLO "https://github.com/weironz/mica/releases/download/v$RELEASE/mica-server-$RELEASE-linux-x64.tar.gz"
curl -fsSLO "https://github.com/weironz/mica/releases/download/v$RELEASE/sha256-linux-server.txt"
sha256sum -c sha256-linux-server.txt
sudo tar -xzf "mica-server-$RELEASE-linux-x64.tar.gz" -C /opt
sudo ln -sfn "/opt/mica-server-$RELEASE" /opt/mica
sudo cp /opt/mica/mica-server.service /etc/systemd/system/
sudo cp /opt/mica/nginx.conf /etc/nginx/nginx.conf
sudo systemctl daemon-reload
sudo systemctl restart mica-server
sudo nginx -t && sudo systemctl reload nginx
curl -fsS --retry 10 --retry-connrefused http://127.0.0.1:8080/api/health
```

网页、nginx 配置和服务端要用同一个版本，所以三样一起换。

## 回退

新版本可能已经改了表结构，旧版本不能在新表上启动，所以要连数据库一起还原。**升级之后写的内容会丢失。**`RELEASE` 填旧版本，`STAMP` 填升级前那份备份的时间：

```sh
sudo systemctl stop mica-server
sudo -u postgres dropdb mica
sudo -u postgres createdb -O mica mica
sudo cat "/var/backups/mica/$STAMP.dump" | sudo -u postgres pg_restore -d mica --exit-on-error
sudo ln -sfn "/opt/mica-server-$RELEASE" /opt/mica
sudo cp /opt/mica/mica-server.service /etc/systemd/system/
sudo cp /opt/mica/nginx.conf /etc/nginx/nginx.conf
sudo systemctl daemon-reload
sudo systemctl start mica-server
sudo nginx -t && sudo systemctl reload nginx
```

## 出问题时

| 现象 | 先看 |
|---|---|
| 服务端起不来 | `journalctl -u mica-server -n 50`；多半是 `DATABASE_URL` 不对 |
| 网页 502 | 服务端没在运行：`systemctl status mica-server` |
| 能打开，但不同步 | `MICA_APP_BASE_URL` 与地址栏不一致；日志里有 `foreign origin` |
| 图片传不上 | 浏览器能否打开 `https://<存储域名>`（返回 403 是正常的）；`RUSTFS_CORS_ALLOWED_ORIGINS` 是否为应用地址 |
| 网页空白 | `nginx.conf` 与 `/opt/mica` 不是同一版本，重新复制并重载 nginx |
