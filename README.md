<h1 align="center">Mica</h1>

<p align="center">
  <em>Your notes are Markdown files. On your disk, or on your server. Never on ours.</em>
</p>

<p align="center">
  <a href="https://github.com/weironz/mica/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/weironz/mica?label=download&color=2f7d6f"></a>
  <a href="https://github.com/weironz/mica/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/weironz/mica/actions/workflows/ci.yml/badge.svg"></a>
  <a href="#-license"><img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-2f7d6f"></a>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20%7C%20Web-2f7d6f">
</p>

<p align="center">
  <a href="#-install">Download</a> ·
  <a href="#-self-hosting">Self-host</a> ·
  <a href="docs/">Documentation</a> ·
  <a href="docs/plans/roadmap.md">Roadmap</a>
</p>

<p align="center">
  <b>English</b> | <a href="README.zh-CN.md">简体中文</a>
</p>

<!-- SCREENSHOT: a wide shot of the editor goes here, before anything else. -->

---

Mica is a Markdown workspace. Notes are stored as Markdown — in a folder on your
own disk, or on a Mica server you run — and the app is built around keeping that
format faithful in both directions.

## ✨ Highlights

**Two worlds, one app.** A *local* workspace is a folder of Markdown on your own
disk: no account, no network, no sync. A *cloud* workspace lives on a Mica
server, syncs in real time, and can be shared. You switch between them
explicitly, and the app shows one at a time, so where a page lives is always
unambiguous.

**100% Fullstack Rust (L1 Data & Engines + L2 Headless Client Cores + L3 Native Shell).** The server, CLI, MCP proxy, Markdown/math/Mermaid/board engines, CRDT sync engine, headless block editor (`mica-editor`), and cross-platform UI client (`clients/mica_rust`, built on NSH native primitives for desktop and WebAssembly) are all written in Rust — zero Dart/Flutter, zero FFI/JSON bridge overhead.

**One CRDT engine everywhere.** Sync runs on `yrs` (`mica-core::MicaDoc`), shared directly in Rust across the API server, local SQLite vault (`mica-sync`), desktop client, and WebAssembly build. Every edit rule has exactly one implementation, and every platform speaks one authoritative format.

### Editing

- **Blocks** — headings, lists, tables, quotes, task lists, footnotes.
- **Code** — fenced blocks with syntax highlighting.
- **Math** — LaTeX, inline and block. Inline formulas typeset on the baseline and scale with font size.
- **Diagrams** — Mermaid, rendered offline by a pure-Rust engine (no browser, no Node).
- **Images** — paste or drag to upload, content-addressed and deduplicated by SHA-256.
- **Keyboard-first** — live input rules as you type, paste-to-blocks, copy-as-Markdown.

### Workspace

- **Folders and pages** — drag to reorder or reparent; workspace order is per user.
- **Real-time collaboration** — collaborator presence, live cursors.
- **Members and roles** — invite by email as admin, editor, commenter or viewer. Cloud workspaces only: a local one has no members to have.
- **Comments** — threads anchored to a selection, with replies and resolve. A thread whose text was deleted is kept and marked rather than dropped.
- **Offline-tolerant** — edits queue and reconcile on reconnect; images inserted offline upload when the network returns.
- **Version history** — automatic snapshots plus named checkpoints, with a read-only preview and block-level diff.
- **Public links** — share a document read-only.
- **Full-text search** across a workspace.

### Data in and out

- **Import** — Markdown files, folders, ZIP archives, and Notion exports (IDs stripped, duplicated H1 titles removed, nested `Part-N.zip` expanded).
- **Export** — Markdown, HTML, PDF, and ZIP archives of a page, a folder, a workspace, or every workspace at once.
- **Web Clipper** — MV3 browser extension for Chrome, Edge, and Firefox powered by the same Rust `md-wasm` Markdown engine: clips articles, selections, multi-passage highlights, and bookmarks with dedicated adapters (WeChat Official Accounts with anti-hotlink image rehosting, Zhihu, CSDN, Juejin, Feishu), one-click web auth (`/clipper/authorize`), and an optional desktop `127.0.0.1` local offline bridge.
- **Lossless round-trip** — exporting and re-importing restores the tree, the names, the assets and the links.
- **MCP server** — let Claude or any MCP client read, search, create and edit pages.
- **Optional AI** — an `/` command and a global composer, backed by the Anthropic Messages API. Hidden entirely when no key is configured.

### Markdown fidelity

CommonMark 0.31.2 is the base — **641/641 spec examples pass on the read side** —
with GFM on top (**24/24**), plus a small dialect for what GFM cannot express:
footnotes, front matter, Pandoc-style math. The writer emits a normalized subset,
and **round-trip stability is an enforced invariant** with a regression floor in
CI. See the [scoreboard](docs/architecture/commonmark-scoreboard.md).

Where a feature has no GFM representation, the rule is: serialize to valid GFM
that renders acceptably in any foreign viewer — never invent syntax others would
misrender — and carry the lossless form out-of-band, so re-importing our own
export restores what GFM dropped.

## 📦 Install

**Desktop (Windows)** — download `Mica-Setup-*.exe` from
[Releases](https://github.com/weironz/mica/releases/latest). The app updates
itself from the same feed. Optional Linux `.deb` packages are also built on
demand via the release workflow.

**Android** — releases with Android enabled include `Mica-*-android.apk` for
Android 8.0 and later. Before updating from the Flutter app, sync or export
local-only notes and drafts you want to keep. The Rust app uses a new local
store. Sign in again to open your synced documents.

**CLI** — `mica` binaries for Windows, Linux and macOS are attached to every
release. It drives the same API and hosts the MCP server (`mica mcp`). See
[docs/dev/cli.md](docs/dev/cli.md).

**Server** — run it with Docker (below), or without: releases include
`mica-server-*-linux-x64.tar.gz` with [instructions](deploy/binary/README.md).

**Web** — self-hosted pure-Rust WebAssembly client (Chrome, Firefox, Safari), see below.

**Web Clipper (Chrome / Edge / Firefox)** — install directly from the
[Chrome Web Store](https://chromewebstore.google.com/detail/mica-web-clipper/ojgpjkmalhbfadiddkgieopbobmjmnme)
(also works on Chromium-based browsers including Microsoft Edge). See
[Web-Clipper/README.md](Web-Clipper/README.md) for Edge/Firefox packages and
building from source.

## 🏗 Self-hosting

Two compose files, a Helm chart and the files for running without Docker ship in [`deploy/`](deploy/README.md). The single-server one is **self-contained** —
PostgreSQL and RustFS (S3-compatible storage) run alongside the app, so you don't
need to bring your own.

<details>
<summary><b>Single server — nginx on port 80, no Traefik</b></summary>

```sh
mkdir -p /data/mica && cd /data/mica

# Pick ONE release and use it for everything below.
#
# This used to be two hardcoded `v0.13.17` URLs plus a free-text "pick a
# release" for MICA_VERSION, which let a fresh install pair a months-old compose
# file with a new image — the compose file's `environment:` block is an explicit
# ALLOWLIST, so a variable added by a newer image simply never reaches the
# process, and the symptom is a setting that silently does nothing.
RELEASE=0.15.27

# The two files the server needs. Pinned to a RELEASE TAG, not `main`: `main`
# can be ahead of the newest release.
curl -fsSLO "https://raw.githubusercontent.com/weironz/mica/v$RELEASE/deploy/docker-compose.single.yml"
curl -fsSL  "https://raw.githubusercontent.com/weironz/mica/v$RELEASE/deploy/.env.prod.example" -o .env.prod

# SERVER_IP is the address BROWSERS use. MICA_VERSION must be the SAME $RELEASE
# above — that pairing is the whole point of naming it once.
sed -i "s/^MICA_VERSION=.*/MICA_VERSION=$RELEASE/" .env.prod
vi .env.prod          # fill in SERVER_IP (compose refuses to resolve until it is set)

docker compose --env-file .env.prod -f docker-compose.single.yml up -d
```

**You generate no secrets.** The server mints its own JWT signing key on first
boot and stores it in the database, so sessions survive restarts and upgrades
and no two installs share a key. Postgres publishes no port, so its password is
defaulted too.

⚠️ **The object-store credentials are defaulted to a value published in this
repository, and `:9000` is internet-facing.** That is what makes the install two
lines — and it means anyone who reads this repo can read and write the files of
an install that kept the default. On a node strangers can reach, set
`S3_ACCESS_KEY_ID` and `S3_SECRET_ACCESS_KEY` in `.env.prod` before the first start
(`openssl rand -hex 32`). The API warns in its log on every production start
while the default is in use.

Nothing is built — every image is pulled, so the server needs Docker and
nothing else. Then open `http://<SERVER_IP>/`; migrations run at API startup.

Public ports are **80** (app) and **9000** (RustFS, because the browser
presigns straight against it — so `SERVER_IP` must be browser-reachable).
Postgres stays inside the compose network.

To upgrade, change `MICA_VERSION` in `.env.prod` and re-run the same command
with `--pull always`. This is plain HTTP: nobody can issue a certificate for a
bare IP, so put a reverse proxy with a real hostname in front before it carries
anything you would mind being read off the wire.

</details>

<details>
<summary><b>Behind an existing Traefik — HTTPS, no host ports</b></summary>

`deploy/docker/docker-compose.yml` is the canonical stack: label routing plus Let's
Encrypt, pulling published images rather than building. Set `MICA_VERSION` to pin
a release. See [Deployment](docs/ops/deploy.md#behind-traefik-the-canonical-production-stack).

</details>

<details>
<summary><b>Without Docker — Linux package, systemd and nginx</b></summary>

Releases after 0.15.27 include `mica-server-X.Y.Z-linux-x64.tar.gz`: the server, the web
app, an nginx configuration and a systemd unit. Bring your own PostgreSQL and S3 store.
[Instructions](deploy/binary/README.md) · [full walk-through in Chinese](docs/ops/binary.md),
with file storage, HTTPS and backups.

</details>

<details>
<summary><b>Kubernetes — Helm chart</b></summary>

`deploy/kubernetes/mica` runs the same images with PostgreSQL and RustFS included, or
with your own database and S3. It needs an Ingress controller and two hostnames:
one for the app, one for file storage.

```sh
helm install mica deploy/kubernetes/mica -n mica --create-namespace \
  --set image.tag=v<release> \
  --set app.url=https://mica.example.com \
  --set objectStorage.publicUrl=https://s3.mica.example.com
```

TLS, backups and upgrades: [Kubernetes](docs/ops/kubernetes.md).

</details>

**Migrations are embedded in the API binary and run at startup** — there is no
separate migration step.

Full notes: [Deployment](docs/ops/deploy.md) · [Backup](docs/ops/backup.md) · [Release process](docs/ops/release.md)

## 🧩 Repository layout

Everything is Rust, separated by **runtime boundary** (frontend client process vs. backend server process vs. compile-time shared engines):

```
clients/mica_rust/   [Frontend · L3 UI Shell] Pure-Rust desktop & WASM client
                     (nsh-core / nsh-base, direct Rust calls to L1 + L2, zero FFI)
crates/
  # Frontend · L2 Headless Client Cores (zero UI dependencies)
  mica-sync          local SQLite mirror + incremental sync state machine
  mica-client        cloud API endpoints & account/session generation guards
  mica-board         infinite whiteboard/mind-map session, layout, A* routing & 3-way merge
  mica-editor        headless block editor state & command core

  # Shared · L1 Data & Rendering Engines (used directly by both client & server)
  mica-core          single CRDT document core (yrs `MicaDoc`), tree rules & SQLite store
  md-core            single Markdown engine (crate `mica-md`): parse, serialize, HTML,
                     syntax highlighting, RaTeX math & Merman Mermaid diagrams
  markdown           thin facade over md-core for server crates
  interchange        archive-level import/export (.mica.zip, Markdown ZIP, Notion)
  api-types          shared REST payload DTOs (crate `mica-api-types`)

  # Backend · Cloud Server Process
  api-server         Axum HTTP + WebSocket; embedded migrations; talks to Postgres & S3
  app-core           document/sync domain + in-process BodyIndex full-text search
  infra              config, DB pool, errors, mailer

  # Standalone Tools & External SDK
  cli                mica (backup/export/admin + hosts `mica mcp`)
  mcp-server         MCP tool surface over the REST API
  md-wasm            wasm-bindgen binding of md-core for packages/mica-md-js
packages/
  mica-md-js         npm wrapper around the wasm Markdown engine (SDK)
Web-Clipper/         MV3 browser extension (Chrome / Edge / Firefox) reusing md-wasm
docs/                architecture & design documents (start at docs/architecture/architecture.md)
migrations/          Postgres schema, applied automatically at API startup
```

## 🛠 Development

Requires Rust (stable, see `rust-toolchain.toml`) and Docker (only for the cloud backend).
[`just`](https://github.com/casey/just) drives everything — `just --list` shows
every recipe.

```sh
cp .env.example .env
just dev             # whole backend stack in Docker, seeded (first run compiles)
cargo run --manifest-path clients/mica_rust/Cargo.toml --bin mica-rust
                     # pure-Rust desktop client (works offline with zero backend)
just dev-down        # stop backend stack
just ci              # format, clippy, structure gate & tests
```

With `S3_*` unset the file endpoints return `503` and everything else works. Same
for `ANTHROPIC_API_KEY` and the AI endpoints.

**Before changing anything structural, read [`AGENTS.md`](AGENTS.md)** — project
principles, invariants, and the release process — and
[`docs/dev/lessons.md`](docs/dev/lessons.md), which records what those invariants cost
when they were broken.

Three rules that will otherwise bite you:

1. **Markdown has exactly one implementation**, in Rust (`crates/md-core`). The
   server, desktop/WASM client, CLI, and MCP all link it directly in Rust; only
   the external JS SDK (`crates/md-wasm`) uses `wasm-bindgen-cli` at the version
   `Cargo.lock` pins (`scripts/check-md-wasm-toolchain.sh` says which).
2. **Every bug fix ships with a regression test**, and the commit message states
   the root cause rather than a changelog.
3. **New render capabilities get a mechanism**, registered via
   `clients/mica_rust/src/atomic_blocks.rs` and `node_views.rs` rather than
   piling branches into `editor_view.rs`. See
   [render architecture](docs/architecture/render-architecture.md).

## 📚 Documentation

| | |
| --- | --- |
| [Architecture](docs/architecture/architecture.md) | System shape and the decisions behind it |
| [Lessons](docs/dev/lessons.md) | Bugs that cost the most, and why |
| [Editor design](docs/architecture/editor.md) · [engine](docs/architecture/editor-engine.md) · [render](docs/architecture/render-architecture.md) | The editor's principles and internals |
| [Sync and API](docs/architecture/sync-and-api.md) | REST surface and the WebSocket envelope |
| [Export / Import](docs/features/export-import.md) | Archive format, Notion adaptation, round-trip rules |
| [CommonMark scoreboard](docs/architecture/commonmark-scoreboard.md) | Spec conformance, tracked per release |
| [Single Markdown implementation](docs/single-source/README.md) | How the Dart mirror was retired; the engine's SDK contract |
| [Local-first](docs/architecture/local-first-plan.md) · [Vault mode](docs/features/vault-mode.md) | The local world |
| [MCP server](docs/dev/mcp-server.md) · [Connecting a client](docs/dev/mcp-connect.md) | AI tool access |
| [Machine setup](docs/dev/bootstrap.md) | Clean Windows box to a working dev environment |
| [Deployment](docs/ops/deploy.md) · [Release](docs/ops/release.md) · [Backup](docs/ops/backup.md) | Running it |
| [Shortcuts](docs/features/shortcuts.md) | Authoritative keyboard shortcut list |
| [Roadmap](docs/plans/roadmap.md) | What's next |

`AGENTS.md` and the documents it points at are the current word where design
documents disagree.

## 🤝 Contributing

Issues and pull requests are welcome. For anything beyond a small fix, please
open an issue first — a fair amount of this codebase is load-bearing in
non-obvious ways, and `docs/dev/lessons.md` exists because of it.

## 📄 License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this project by you, as defined in the Apache-2.0 license,
shall be dual licensed as above, without any additional terms or conditions.

> Releases up to and including v0.13.33 were published under AGPL-3.0-or-later.
> Those tags keep that license; everything from the next release on is dual
> MIT/Apache-2.0. Permissive is strictly more permission, so nothing you were
> already allowed to do stops being allowed.
