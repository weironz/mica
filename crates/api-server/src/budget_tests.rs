//! Request / SQL query budget regression tests.
//!
//! Guards critical high-traffic backend paths (`list_files`, `lookup_file_references`,
//! `batch_read`, `list_views`) against accidental N+1 query regressions by verifying
//! that batch SQL lookups use set-based `= ANY($...)` / `&&` array operators rather
//! than looping `sqlx::query` per item.

#[test]
fn files_list_and_reference_lookup_stay_within_constant_sql_budget() {
  let files_src = include_str!("routes/files.rs");
  let start = files_src
    .find("async fn lookup_file_references(")
    .expect("lookup_file_references exists");
  let end = files_src[start..]
    .find("pub async fn list_files(")
    .map(|i| start + i)
    .expect("list_files follows lookup_file_references");
  let body = &files_src[start..end];

  // Must use set-based `ANY($2)` / `&& $2` rather than a `for file_id in file_ids` SQL loop.
  assert!(
    body.contains("ANY($2)") && body.contains("&& $2"),
    "lookup_file_references must remain O(1) SQL queries via ANY/&& array operators"
  );
  let query_sites = body.matches("sqlx::query").count();
  assert!(
    query_sites <= 3,
    "lookup_file_references SQL site budget exceeded: got {query_sites} (max 3: 1 enc_mode + 1 e2ee branch + 1 plaintext branch)"
  );
}

#[test]
fn batch_read_documents_uses_single_query_store_helper() {
  let store_src = include_str!("../../app-core/src/store.rs");
  let start = store_src
    .find("pub async fn current_payloads_with_seq_in_workspace(")
    .expect("batch payload helper exists");
  let end = store_src[start..]
    .find("pub async fn current_payload_versioned(")
    .map(|i| start + i)
    .expect("end of batch payload helper");
  let body = &store_src[start..end];

  assert!(
    body.contains("ANY($2)"),
    "current_payloads_with_seq_in_workspace must batch via ANY($2)"
  );
  assert_eq!(
    body.matches("sqlx::query").count(),
    1,
    "batch read must execute exactly 1 SQL query regardless of document count"
  );
}
