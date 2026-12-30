//! Mica's import/export interchange engine — pure, I/O-free, dependency-free
//! (serde_json only, for the export manifest). Bytes and structures in,
//! plans and archive entries out; the api-server executes the side effects
//! (database writes, object storage). See docs/features/export-import.md.

pub mod board_svg;
pub mod export_tree;
pub mod import;
pub mod normalize;
pub mod notion;
pub mod order;
mod wiki_link;
pub mod zip;

pub use board_svg::{
  materialize_portable_boards, restore_embedded_boards_from_archive,
  restore_embedded_boards_in_markdown,
};

pub use export_tree::{
  ImageAsset, MANIFEST_VERSION, TreeExport, TreeNode, build_incremental_markdown_tree_zip,
  build_incremental_markdown_tree_zip_with_comments, build_markdown_only_tree_zip,
  build_markdown_tree_zip, markdown_tree_manifest, md_fingerprint, safe_segment, unique_asset_name,
};
pub use import::{
  ImportLinks, ImportMode, ImportPlan, NormalizedArchive, PagePlan, attach_uploaded_image,
  native_payload, normalize_archive, percent_decode, plan_import, plan_vault_import, resolve_ref,
  source_view_ids,
};
pub use normalize::{expand_nested_zips, normalize_entries};
pub use zip::{ZipEntry, ZipFileEntry, ZipStreamWriter, build_zip, read_zip};
