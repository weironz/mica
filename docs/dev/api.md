# HTTP API

Every endpoint the server serves, taken from the router in
[`crates/api-server/src/routes/mod.rs`](../../crates/api-server/src/routes/mod.rs).

There is no generated spec yet, so this file is hand-maintained — **add a route,
add a line here**. It exists because the alternative turned out to be worse than
nothing: the endpoint lists in [`sync-and-api.md`](../architecture/sync-and-api.md) are a design
draft naming routes that were never built, so following them produced 404s and
sent one person to `strings` on the binary to discover that reading a page is
spelled `export`. A wrong map costs more than no map.

## Basics

- Base path `/api` for everything below except the WebSocket, share, health and
  mail-link routes, which are marked.
- Auth is `Authorization: Bearer <token>` — a session token from `auth/login` or
  a PAT from `auth/tokens`. Public routes are marked **public**.
- Errors are JSON: `{"code": "not_found", "message": "..."}`. **A path that does
  not exist answers the same way**, so a 404 with a body means "no such route" —
  probing is safe and tells you something.
- Ids: a **view id** addresses a node in the page tree (move / trash / restore);
  an **object id** addresses the document it points at (read / write). They are
  different uuids for the same page. Listings return both.

## Reading and writing a page

The two you want first:

```
GET   /api/workspaces/{workspace_id}/documents/{document_id}/markdown
PATCH /api/workspaces/{workspace_id}/documents/{document_id}/markdown
```

`GET .../export/markdown` is the same handler under the older name, still valid.

**The GET does NOT include the page's title by default, and that is deliberate.**
It is the read half of a read/PATCH pair: a title in the response would be
written back as a real heading by the next read-modify-write, and compound on
every round trip. Ask for it only when producing a copy for a HUMAN to keep —
`?title=true` puts `# {name}` at the top, after any front matter:

```
GET /api/workspaces/{ws}/documents/{id}/markdown?title=true
```

Spell it `true`/`false`, not `1`/`0` — anything else is a 400. The name comes
from the document itself (`root.data['title']`) when it carries one, and from
the view's name otherwise; `docs/features/page-title-plan.md` has the why.

Links to other pages are relative paths in both directions (`[Setup](../Guide/Setup.md)`),
read from the folder of the page. A write replies with `unresolved_links`, the paths that
lead to no page yet; they connect once there is one. `?stored_links=true` returns links as
they are stored (`/page/{view_id}`). See [Page links](../features/export-import.md#page-links).

The workspace and whole-account exports below always carry each page's name —
they only ever produce a file, never a body to write back. But note what they
carry it AS: a **tree heading** whose level follows the page's depth, because
those endpoints flatten a whole workspace into one document. That heading is
structure, not the page's title line, and a page whose body already opens with
its own heading will show both.

## Bulk operations

The per-item routes are fine for one thing at a time. Reorganising a workspace
is not that: these take a list and send one request.

| Method | Path | Purpose |
| --- | --- | --- |
| POST | `/workspaces/{ws}/views/batch-trash` | Soft-delete many views, each with its subtree |
| POST | `/workspaces/{ws}/views/batch-restore` | Bring many back out of the bin |
| POST | `/workspaces/{ws}/views/batch-move` | Re-parent many under one folder, in order |
| POST | `/workspaces/{ws}/views/batch-purge` | **Permanently** delete many views **already in the bin** |
| POST | `/workspaces/{ws}/views/batch-transfer` | Move/copy many views into **another workspace**, one transaction |
| POST | `/workspaces/{ws}/documents/batch-read` | Read many pages' Markdown in one round trip |
| POST | `/workspaces/{ws}/views/reorder` | Set the full child order under one parent |

Body is `{"view_ids": [...]}` (`document_ids` for the read, plus
`parent_view_id` for the move). Trash / restore / move / purge answer:

```json
{ "affected": 320, "skipped": ["<uuid>"] }
```

**`affected` is what happened, not what you asked for** — it counts descendants
pulled along with a folder, so it is normally larger than the list you sent.
`skipped` names requested ids that were already in that state, or gone. Never
read your own request size back as the result.

`batch-read` answers `{"documents": [{document_id, markdown | error}]}` — a page
that cannot be read reports inline instead of failing the whole survey.

⚠️ **`batch-purge` acts only on views that are ALREADY trashed**, and that is a
deliberate difference from the single `DELETE /trash/{view_id}`, which has no
such filter and will permanently erase a live page. Batching *that* would let
one request destroy hundreds of pages nobody had deleted, with no recoverable
step anywhere. An id that is not in the bin comes back in `skipped` and is left
untouched — so a real cleanup is always trash first, then purge.

`batch-transfer` takes `{"view_ids": [...], "dest_workspace_id", "parent_view_id",
"remove_source", "dry_run"}` and answers like the single transfer, plus
`new_root_view_ids` (every root's new id, in the order sent; `new_root_view_id`
stays as the first one). It is not a loop over the single route:

- **All the destination trees and all the source soft-deletes are ONE
  transaction.** N sequential transfers leave half a selection moved when one
  fails, with nothing recording where it stopped. The blob copies still run
  before that transaction (content-addressed, so the PUT is idempotent), so a
  failure can leave orphan bytes in the destination for its GC — exactly the
  guarantee the single transfer has always had, no weaker and no stronger.
- **A root nested inside another root is dropped, not refused.** Selecting a
  folder and a page inside it is ordinary with Ctrl-click; transferring both
  would put two copies in the destination, and on a move the second copy's
  source was already soft-deleted by the first.
- **A root that is deleted, foreign, or made up fails the whole batch** with
  404. Delivering N-1 of N is the kind of success nobody checks.
- Duplicate ids collapse rather than erroring (unlike the other batch routes) —
  a repeat comes from the same selection that produces the nesting case, and the
  two cannot be told apart.

The single `/{view_id}/transfer` remains, and the MCP server uses it.

## Page tree

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/workspaces/{ws}/views` | The page tree. Filters below |
| PATCH | `/workspaces/{ws}/views/{view_id}` | Rename / set icon |
| DELETE | `/workspaces/{ws}/views/{view_id}` | Trash one view + subtree. Returns the remaining tree |
| POST | `/workspaces/{ws}/views/{view_id}/move` | Re-parent one view |
| POST | `/workspaces/{ws}/views/{view_id}/clone` | Duplicate |
| POST | `/workspaces/{ws}/views/{view_id}/transfer` | Move to another workspace |
| POST | `/workspaces/{ws}/views/{view_id}/restore` | Undo a trash, with its subtree |
| GET | `/workspaces/{ws}/views/{view_id}/backlinks` | Pages linking here |
| GET | `/workspaces/{ws}/graph` | Link graph |
| GET | `/pages/{view_id}` | The workspace and document of a page (`/page/{view_id}` on the web) |
| POST | `/workspaces/{ws}/documents` | Create a page |
| POST | `/workspaces/{ws}/folders` | Create a folder |

`GET /views` takes optional query parameters; with none it returns the whole
tree exactly as it always did.

- `parent_view_id` — list only what is under this view
- `depth` — levels to descend, `1` = direct children only
- `limit` / `offset` — paging. **No default limit**: omitting it returns
  everything rather than a silently truncated page
- `with_stats=true` — adds `state_bytes` per page. **Small means nearly empty**,
  which is how you find stub pages without reading every one of them. Large does
  NOT mean long: a CRDT keeps deleted text as tombstones, so this is not a word
  count

**Only a folder may hold children.** Any route that sets `parent_view_id`
rejects a page as parent with a 400 and a readable reason.

## Recycle bin

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/workspaces/{ws}/trash` | What is in the bin |
| DELETE | `/workspaces/{ws}/trash` | **Empty it. Permanent** |
| DELETE | `/workspaces/{ws}/trash/{view_id}` | **Purge one subtree. Permanent** |

Trashing is a soft delete and reversible; purging is neither.

## Documents, history, comments

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/workspaces/{ws}/documents/{doc}/bootstrap` | CRDT snapshot the editor opens with |
| POST | `/workspaces/{ws}/documents/{doc}/updates` | Apply block operations (`{operations, expected_seq?}`); with `expected_seq`, a page that has moved on answers 409 |
| GET | `/workspaces/{ws}/documents/{doc}/outline` | Headings + block ids + `seq` (same-snapshot pair; a write pinned to that `seq` 409s on concurrent edits), cheap |
| POST | `/workspaces/{ws}/documents/import/markdown` | Create a page from Markdown (`{name, parent_view_id?, markdown, icon?}`) |
| POST | `/workspaces/{ws}/documents/{doc}/rehost-image` | Store an image (raw bytes body + `file_name`, or empty body + `source_url` for SSRF-guarded server fetch) and repoint a block |
| GET | `/workspaces/{ws}/documents/{doc}/history` | Edit history |
| POST | `/workspaces/{ws}/documents/{doc}/versions` | Name a restore point |
| GET | `/workspaces/{ws}/documents/{doc}/versions/{version_id}` | One version |
| POST | `/workspaces/{ws}/documents/{doc}/restore` | Roll back to a version |
| GET/POST | `/workspaces/{ws}/documents/{doc}/comments` | List / create a thread |
| DELETE | `/workspaces/{ws}/documents/{doc}/comments/{thread_id}` | Delete a thread |
| POST | `/workspaces/{ws}/documents/{doc}/comments/{thread_id}/reply` | Reply |
| POST | `/workspaces/{ws}/documents/{doc}/comments/{thread_id}/resolve` | Resolve |

## Search

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/workspaces/{ws}/search` | Search one workspace (names and body text) |
| GET | `/search` | Search every workspace you belong to |

## Export

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/workspaces/{ws}/documents/{doc}/export.zip` | One page + assets |
| GET | `/workspaces/{ws}/documents/{doc}/export/html` | One page as HTML |
| GET | `/workspaces/{ws}/views/{view_id}/export.zip` | One folder |
| GET | `/workspaces/{ws}/export.zip` | One workspace |
| GET | `/workspaces/{ws}/export/markdown` | One workspace as Markdown |
| GET | `/workspaces/export.zip` | Every workspace |
| GET | `/workspaces/export/stats` | Sizes, for a progress bar |
| GET | `/export/markdown` | Everything as Markdown |

## Workspaces and members

| Method | Path | Purpose |
| --- | --- | --- |
| GET/POST | `/workspaces` | List / create |
| GET/PATCH/DELETE | `/workspaces/{ws}` | Read / rename / delete |
| POST | `/workspaces/reorder` | Sidebar order |
| GET | `/workspaces/{ws}/usage` | Bytes used |
| GET/POST | `/workspaces/{ws}/members` | List / invite (POST creates an invitation, not a member) |
| PATCH/DELETE | `/workspaces/{ws}/members/{user_id}` | Change role / remove |
| GET | `/workspaces/{ws}/invitations` | Pending invitations (owner/admin) |
| DELETE | `/workspaces/{ws}/invitations/{id}` | Revoke an invitation |
| GET | `/invitations` | Invitations addressed to me (verified email) |
| POST | `/invitations/{id}/accept` | Accept: join the workspace |
| POST | `/invitations/{id}/decline` | Decline |

See [`features/workspace-invitations.md`](../features/workspace-invitations.md).

## Import

| Method | Path | Purpose |
| --- | --- | --- |
| POST | `/workspaces/import` | Start an archive import (body is the archive) |
| GET | `/import/jobs/{job_id}` | Poll progress |
| POST | `/import/jobs/{job_id}/cancel` | Cancel |

The import runs as a background task on the server: the POST returns a job id
as soon as the archive is uploaded, and **the client can leave**. Cancelling
stops it between pages and does NOT roll back — the job reports how many pages
had already landed.

#### Restarts

An import survives a restart of the api. While it runs, its archive is kept in
object storage (`imports/<job id>.zip`) and the ids of its pages in the job's
row; both let any api process carry on after the last page that landed. The job
stays `running` meanwhile.

- After a clean shutdown the next process continues at once when it starts; with
  several replicas, another one does so within 30 seconds.
- After a crash it takes 60 to 90 seconds: a job counts as abandoned after a
  minute without a heartbeat.
- A process continues one import every 30 seconds, not all of them together.
- A server-side failure (database or storage away) is treated the same way. After
  three attempts in a row without a new page the import ends.
- It ends as `interrupted`, with the reason in `error`, when it cannot be
  continued: no object storage is configured, the restart came before the archive
  was saved, or an upgrade changed how the archive is read. The pages that landed
  stay.

With several api replicas, any of them answers for the job and can cancel it;
progress is stored every 3 seconds. The archive is deleted when the job ends.

The app itself does not use this endpoint: it creates the pages one by one, and
waits up to 5 minutes for a server that is away. Closing it ends its import.

#### Why an import can be slow, and what the numbers are

Import time is usually **not** about the page count. It is about images the
archive links to but does not contain: those are fetched from the open internet,
and a server that cannot reach them pays a timeout for each one. A CN-hosted
server routinely cannot reach the CDNs a wiki links to.

These are constants, not settings. They are written down because knowing what
the import is waiting on is the part you actually need — and because every knob
here would also have to be threaded through the compose allowlist to reach the
process at all (see [`deploy.md`](../ops/deploy.md)). If a default turns out to be
wrong for real deployments, the fix is to change the default.

| Behaviour | Value | Where |
| --- | --- | --- |
| External image fetch timeout | 8s | `routes/files.rs` |
| Images fetched at once | 8 | `REHOST_CONCURRENCY`, `routes/import.rs` |
| Timeouts before a host is written off | 2 | `HostBreaker::LIMIT`, `routes/import.rs` |
| Ids per batch endpoint | 1000 | `MAX_BATCH_VIEWS`, `routes/documents/mod.rs` |

After two timeouts against one host, the rest of that host's images are skipped
**unattempted** and keep their original links; the count is logged. Nothing is
lost — re-run `mica-cli rehost-images` from a network that can reach them, which
is what that command is for. Or set `rehost_external=false` on the import to
skip the step entirely and do it later.

Only timeouts trip the breaker. A 404 is about one image and says nothing about
the next, so it does not count — and in real archives the two arrive mixed
together.

#### Export

Export has no equivalent tuning because it has no external network: it reads
this instance's own database and object storage. It does assemble the whole
archive in memory before responding, so a very large workspace is a memory
spike rather than a slow trickle — a different failure (OOM), with different
symptoms, and not one that has been observed in practice.

## Files and images

| Method | Path | Purpose |
| --- | --- | --- |
| POST | `/workspaces/{ws}/files/presign` | Get a presigned upload URL |
| POST | `/workspaces/{ws}/files/complete` | Record an upload |
| POST | `/workspaces/{ws}/files/resolve` | file ids → download URLs |
| POST | `/workspaces/{ws}/files/import-url` | Server-side fetch of a remote image |
| GET | `/workspaces/{ws}/files/{file_id}` | File metadata |
| DELETE | `/workspaces/{ws}/files/{file_id}` | Delete a file record |
| GET | `/workspaces/{ws}/files/{file_id}/blob` | **public** — the bytes; the link never expires |
| GET | `/workspaces/{ws}/files/{file_id}/blob/{filename}` | Same, with a cosmetic filename |

Object keys are content-addressed, so storing identical bytes twice returns the
same file — and costs quota once.

Upload admission reserves bytes in a short database transaction serialized across
all workspaces of the owner. A registered object is resolved before quota admission,
so an exact presign retry does not charge it again. Object-store requests run after
the reservation commits, without holding that transaction open.

Pending uploads retain their owner attribution when a workspace is deleted, and
still count against an enabled owner quota until the orphan collector removes
them. Deleting an individual file removes its metadata immediately and stages its
key and byte size in the pending ledger in the same transaction. The collector
reclaims those bytes after the normal 30-day grace; a live upload URL's expiry is
preserved when staging the deletion.

## Auth

| Method | Path | Purpose |
| --- | --- | --- |
| POST | `/auth/register` | **public** — registration, off unless enabled |
| POST | `/auth/login` | **public** |
| POST | `/auth/refresh` | **public** — rotate the session token |
| POST | `/auth/logout` | End the session |
| GET/PATCH/DELETE | `/auth/me` | Profile / update / delete the account |
| PUT/DELETE | `/auth/me/avatar` | Set / clear the avatar |
| GET | `/users/{user_id}/avatar` | **public** — an avatar's bytes |
| POST | `/auth/password` | Change password |
| POST | `/auth/password/forgot` | **public** — request a reset mail |
| POST | `/auth/resend-verification` | **public** |
| GET/POST | `/auth/tokens` | List / create PATs. **The secret prints once** |
| DELETE | `/auth/tokens/{id}` | Revoke a PAT |

A read-scoped PAT is enough for every GET here, including a full export.

## AI

| Method | Path | Purpose |
| --- | --- | --- |
| POST | `/ai/complete` | One-shot completion |
| GET/PATCH | `/ai/settings` | Read / change AI settings |

## Not under `/api`

| Method | Path | Purpose |
| --- | --- | --- |
| GET | `/ws/workspaces/{ws}/documents/{doc}` | **WebSocket** — the document room; auth by query token |
| GET | `/ws/workspaces/{ws}/views` | **WebSocket** — "the sidebar tree changed" pings; same auth |
| GET | `/ws/ai` | **WebSocket** — streaming AI |

The views socket is downstream-only and carries exactly one message,
`{"type":"views_changed"}`, whenever ANY writer touches that workspace's view
rows — this client, another device, MCP, the CLI. It is a bell, not data: on
hearing it, re-ask `GET /views` with your held ETag and let the 304 decide
whether anything you can see actually moved. Fed by a Postgres trigger
(migration 0025), so no mutation path can forget to ring it.

Verified end to end on 2026-08-28, both halves: a raw WS client received one
frame per REST create/trash/purge, and the user watched the Flutter sidebar
grow and shrink on its own — create over REST, no refresh pressed — on a real
desktop build against the dev stack.

Shipped in v0.13.31. Confirmed present on production by the one probe that
needs no credentials: this path answers **400** ("not a WebSocket upgrade" —
the handler is there), where an undeployed path answers 404. The authenticated
half on production needs a client on 0.13.31 or later; the desktop app only
gets it after updating.
| GET | `/s/{token}` | **public** — a shared page, rendered server-side |
| GET | `/clipper/authorize` | **public** — server-rendered one-click Web Clipper PAT authorization page (uses same-origin session cookie) |
| GET | `/health` | **public** — reports the running version |
| GET | `/ready` | **public** — readiness |
| POST | `/api/csp-report` | **public**, per-IP throttled, 16 KiB cap — browsers post Report-Only CSP violations here; logged (target `mica::csp`, query strings stripped), never stored; always 204 |
| GET | `/metrics` | Prometheus. Not proxied publicly — reachable only inside the compose network |

## See also

- [`cli.md`](cli.md) — `mica-cli`, a thin client over these endpoints
- [`mcp-connect.md`](mcp-connect.md) — the same capabilities as MCP tools
- [`sync-and-api.md`](../architecture/sync-and-api.md) — the sync **design**. Its endpoint lists
  are historical; this file is the current one
