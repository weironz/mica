use super::{
  InsertPage, ensure_parent_accepts_children, insert_page_tx, lock_workspace_tree,
  new_root_block_id, normalize_view_name, permissions_for_role, reject_mangled_latex,
};
use axum::{
  Json,
  extract::{Path, State},
  http::HeaderMap,
};
use mica_api_types::page_creation::{CreateOutcome, CreateRequest};
use mica_app_core::AppState;
use mica_infra::{ApiError, ApiResult};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

pub async fn create_for_extension(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(ws): Path<Uuid>,
  Json(request): Json<CreateRequest>,
) -> ApiResult<Json<CreateOutcome>> {
  let user = crate::routes::auth::user_id_from_headers(&state, &headers).await?;
  create(&state.db, user, ws, &request).await.map(Json)
}

pub(super) async fn create(
  db: &PgPool,
  user: Uuid,
  ws: Uuid,
  request: &CreateRequest,
) -> ApiResult<CreateOutcome> {
  if request.expected_user != user {
    return Err(ApiError::Forbidden);
  }
  let page = &request.page;
  page.validate().map_err(ApiError::BadRequest)?;
  let title = normalize_view_name(&page.title)?;
  reject_mangled_latex(&page.markdown)?;
  let bytes = serde_json::to_vec(request).map_err(|e| ApiError::Internal(e.to_string()))?;
  let digest: String = Sha256::digest(&bytes)
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect();
  let mut tx = db.begin().await?;
  let role: Option<String> = sqlx::query_scalar(
    "SELECT role::text FROM workspace_members WHERE workspace_id=$1 AND user_id=$2 FOR SHARE",
  )
  .bind(ws)
  .bind(user)
  .fetch_optional(&mut *tx)
  .await?;
  if !permissions_for_role(&role.ok_or(ApiError::NotFound)?).can_write {
    return Err(ApiError::Forbidden);
  }
  lock_workspace_tree(&mut tx, ws).await?;
  if let Some(parent) = page.folder {
    ensure_parent_accepts_children(&mut *tx, ws, parent).await?;
    // Share-lock all affected ancestors against concurrent trash or removal,
    // while the workspace lock serializes reparenting.
    let chain: Vec<(Uuid, Option<Uuid>, bool, String)> = sqlx::query_as(
      "WITH RECURSIVE chain(id,parent) AS (
         SELECT id,parent_view_id FROM views WHERE id=$1 AND workspace_id=$2
         UNION
         SELECT v.id,v.parent_view_id FROM views v JOIN chain c ON v.id=c.parent
         WHERE v.workspace_id=$2
       )
       SELECT v.id,v.parent_view_id,v.is_deleted,v.object_type::text
       FROM chain c JOIN views v ON v.id=c.id ORDER BY v.id FOR SHARE OF v",
    )
    .bind(parent)
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    let reaches_root = chain.iter().any(|(_, parent, _, _)| parent.is_none());
    if !reaches_root
      || chain
        .iter()
        .any(|(_, _, deleted, kind)| *deleted || kind != "folder")
    {
      return Err(ApiError::NotFound);
    }
    if request
      .granted_folder
      .is_some_and(|root| !chain.iter().any(|r| r.0 == root))
    {
      return Err(ApiError::Forbidden);
    }
  } else if request.granted_folder.is_some() {
    return Err(ApiError::Forbidden);
  }
  let prior: Option<(String, Uuid, Uuid)> = sqlx::query_as(
    "SELECT request_sha256,view_id,document_id FROM plugin_page_creations
     WHERE workspace_id=$1 AND user_id=$2 AND operation_id=$3",
  )
  .bind(ws)
  .bind(user)
  .bind(page.operation)
  .fetch_optional(&mut *tx)
  .await?;
  if let Some((prev, view_id, document_id)) = prior {
    if prev != digest {
      return Err(ApiError::BadRequest("同一次创建的内容发生变化".into()));
    }
    // An acknowledged page later trashed or moved must not be resurrected or
    // disclosed by replaying its old operation ID.
    let alive: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM views WHERE id=$1 AND workspace_id=$2 AND object_id=$3
       AND parent_view_id IS NOT DISTINCT FROM $4 AND NOT is_deleted)",
    )
    .bind(view_id)
    .bind(ws)
    .bind(document_id)
    .bind(page.folder)
    .fetch_one(&mut *tx)
    .await?;
    if !alive {
      return Err(ApiError::NotFound);
    }
    return Ok(CreateOutcome {
      view_id,
      document_id,
    });
  }
  let mut seed = mica_md::compat::import_markdown(&page.markdown, &new_root_block_id());
  super::export::rewire_blob_hrefs(&mut seed.blocks, ws);
  let (document, view) = insert_page_tx(
    &mut tx,
    ws,
    user,
    InsertPage {
      view_id: None,
      parent_view_id: page.folder,
      name: &title,
      icon: None,
      seed,
      source: mica_core::ActivitySource::Manual,
    },
  )
  .await?;
  sqlx::query("INSERT INTO plugin_page_creations(workspace_id,user_id,operation_id,request_sha256,view_id,document_id)
    VALUES($1,$2,$3,$4,$5,$6)")
    .bind(ws)
    .bind(user)
    .bind(page.operation)
    .bind(digest)
    .bind(view.id)
    .bind(document.id)
    .execute(&mut *tx)
    .await?;
  tx.commit().await?;
  crate::metrics::METRICS.record_page_created(mica_core::ActivitySource::Manual);
  Ok(CreateOutcome {
    view_id: view.id,
    document_id: document.id,
  })
}
