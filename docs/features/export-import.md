# Export / Import Design

How Mica moves content in and out: single pages, whole workspaces, and
archives from other tools (Notion). Everything is dependency-free — the ZIP
writer/reader, the DEFLATE inflater and the GBK table are all in-house.

## Architecture: the `mica-interchange` engine

All heavy data work is Rust. The pure, I/O-free engine lives in
`crates/interchange` (zip reader/writer, inflate, name decoding, archive
normalization, Notion adaptation, ordering, `plan_import`); the api-server
executes its plans (database writes, S3 uploads). The Flutter client only
picks/pack-uploads archives and polls progress — bulk imports of tens of
thousands of pages never depend on the browser tab.

```
client: pick files/folder ──pack STORE zip──┐
client: pick .zip ──────────as-is───────────┤
                                            ▼
                    POST /api/workspaces/import   (job id)
                                            │
              interchange::plan_import (pure: tree, order, titles)
                                            │
        api-server executes: pages (pre-generated view ids), assets→S3,
        image refs → {file_id,name}, .md links → /page/<id>
                                            │
                    GET /api/import/jobs/{id}     (progress)
```

## Formats at a glance

| Action | Format | Entry point (UI) |
|---|---|---|
| Export one page | `.md` / `.zip` (md + `assets/`) | page title menu (▾) |
| Export a workspace | hierarchical Markdown ZIP | workspace ⋮ → Export (ZIP) |
| Import into an existing workspace | `.md` files, `.zip`, or a whole folder | workspace ⋮ → Import ▸ Files / Folder |
| Import as a new workspace | `.zip` (Mica or Notion export) | dropdown footer → Import workspace ▸, or Settings → Data |

## Workspace export (`GET /api/workspaces/{id}/export.zip`)

Implemented in `crates/api-server/src/routes/documents/export.rs`
(`export_workspace_zip`).

- **Layout mirrors the page tree.** Each page is `<ancestors…>/<page>.md`; a
  page with children also names a folder (`Guide.md` + `Guide/Setup.md`).
  Pre-order traversal; siblings ordered by view `position`.
- **`manifest.json`** is the first entry: every page path in tree order plus
  its title. This is what lets import restore sibling order — folder layout
  alone cannot carry it.

  ```json
  {
    "version": 1,
    "generator": "mica",
    "pages": [
      {"path": "Guide.md", "title": "Guide"},
      {"path": "Guide/Setup.md", "title": "Setup"}
    ]
  }
  ```

- **Images** are de-duplicated globally (by object key) into a root
  `assets/` folder, referenced with the right relative depth
  (`../assets/x.png` from `Guide/Setup.md`). Original filenames are kept,
  sanitized by `safe_file_name` (unicode letters/digits and `-_.` kept,
  other runs collapsed to `_`) and uniqued with `-2`, `-3` suffixes.
- **Page content** is `# <title>\n\n<body>`; the body comes from
  `export_markdown_with_assets` (`crates/md-core/src/compat.rs`, re-exported by
  `crates/markdown`), which
  prefers the bundled asset path for an image, then its name, then its URL.
  Images that were never re-hosted (external links) stay standard
  `![alt](https://…)` markdown.

  The title goes AFTER any front matter (`with_page_title`) — a heading above it
  would turn the opening `---` into a thematic break and the properties into
  plain text. It is taken from the DOCUMENT (`root.data['title']`) when it has
  one and from the view name otherwise; see `docs/features/page-title-plan.md`.
  Import takes the same line back off when the manifest says
  `generator: "mica"`, which is what keeps export→import stable.
  When the body already opens with a heading of exactly the title, at any
  level (`## <title>` typed by the author), no `# <title>` is added — the
  author's heading stands in for it and survives the round trip (2026-10-30;
  before that such pages exported the title twice).

  > ⚠️ This line was **false** from some unrecorded date until 2026-08-27: the
  > export wrote the body verbatim and the name lived only in the file name +
  > `manifest.json`. It misled a reader into planning around a behaviour that
  > did not exist — together with a matching stale comment in `import.rs` that
  > contradicted the real rule 100 lines below itself. It is true again as of
  > the change above. If you are about to trust this paragraph for anything
  > load-bearing, export a workspace and look; that is what finally settled it.
- **ZIP writer** (`crates/interchange/src/zip/writer.rs`): STORE-only (markdown and
  already-compressed images don't benefit from deflate), UTF-8 name flag
  (0x0800) set so CJK names survive.

Naming collisions among siblings are resolved by `unique_zip_path`
(`Page.md`, `Page-2.md`). Path segments go through `safe_segment`, which
also folds away dot-segments: a page or folder named `.hidden`, `.` or `..`
exports as its non-hidden spelling (`hidden`, `untitled`) — the importer
treats any dot-segment as junk, so emitting one would lose the page's body
on the way back in (issue #93). Display names still ride on the manifest
`title`, so nothing user-visible changes.

## Import pipeline (server-side)

All three client entry points (ZIP / loose files / folder) end up as one
archive upload; the engine (`crates/interchange/src/import.rs`) normalizes
(`normalize.rs`: peel wrappers, drop OS junk, expand nested `Part-N.zip`)
and plans; the executor (`crates/api-server/src/routes/import.rs`) then:

1. **Reads `manifest.json`** if present and orders pages (`order.rs`):
   manifest order first (restores sibling order — view `position` is
   UUIDv7, so creation order *is* sibling order), then unknown files
   parents-first + natural-sorted (`2 < 10`, digit runs compared
   numerically).
2. **Walks each page's folder chain.** Every directory becomes a **folder**
   page, so hand-organized trees keep their hierarchy. Every page's view id is
   pre-generated, so links can target pages created later (forward references).

   A directory that also has a same-named `<folder>.md` next to it is a
   **page with subpages** — Notion's native shape, and one Mica has no node
   for (folders contain, pages are leaves). It **splits**: the folder keeps the
   name and the children, and the `.md`'s body moves into a same-named leaf
   page inside that folder. A parent with no body of its own stays a bare
   folder — no empty page is left behind — and links pointing at it resolve to
   whichever node survived. Nothing is lost; the body just sits one level
   deeper. (This used to map the folder onto the `.md` page itself, which
   produced page-under-page trees the rest of Mica cannot represent.)
3. **Resolves image references** per page with `resolve_ref`: relative to
   the md's own folder first, then the archive root; `./`, `../` chains and
   percent-encoded names all work. Matching files are uploaded **once each**
   straight to S3 (deduped again by sha256 object keys) and the block is
   rewired to Mica's `{file_id, name}` image form. **External `http(s)` URLs are
   re-hosted too** — server-side, best-effort, gated on `rehost_external` (the
   client mirrors its "转存网络图片" toggle): the server fetches and stores them
   the same way `files/import-url` does, so imported images can't rot. A host
   this server can't reach (CN routing to medium/imgur/…) just keeps its link,
   and the client's per-image re-host stays the fallback for those. Dedup by url
   within one import, so a link shared across pages is fetched once.
4. **Restores the title, and takes the body verbatim.** A page's name is still a
   property of the page rather than a line inside it — it just travels *inside
   the document* now (`root.data['title']`), not only in the `views.name` column
   beside it. So on import the name goes onto the document's root block
   (`mica_markdown::set_document_title`, folded into the seed, so a 400-page
   archive still costs zero extra document writes), and the `# {name}` our own
   export wrote into the text comes back off.

   〔**This reverses the rule that used to be documented here** — "the export
   writes no `# {name}` and the import harvests none". Since 2026-08-27 the
   export DOES write it: the name was the one thing a page lost the moment its
   text left Mica. `docs/features/page-title-plan.md` has the argument, §7 the list of
   what it overturns.〕

   The pairing is what matters: `with_page_title` on the way out and
   `strip_page_title` on the way in (both in `mica_markdown`, side by side,
   sharing one heading predicate and the parser's own front-matter split) remove
   exactly each other, so export→import→export is byte-stable (CLAUDE.md #4) and
   a cycle never stacks a second heading. The title is looked for **after any
   front matter**, because that is where the writer puts it.
   `a_mica_export_survives_import_and_re_export_byte_for_byte` and
   `names_the_file_name_cannot_carry_survive_export_then_import`
   (`interchange/src/import.rs`) walk all of it.

   A document in our own archive takes its **name from the manifest `title`**,
   exactly like a folder — not from the file name, which `safe_segment` and the
   sibling `-2` suffix rewrite (`Meeting notes` → `Meeting_notes.md`). Reading
   the file name renamed such pages on every round trip, and the renamed page
   then no longer matched its own `# Meeting notes`, which stayed in the body.
   (Fixed 2026-10-21, review P1-5.) Notion and foreign archives still take the
   file name, extension removed in any case (`.md`/`.MD`/`.Md`).

   Stripping happens for **our own archives** (manifest `generator: mica`) and
   for **Notion archives** — Notion puts the title in the file name *and* repeats
   it as the body's first `# H1` (hence the "remove duplicate title" step in
   every third-party Notion importer). A foreign archive is NOT stripped: its
   leading heading is the author's content. The match is exact against the name
   in both cases, so a heading that merely happens to lead the page survives.

### Archive normalization (`normalize.rs`)

- `normalize_entries` — drops `__MACOSX/`, `Thumbs.db` and **any path with
  a dot-segment** (`.obsidian/`, `.git/`, `.trash/`, `.DS_Store`, AppleDouble
  `._*` — an md inside a dot-folder must not become a page); then repeatedly
  peels a single top-level folder when no file sits beside it (zipped-folder
  habit, macOS Finder archives, Notion's `Export-<id>/` shell). Mica exports
  are never peeled: `manifest.json` always sits at the root.
- Non-`.md` files are never imported as content: they only sit in a lookup
  table and are uploaded when an image block references them by relative
  path. Unreferenced files are dropped. The client folder picker
  pre-filters to md/image/json extensions so huge unrelated files are never
  read from disk.
- `expand_nested_zips` — unpacks archives nested one level deep (Notion's
  whole-workspace exports ship `Part-N.zip` inside the outer ZIP). When two
  inner archives (or an inner archive and the outer one) carry the SAME
  relative path with DIFFERENT bytes, each conflicting inner archive's tree is
  re-rooted under a `Part-N/` prefix chosen uniquely against all existing path
  roots (suffixing `-2`, `-3`, etc. when needed), so neither another archive nor
  the chosen prefix can overwrite existing pages or assets (issue #143).
  Identical bytes at a shared path may still merge into one stored object.

### ZIP reader capabilities

`zip/reader.rs` is central-directory-driven and handles what real-world
tools produce:

| Feature | Why it matters |
|---|---|
| STORE + DEFLATE | Mica exports are STORE; everything else (zip CLI, Explorer, Finder, Notion) is DEFLATE. Inflater: `zip/inflate.rs`, RFC 1951, puff.c-style |
| data descriptors (flag bit 3) | streamed writers leave local sizes zero; central dir has the truth |
| ZIP64 markers | server-generated archives (Notion) write `0xffffffff` sizes/offsets with the real values in the `0x0001` extra and the zip64 EOCD |
| entry-name encodings | precedence: UTF-8 flag → Info-ZIP Unicode Path extra (0x7075) → strict UTF-8 → **GBK** (`zip/names.rs`, generated cp936 table) — Windows Explorer on a CJK locale sets no flag. GBK pairs that masquerade as valid UTF-8 are caught by rejecting decodes landing in U+0180–U+03FF when GBK decodes cleanly |
| CRC-32 verification | STORE and DEFLATE output is checked against the central-directory CRC (or local-header CRC in the fallback). `read_zip`, `expand_nested_zips`, and `plan_import` return `Result<_, ZipReadError>`; a CRC mismatch names the bad entry and propagates from an inner Part archive too. The server import reports `import_corrupt_archive` before creating pages, rather than succeeding with healthy volumes only (issue #94). Unsupported methods and entries over the memory budget retain the existing skip policy |

## Notion adaptation (`notion.rs`)

Notion's "Markdown & CSV" export is itself a markdown ZIP, so it shares the
pipeline. Everything Notion-specific is isolated in one module and applied
only when **Notion mode** is on:

- forced by the "From Notion" menu entry, or
- auto-detected by `looks_like_notion_export`: at least half the md files (and
  ≥1) carry an ID suffix — a standard archive with one hash-named file is
  not mangled.

What the mode changes:

- `strip_notion_id` removes the trailing 32-hex or dashed-UUID ID from page
  titles, directory-page names and the workspace name.
- Folder↔page pairing happens on **ID-stripped** paths, so a `Doc <id-a>/`
  and its `Doc <id-b>.md` are recognized as one page-with-subpages and split
  once (step 2). Without this every such folder imported twice — an empty
  directory page plus a duplicate root page. Two distinct pages whose titles
  differ only by their IDs keep separate identities even when only one owns
  a child directory: document stems as well as directory paths claim the
  cleaned name (issue #151). Multiple directory or document claimants select
  raw-path identity; a lone page/directory pair with differing IDs still unites.

Not adapted (by design, for now): database CSVs are ignored.

## Page links

A link to a page is an ordinary Markdown link. Mica has no link scheme of its own.

| Where | The link to a page |
|---|---|
| Markdown read or written over MCP and REST, exported files | relative path: `[Setup](../Guide/Setup.md)` |
| Stored blocks, `.mica.json`, share pages | `/page/<viewId>`: renaming or moving a page breaks nothing |
| Copied to other programs, "Copy page link", pages in another workspace | `https://<host>/page/<viewId>`, which opens the page in a browser |

`mica_md::page_link` holds the rules; server and client both use them:

- **A path means exactly one page.** It is followed from the folder of the page it is
  written in, with `../`, percent-encoding and an optional `#heading`. There is no search
  by title. When two pages share one path, the link stays a path and leads nowhere; write
  the `https` address instead.
- **A path to a page that does not exist yet is kept as written** and connected as soon as
  there is a page at that path. Write replies list such links as `unresolved_links`.
- **Where links are connected.** The server does it in one place
  (`app_core::page_links`) after pages are written, created, renamed or moved. It cannot
  read end-to-end encrypted pages: the client connects the one that is open. The client
  also does it for local workspaces.
- `[[` in the editor opens a list of pages and inserts an ordinary link. `[[...]]` in
  Markdown is plain text.
- **Export** turns `/page/<id>` into the path within the archive. Links to pages outside
  of it get the page's address.
- **Import** gives every page its id before writing any, so links work in both
  directions. Links to files of the archive are connected, Notion's `Page%20<id>.md` and
  Obsidian's `[[Page]]`, `[[Folder/Page#Heading|label]]` included. Our own archives say
  exactly what the pages say, so `[[...]]` stays text there.

Older versions stored `mica://page/<id>`. Such links are still read, from stored pages,
old versions and old archives, and are stored in the new form. None are written.

Table cells resolve document reference definitions (`[ref]: /target`) through
the same document-level definitions as paragraphs; `encode_table_cell` receives
the parser's `ctx.defs`, so `[ref]` in a cell becomes the same link mark.

## Permanent image links

Import/export interacts with the image architecture
(`docs/architecture/architecture.md`): blocks store `file_id` + `name`, never URLs.
Copying content out of Mica emits permanent capability URLs
(`GET /api/workspaces/{ws}/files/{id}/blob` → 307 to a fresh presigned URL),
so pasted markdown keeps working outside Mica.

## Known limitations

- The archive is buffered in server memory during import (route body limit
  1 GiB); streaming ingestion is future work.
- Nested archives are expanded one level only.
- Non-UTF-8, non-GBK entry-name code pages (Shift-JIS, EUC-KR…) fall back to
  lossy UTF-8.
- Notion CSV databases don't become tables/pages yet.

## Tests

- Rust: `cargo test -p mica-interchange` — binary fixtures
  (`tests/fixtures/*.zip`, generated by Python zlib/zipfile) cover ZIP64,
  data descriptors, GBK names, the 0x7075 extra field, nested Part zips,
  wrapper peeling, Notion matching, ordering, ref resolution and full plan
  integration; `cargo test -p mica-api-server` covers the export side.
- E2E: import fixtures through `POST /workspaces/import`, export back, and
  verify order/links/image bytes round-trip.
