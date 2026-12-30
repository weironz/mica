//! Mica L2 headless client application core (zero UI / `nsh-*` dependencies):
//! - [`cache_origin`]: Account-scoped `#111` cloud cache origin keys
//! - [`claim`]: Account/workspace/document/sync generation guards
//! - [`net`]: Async HTTP `CloudConnector` (`ureq` on desktop, `fetch` on Web)
//! - [`page_edit`]: Merges edits made on a Markdown copy into the current page
//! - [`protocol`]: Single-source API endpoints & decoders over `mica-api-types`
//! - [`runtime`]: Headless client runtime shell
//! - [`search`]: Unified document + `mica-board` search & backlink graph
//! - [`storage`]: `VaultStore` SQLite / memory persistence & legacy store adoption
//! - [`tree`]: Page-tree ViewModel backed by `mica_core::tree_rules`
//! - [`web_idb`]: Web IndexedDB + Web Locks write-behind mirror for `mica-sync`
//! - [`web_runtime`]: Browser Fetch / `localStorage` / file-picker runtime helpers
//! - [`ws_transport`]: Cross-platform WebSocket transport (`tungstenite` / `web_sys::WebSocket`)

pub mod cache_origin;
pub mod claim;
pub mod doc_markdown;
pub mod doc_preview;
pub mod e2ee;
#[cfg(not(target_arch = "wasm32"))]
pub mod e2ee_keychain;
pub mod e2ee_net;
pub mod extension_packages;
pub mod i18n;
#[cfg(not(target_arch = "wasm32"))]
pub mod local_clipper;
pub mod net;
pub mod page_edit;
pub mod protocol;
pub mod runtime;
pub mod search;
pub mod storage;
pub mod tree;
pub mod typing_journal;
pub mod versions_net;
pub mod web_idb;
pub mod web_runtime;
pub mod workspace_board;
pub mod ws_transport;

pub use cache_origin::{
  CacheOriginError, cloud_cache_origin, is_account_scoped_cloud_origin, legacy_cloud_cache_origin,
  normalize_server_url, require_cloud_cache_origin,
};
pub use claim::{ClaimTracker, SessionClaim, WorldOrigin};
pub use doc_preview::{
  DocPreviewCache, DocThumbPreview, MAX_THUMB_BLOCKS, MAX_THUMB_CHARS, ThumbBlock,
  extract_doc_thumb_preview,
};
pub use e2ee::{
  E2eeClientError, E2eeKeyManager, E2eeVaultBridge, IdentityPlan, KeyPersistence,
  MemoryKeyPersistence, RotationRecipients,
};
pub use mica_plugin_protocol as plugins;
pub use net::{
  CloneViewReport, CloudSearchResult, TransferViewsReport, TransferViewsRequest, UploadedFile,
  build_avatar_url, build_file_blob_url, download_url_bytes, parse_mica_blob_link, sha256_hex,
};
pub use protocol::ApiEndpoints;
pub use runtime::MicaClientRuntime;
pub use search::{
  BacklinkEdge, SearchHit, build_backlink_graph, extract_document_search_text,
  search_cached_documents,
};
pub use storage::VaultSearchHit;
pub use tree::{PageTreeModel, TreeRow, TreeSortMode, TreeSortOrder};
