//! Real-PostgreSQL integration tests for migration `0043_e2ee_workspaces.sql`,
//! E2EE DB triggers, workspace SQL projections, atomic CAS compaction, and
//! fail-closed E2EE Blob GC watermarks.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mica_api_types::{Workspace, e2ee::E2eeCompactRequest};
use mica_crypto::{RecoveryCode, RecoveryKdfParams, WorkspaceMasterKey, wrap_wmk_with_recovery};
use uuid::Uuid;

use super::{CompactOutcome, execute_e2ee_compaction};
use crate::blob_gc::referenced_file_ids_for_test;
use crate::routes::workspaces::LIST_WORKSPACES_SQL;

async fn setup_user(db: &sqlx::PgPool) -> Uuid {
  let user_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO users(id, email, display_name, password_hash) VALUES($1, $2, 'E2EE Owner', 'x')",
  )
  .bind(user_id)
  .bind(format!("{user_id}@e2ee.test"))
  .execute(db)
  .await
  .unwrap();
  user_id
}

async fn setup_e2ee_workspace(db: &sqlx::PgPool, owner_id: Uuid) -> (Uuid, WorkspaceMasterKey) {
  let ws_id = Uuid::new_v4();
  let wmk = WorkspaceMasterKey::generate();
  let code = RecoveryCode::generate();
  let kdf = RecoveryKdfParams::fast_for_test();
  let kcv = wmk.kcv(ws_id);
  let enc_name = wmk.encrypt_workspace_name(ws_id, 1, "机密库").unwrap();
  let wrap = wrap_wmk_with_recovery(&wmk, ws_id, 1, &code, &kdf).unwrap();
  let kdf_json = serde_json::to_value(&kdf).unwrap();

  sqlx::query(
    r#"
      INSERT INTO workspaces (
        id, name, owner_id, encryption_mode, e2ee_key_epoch,
        e2ee_kcv, e2ee_recovery_wrap, e2ee_recovery_kdf, encrypted_name, e2ee_allow_web_unlock
      )
      VALUES ($1, '', $2, 'e2ee_v1', 1, $3, $4, $5, $6, true)
    "#,
  )
  .bind(ws_id)
  .bind(owner_id)
  .bind(kcv.as_slice())
  .bind(&wrap)
  .bind(&kdf_json)
  .bind(&enc_name)
  .execute(db)
  .await
  .unwrap();

  sqlx::query(
    "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, 'owner', '0000000010')",
  )
  .bind(ws_id)
  .bind(owner_id)
  .execute(db)
  .await
  .unwrap();

  (ws_id, wmk)
}

#[tokio::test]
async fn e2ee_pg_migration_0043_triggers_and_projections_enforce_invariants() {
  let Some(url) = mica_infra::test_database_url() else {
    return;
  };
  let db = sqlx::PgPool::connect(&url).await.unwrap();
  mica_infra::run_migrations(&db).await.unwrap();

  let owner = setup_user(&db).await;
  let other_user = setup_user(&db).await;
  let (e2ee_ws, wmk) = setup_e2ee_workspace(&db, owner).await;

  // Plaintext workspace alongside E2EE workspace to verify zero JSON/SQL drift.
  let plain_ws = Uuid::new_v4();
  sqlx::query("INSERT INTO workspaces(id, name, owner_id) VALUES($1, 'Plain WS', $2)")
    .bind(plain_ws)
    .bind(owner)
    .execute(&db)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, 'owner', '0000000020')",
  )
  .bind(plain_ws)
  .bind(owner)
  .execute(&db)
  .await
  .unwrap();

  // 1. LIST_WORKSPACES_SQL keeps plaintext E2EE fields None and projects E2EE fields cleanly.
  let listed = sqlx::query_as::<_, Workspace>(LIST_WORKSPACES_SQL)
    .bind(owner)
    .fetch_all(&db)
    .await
    .unwrap();
  let listed_plain = listed.iter().find(|w| w.id == plain_ws).unwrap();
  assert!(!listed_plain.is_encrypted());
  assert_eq!(listed_plain.encryption_mode, None);
  assert_eq!(listed_plain.e2ee_key_epoch, None);
  assert_eq!(listed_plain.encrypted_name, None);
  assert_eq!(listed_plain.e2ee_allow_web_unlock, None);

  let listed_e2ee = listed.iter().find(|w| w.id == e2ee_ws).unwrap();
  assert!(listed_e2ee.is_encrypted());
  assert_eq!(listed_e2ee.e2ee_key_epoch, Some(1));
  assert_eq!(listed_e2ee.e2ee_allow_web_unlock, Some(true));
  let enc_name_b64 = listed_e2ee.encrypted_name.as_deref().unwrap();
  assert!(
    !enc_name_b64.contains('\n'),
    "base64 projection must not contain Postgres wrap newlines"
  );
  let dec_name = wmk
    .decrypt_workspace_name(e2ee_ws, 1, &STANDARD.decode(enc_name_b64).unwrap())
    .unwrap();
  assert_eq!(dec_name, "机密库");

  // 2. encryption_mode is immutable once created.
  let mode_flip = sqlx::query("UPDATE workspaces SET encryption_mode = 'none' WHERE id = $1")
    .bind(e2ee_ws)
    .execute(&db)
    .await;
  assert!(
    mode_flip.is_err(),
    "workspaces_freeze_encryption_mode must reject mode downgrade"
  );

  // 3. Phase 3 multi-member collaboration: adding a collaborator & invitation succeeds,
  //    while removing a collaborator deletes their key wraps and flags rotation_required.
  sqlx::query(
    "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, 'editor', '0000000010')",
  )
  .bind(e2ee_ws)
  .bind(other_user)
  .execute(&db)
  .await
  .expect("Phase 3 migration 0044 allows multi-member e2ee workspaces");

  // 4. Plaintext board is STILL rejected by DB triggers.

  let board = sqlx::query("INSERT INTO workspace_boards(workspace_id, yrs_state) VALUES($1, $2)")
    .bind(e2ee_ws)
    .bind(b"raw".as_slice())
    .execute(&db)
    .await;
  assert!(board.is_err(), "trg_no_plaintext_board_in_e2ee must reject");

  // 5. views.encrypted_meta trigger: required for e2ee_v1 (and auto-scrubs name/icon), forbidden for plaintext.
  let doc_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO documents(id, workspace_id, root_block_id, created_by) VALUES($1, $2, 'root', $3)",
  )
  .bind(doc_id)
  .bind(e2ee_ws)
  .bind(owner)
  .execute(&db)
  .await
  .unwrap();

  let missing_meta = sqlx::query(
    "INSERT INTO views(id, workspace_id, object_id, object_type, name, position, created_by) VALUES($1, $2, $3, 'document', 'Leak', 'a0', $4)",
  )
  .bind(Uuid::new_v4())
  .bind(e2ee_ws)
  .bind(doc_id)
  .bind(owner)
  .execute(&db)
  .await;
  assert!(
    missing_meta.is_err(),
    "e2ee view without encrypted_meta must fail"
  );

  let view_id = Uuid::new_v4();
  let meta_ct = wmk
    .encrypt_view_meta(
      e2ee_ws,
      view_id,
      1,
      &mica_crypto::EncryptedViewMeta {
        name: "绝密文档".into(),
        icon: Some("🔒".into()),
      },
    )
    .unwrap();
  let (stored_name, stored_icon): (String, Option<String>) = sqlx::query_as(
    r#"
      INSERT INTO views(id, workspace_id, object_id, object_type, name, icon, position, created_by, encrypted_meta)
      VALUES($1, $2, $3, 'document', 'ShouldBeScrubbed', 'X', 'a0', $4, $5)
      RETURNING name, icon
    "#,
  )
  .bind(view_id)
  .bind(e2ee_ws)
  .bind(doc_id)
  .bind(owner)
  .bind(&meta_ct)
  .fetch_one(&db)
  .await
  .unwrap();
  assert_eq!(stored_name, "");
  assert_eq!(stored_icon, None);

  // Plaintext workspace view with encrypted_meta must fail.
  let plain_with_meta = sqlx::query(
    "INSERT INTO views(id, workspace_id, object_id, object_type, name, position, created_by, encrypted_meta) VALUES($1, $2, $1, 'folder', 'F', 'a0', $3, $4)",
  )
  .bind(Uuid::new_v4())
  .bind(plain_ws)
  .bind(owner)
  .bind(&meta_ct)
  .execute(&db)
  .await;
  assert!(plain_with_meta.is_err());

  // 6. Plaintext document_yrs_base, workspace_updates & document_shares are rejected in e2ee_v1.
  let yrs_base = sqlx::query(
    "INSERT INTO document_yrs_base(document_id, yrs_state, content_text) VALUES($1, $2, 'plain')",
  )
  .bind(doc_id)
  .bind(b"raw".as_slice())
  .execute(&db)
  .await;
  assert!(
    yrs_base.is_err(),
    "trg_no_plaintext_base_in_e2ee must reject"
  );

  let share = sqlx::query(
    "INSERT INTO document_shares(workspace_id, document_id, token, created_by) VALUES($1, $2, 'tok-e2ee-test', $3)",
  )
  .bind(e2ee_ws)
  .bind(doc_id)
  .bind(owner)
  .execute(&db)
  .await;
  assert!(share.is_err(), "trg_no_shares_in_e2ee must reject");

  // Cleanup
  sqlx::query("DELETE FROM workspaces WHERE id = ANY($1)")
    .bind(&[e2ee_ws, plain_ws][..])
    .execute(&db)
    .await
    .unwrap();
  sqlx::query("DELETE FROM users WHERE id = ANY($1)")
    .bind(&[owner, other_user][..])
    .execute(&db)
    .await
    .unwrap();
}

#[tokio::test]
async fn e2ee_pg_cas_compaction_preserves_concurrent_file_refs_and_blob_gc_fails_closed() {
  let Some(url) = mica_infra::test_database_url() else {
    return;
  };
  let db = sqlx::PgPool::connect(&url).await.unwrap();
  mica_infra::run_migrations(&db).await.unwrap();

  let owner = setup_user(&db).await;
  let (ws_id, wmk) = setup_e2ee_workspace(&db, owner).await;
  let doc_id = Uuid::new_v4();
  let view_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO documents(id, workspace_id, root_block_id, created_by) VALUES($1, $2, 'root', $3)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(owner)
  .execute(&db)
  .await
  .unwrap();

  let meta_ct = wmk
    .encrypt_view_meta(
      ws_id,
      view_id,
      1,
      &mica_crypto::EncryptedViewMeta {
        name: "附件文档".into(),
        icon: None,
      },
    )
    .unwrap();
  sqlx::query(
    "INSERT INTO views(id, workspace_id, object_id, object_type, name, position, created_by, encrypted_meta) VALUES($1, $2, $3, 'document', '', 'a0', $4, $5)",
  )
  .bind(view_id)
  .bind(ws_id)
  .bind(doc_id)
  .bind(owner)
  .bind(&meta_ct)
  .execute(&db)
  .await
  .unwrap();

  // Register 3 encrypted files: file_a (in rid1 & snapshot), file_b (concurrent rid2 > compact), file_c (in named version).
  let mut file_ids = Vec::new();
  for idx in 0..3 {
    let fid = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO files(id, workspace_id, uploaded_by, object_key, original_name, mime_type, byte_size, is_encrypted, chunk_size) VALUES($1, $2, $3, $4, 'blob.mcef', 'application/octet-stream', 1024, true, 65536)",
    )
    .bind(fid)
    .bind(ws_id)
    .bind(owner)
    .bind(format!("workspaces/{ws_id}/e2ee-test-{idx}-{fid}"))
    .execute(&db)
    .await
    .unwrap();
    file_ids.push(fid);
  }
  let (file_a, file_b, file_c) = (file_ids[0], file_ids[1], file_ids[2]);

  // Insert rid1 (file_a) and rid2 (file_b).
  let ct1 = wmk
    .encrypt_doc_update(ws_id, doc_id, 1, Uuid::new_v4(), b"u1")
    .unwrap();
  let rid1: i64 = sqlx::query_scalar(
    "INSERT INTO e2ee_document_updates(workspace_id, document_id, actor_id, key_epoch, client_op_id, ciphertext, byte_size) VALUES($1,$2,$3,1,$4,$5,$6) RETURNING rid",
  )
  .bind(ws_id)
  .bind(doc_id)
  .bind(owner)
  .bind(Uuid::new_v4())
  .bind(&ct1)
  .bind(ct1.len() as i32)
  .fetch_one(&db)
  .await
  .unwrap();

  let ct2 = wmk
    .encrypt_doc_update(ws_id, doc_id, 1, Uuid::new_v4(), b"u2")
    .unwrap();
  let rid2: i64 = sqlx::query_scalar(
    "INSERT INTO e2ee_document_updates(workspace_id, document_id, actor_id, key_epoch, client_op_id, ciphertext, byte_size) VALUES($1,$2,$3,1,$4,$5,$6) RETURNING rid",
  )
  .bind(ws_id)
  .bind(doc_id)
  .bind(owner)
  .bind(Uuid::new_v4())
  .bind(&ct2)
  .bind(ct2.len() as i32)
  .fetch_one(&db)
  .await
  .unwrap();

  sqlx::query("INSERT INTO e2ee_document_file_refs(workspace_id, document_id, file_id, declared_at_rid) VALUES($1,$2,$3,$4), ($1,$2,$5,$6)")
    .bind(ws_id)
    .bind(doc_id)
    .bind(file_a)
    .bind(rid1)
    .bind(file_b)
    .bind(rid2)
    .execute(&db)
    .await
    .unwrap();

  sqlx::query("INSERT INTO e2ee_document_ref_watermarks(document_id, workspace_id, declared_up_to_rid, full_reconciled_rid) VALUES($1,$2,$3,0)")
    .bind(doc_id)
    .bind(ws_id)
    .bind(rid2)
    .execute(&db)
    .await
    .unwrap();

  // Named version referencing file_c.
  let ver_ct = wmk
    .encrypt_doc_version(ws_id, doc_id, Uuid::new_v4(), 1, b"v1")
    .unwrap();
  sqlx::query("INSERT INTO e2ee_document_versions(workspace_id, document_id, key_epoch, is_named, ciphertext, referenced_file_ids, created_by) VALUES($1,$2,1,true,$3,$4,$5)")
    .bind(ws_id)
    .bind(doc_id)
    .bind(&ver_ct)
    .bind(&[file_c][..])
    .bind(owner)
    .execute(&db)
    .await
    .unwrap();

  // Compact up to rid1 (only knowing file_a): rid1 pruned, rid2 kept, AND file_b (declared_at_rid=rid2 > rid1) MUST survive!
  let snap_ct = wmk
    .encrypt_doc_snapshot(ws_id, doc_id, 1, rid1, 1, b"snap1")
    .unwrap();
  let compact_req = E2eeCompactRequest {
    key_epoch: 1,
    expected_snapshot_gen: 0,
    compacted_up_to_rid: rid1,
    ciphertext_b64: STANDARD.encode(&snap_ct),
    referenced_file_ids: vec![file_a],
  };
  let outcome = execute_e2ee_compaction(&db, ws_id, doc_id, 1, &compact_req)
    .await
    .unwrap();
  match outcome {
    CompactOutcome::Ok {
      snapshot_gen,
      base_rid,
      pruned_rows,
    } => {
      assert_eq!(snapshot_gen, 1);
      assert_eq!(base_rid, rid1);
      assert_eq!(pruned_rows, 1);
    }
    CompactOutcome::Conflict { .. } => panic!("expected first compaction to succeed"),
  }

  // Replaying with stale expected_snapshot_gen=0 must return Conflict!
  let stale = execute_e2ee_compaction(&db, ws_id, doc_id, 1, &compact_req)
    .await
    .unwrap();
  assert!(matches!(
    stale,
    CompactOutcome::Conflict {
      current_snapshot_gen: 1,
      ..
    }
  ));

  // Blob GC on healthy watermark must include file_a, concurrent file_b, AND named-version file_c!
  let refs = referenced_file_ids_for_test(&db, ws_id)
    .await
    .expect("complete watermark must yield Some(refs)");
  assert!(refs.contains(&file_a.to_string()));
  assert!(refs.contains(&file_b.to_string()));
  assert!(refs.contains(&file_c.to_string()));

  // Inserting an undeclared update rid3 > watermark.declared_up_to_rid MUST trigger fail-closed None!
  let ct3 = wmk
    .encrypt_doc_update(ws_id, doc_id, 1, Uuid::new_v4(), b"u3")
    .unwrap();
  sqlx::query("INSERT INTO e2ee_document_updates(workspace_id, document_id, actor_id, key_epoch, client_op_id, ciphertext, byte_size) VALUES($1,$2,$3,1,$4,$5,$6)")
    .bind(ws_id)
    .bind(doc_id)
    .bind(owner)
    .bind(Uuid::new_v4())
    .bind(&ct3)
    .bind(ct3.len() as i32)
    .execute(&db)
    .await
    .unwrap();

  assert!(
    referenced_file_ids_for_test(&db, ws_id).await.is_none(),
    "undeclared update beyond watermark MUST fail closed and skip workspace"
  );

  // Cleanup
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&db)
    .await
    .unwrap();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(owner)
    .execute(&db)
    .await
    .unwrap();
}

#[tokio::test]
async fn e2ee_pg_migration_0044_multi_member_wraps_and_removal_rotation_trigger() {
  use mica_crypto::{MemberIdentityKeypair, prepare_epoch_rotation, wrap_wmk_for_member};

  let Some(url) = mica_infra::test_database_url() else {
    return;
  };
  let db = sqlx::PgPool::connect(&url).await.unwrap();
  mica_infra::run_migrations(&db).await.unwrap();

  let owner = setup_user(&db).await;
  let bob = setup_user(&db).await;
  let charlie = setup_user(&db).await;
  let (ws_id, wmk1) = setup_e2ee_workspace(&db, owner).await;

  let bob_kp = MemberIdentityKeypair::generate();
  let charlie_kp = MemberIdentityKeypair::generate();

  for (uid, kp) in [(bob, &bob_kp), (charlie, &charlie_kp)] {
    sqlx::query(
      "INSERT INTO workspace_members(workspace_id, user_id, role, position) VALUES($1, $2, 'editor', '0000000020')",
    )
    .bind(ws_id)
    .bind(uid)
    .execute(&db)
    .await
    .unwrap();

    sqlx::query(
      "INSERT INTO user_e2ee_identities(user_id, pk_x25519, pk_mlkem) VALUES($1, $2, $3)",
    )
    .bind(uid)
    .bind(&kp.public_bundle().pk_x25519)
    .bind(&kp.public_bundle().pk_mlkem768)
    .execute(&db)
    .await
    .unwrap();

    let wrap = wrap_wmk_for_member(ws_id, uid, 1, &wmk1, kp.public_bundle()).unwrap();
    sqlx::query(
      r#"
        INSERT INTO e2ee_member_key_wraps(
          workspace_id, user_id, key_epoch, granter_user_id,
          ephemeral_pk_x25519, ct_kem, wrapped_wmk
        ) VALUES($1, $2, 1, $3, $4, $5, $6)
      "#,
    )
    .bind(ws_id)
    .bind(uid)
    .bind(owner)
    .bind(&wrap.ephemeral_pk_x25519)
    .bind(&wrap.ct_mlkem768)
    .bind(&wrap.wrapped_wmk)
    .execute(&db)
    .await
    .unwrap();
  }

  // Removing Charlie automatically purges Charlie's key wraps and flags rotation_required = true!
  sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2")
    .bind(ws_id)
    .bind(charlie)
    .execute(&db)
    .await
    .unwrap();

  let charlie_wraps: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM e2ee_member_key_wraps WHERE workspace_id = $1 AND user_id = $2",
  )
  .bind(ws_id)
  .bind(charlie)
  .fetch_one(&db)
  .await
  .unwrap();
  assert_eq!(charlie_wraps, 0, "removed member's wraps must be purged");

  let rot_req: bool =
    sqlx::query_scalar("SELECT e2ee_rotation_required FROM workspaces WHERE id = $1")
      .bind(ws_id)
      .fetch_one(&db)
      .await
      .unwrap();
  assert!(
    rot_req,
    "removing a member from an e2ee_v1 workspace must set e2ee_rotation_required = true"
  );

  // Rotate epoch to 2 for Bob only and clear rotation_required!
  let rot = prepare_epoch_rotation(
    ws_id,
    2,
    "机密库-Epoch2",
    &RecoveryCode::generate(),
    RecoveryKdfParams::fast_for_test(),
    &[(bob, bob_kp.public_bundle().clone())],
  )
  .unwrap();
  sqlx::query(
    r#"
      UPDATE workspaces
      SET e2ee_key_epoch = 2,
          e2ee_kcv = $2,
          encrypted_name = $3,
          e2ee_recovery_wrap = $4,
          e2ee_recovery_kdf = $5,
          e2ee_rotation_required = false
      WHERE id = $1
    "#,
  )
  .bind(ws_id)
  .bind(rot.new_kcv.as_slice())
  .bind(&rot.new_encrypted_name)
  .bind(&rot.new_recovery_wrap)
  .bind(serde_json::to_value(&rot.new_recovery_kdf).unwrap())
  .execute(&db)
  .await
  .unwrap();

  let bob_wrap2 = &rot.member_wraps[0].1;
  sqlx::query(
    r#"
      INSERT INTO e2ee_member_key_wraps(
        workspace_id, user_id, key_epoch, granter_user_id,
        ephemeral_pk_x25519, ct_kem, wrapped_wmk
      ) VALUES($1, $2, 2, $3, $4, $5, $6)
    "#,
  )
  .bind(ws_id)
  .bind(bob)
  .bind(owner)
  .bind(&bob_wrap2.ephemeral_pk_x25519)
  .bind(&bob_wrap2.ct_mlkem768)
  .bind(&bob_wrap2.wrapped_wmk)
  .execute(&db)
  .await
  .unwrap();

  let (epoch_after, rot_after): (i32, bool) =
    sqlx::query_as("SELECT e2ee_key_epoch, e2ee_rotation_required FROM workspaces WHERE id = $1")
      .bind(ws_id)
      .fetch_one(&db)
      .await
      .unwrap();
  assert_eq!(epoch_after, 2);
  assert!(!rot_after);

  // Cleanup
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&db)
    .await
    .unwrap();
  for uid in [owner, bob, charlie] {
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(uid)
      .execute(&db)
      .await
      .unwrap();
  }
}
