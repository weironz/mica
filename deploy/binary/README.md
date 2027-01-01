# Running the Mica server without Docker

For 64-bit x86 Linux with systemd and glibc 2.35 or later (Ubuntu 22.04, Debian 12
or newer). The package holds the same server and web app as the Docker images:

| File | |
|---|---|
| `mica-server` | The server. It creates and upgrades its database tables on start. |
| `web/` | The web app, served by nginx |
| `nginx.conf` | Serves `web/` and passes everything else to the server |
| `mica-server.service` | systemd unit |
| `server.env.example` | Settings |

You also need **PostgreSQL 16 or later**, **nginx**, and for images and attachments an
**S3-compatible store** such as RustFS that allows cross-origin requests from Mica's
address. A walk-through that sets up all of them on one server, in Chinese:
[二进制部署](https://github.com/weironz/mica/blob/main/docs/ops/binary.md).

## Install

1. Create the database:

   ```sh
   sudo -u postgres psql -c "CREATE ROLE mica LOGIN PASSWORD 'change-me'" -c "CREATE DATABASE mica OWNER mica"
   ```

2. Unpack. `/opt/mica` points at the version in use:

   ```sh
   sudo tar -xzf mica-server-X.Y.Z-linux-x64.tar.gz -C /opt
   sudo ln -sfn /opt/mica-server-X.Y.Z /opt/mica
   ```

3. Settings. Fill in the database password, the address you will open Mica at
   (pages do not sync at any other), and the S3 store:

   ```sh
   sudo install -D -m 600 /opt/mica/server.env.example /etc/mica/server.env
   sudoedit /etc/mica/server.env
   ```

4. Start the server:

   ```sh
   sudo cp /opt/mica/mica-server.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now mica-server
   curl http://127.0.0.1:8080/api/ready
   ```

5. nginx. This replaces its whole configuration; on a machine that serves other
   sites too, move those to `/etc/mica/nginx/http/` first:

   ```sh
   sudo cp /opt/mica/nginx.conf /etc/nginx/nginx.conf
   sudo nginx -t && sudo systemctl reload nginx
   ```

   It listens on port 80. Use HTTPS for anything but a test on your own machine:
   put a proxy that holds the certificate in front, or write this to
   `/etc/mica/nginx/server/https.conf`, which `nginx.conf` includes:

   ```nginx
   listen 443 ssl;
   ssl_certificate     /path/to/fullchain.pem;
   ssl_certificate_key /path/to/privkey.pem;
   if ($scheme = http) { return 301 https://$host$request_uri; }
   ```

   Keep your own settings there (`server/` for this site, `http/` for other ones)
   and not in `nginx.conf`, which every upgrade replaces.

Open your address and create your account: the first one is always allowed and
becomes the administrator. To let others sign up, set
`MICA_REGISTRATION_ENABLED=true` and run `sudo systemctl restart mica-server`.

Logs: `journalctl -u mica-server`.

## Upgrade

Back up the database first: a newer server upgrades the tables, and an older one
does not start on them.

```sh
sudo -u postgres pg_dump -Fc mica > mica-before-upgrade.dump
```

Then repeat step 2 with the new version, and

```sh
sudo cp /opt/mica/mica-server.service /etc/systemd/system/
sudo cp /opt/mica/nginx.conf /etc/nginx/nginx.conf
sudo systemctl daemon-reload
sudo systemctl restart mica-server
sudo nginx -t && sudo systemctl reload nginx
```

`nginx.conf` belongs to its version: it names the scripts the web app may run.
