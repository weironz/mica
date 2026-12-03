use super::ensure_workspace_member;
use crate::routes::auth::user_id_from_headers;
use axum::{
  Json,
  extract::{Path, State},
  http::HeaderMap,
};
use mica_api_types::page_summaries::{DateField, Page, PageSummary, Request, Sort};
use mica_app_core::AppState;
use mica_infra::{ApiError, ApiResult};
use sqlx::PgPool;
use uuid::Uuid;

pub async fn list_page_summaries(
  State(state): State<AppState>,
  headers: HeaderMap,
  Path(workspace): Path<Uuid>,
  Json(request): Json<Request>,
) -> ApiResult<Json<Page>> {
  let user = user_id_from_headers(&state, &headers).await?;
  load(&state.db, user, workspace, &request).await.map(Json)
}

pub(super) async fn load(
  db: &PgPool,
  user: Uuid,
  workspace: Uuid,
  request: &Request,
) -> ApiResult<Page> {
  if user != request.expected_user {
    return Err(ApiError::Forbidden);
  }
  request
    .query
    .validate(workspace, request.granted_folder)
    .map_err(ApiError::BadRequest)?;
  ensure_workspace_member(db, workspace, user).await?;
  // Check membership in the same statement as the read, including when a
  // caller resumes an older cursor after its workspace access was removed.
  let q = &request.query;
  let f = &q.filter;
  let after = q.after();
  let order = match f.sort {
    Sort::Title => "title",
    Sort::Created => "created",
    Sort::Modified => "modified",
  };
  let sql = r#"
    WITH RECURSIVE live(id,folder,allowed,requested) AS (
      SELECT v.id,v.object_type='folder',($3::uuid IS NULL OR (v.object_type='folder' AND v.id=$3)),($4::uuid IS NULL OR (v.object_type='folder' AND v.id=$4))
      FROM views v WHERE v.workspace_id=$1 AND v.parent_view_id IS NULL AND NOT v.is_deleted
      AND EXISTS(SELECT 1 FROM workspace_members m WHERE m.workspace_id=$1 AND m.user_id=$2)
      UNION ALL
      SELECT v.id,v.object_type='folder',p.allowed OR (v.object_type='folder' AND v.id=$3),
             p.requested OR (v.object_type='folder' AND v.id=$4)
      FROM live p JOIN views v ON v.parent_view_id=p.id
      WHERE p.folder AND v.workspace_id=$1 AND NOT v.is_deleted
    ), metadata AS (
      SELECT v.id,v.name COLLATE "C" AS title,v.created_at,greatest(v.updated_at,d.updated_at) AS updated_at
      FROM live p JOIN views v ON v.id=p.id
      LEFT JOIN documents d ON d.id=v.object_id AND d.workspace_id=v.workspace_id
      WHERE p.allowed AND p.requested AND v.object_type=$16::text::object_type
        AND ($5::uuid IS NULL OR v.id=$5) AND strpos(v.name,$6)>0
    ), pages AS (
      SELECT *, CASE WHEN $8 THEN created_at ELSE updated_at END AS range_date,
                CASE WHEN $9='created' THEN created_at ELSE updated_at END AS sort_date FROM metadata
    )
    SELECT id,title,created_at,updated_at FROM pages
    WHERE ($10::timestamptz IS NULL OR range_date >= $10) AND ($11::timestamptz IS NULL OR range_date < $11)
      AND ($12::uuid IS NULL OR CASE WHEN $9='title' THEN
        (CASE WHEN $7 THEN title<$13 ELSE title>$13 END) OR (title=$13 AND id>$12)
      ELSE (CASE WHEN $7 THEN sort_date<$14 ELSE sort_date>$14 END) OR (sort_date=$14 AND id>$12) END)
    ORDER BY CASE WHEN $9='title' AND NOT $7 THEN title END ASC,
             CASE WHEN $9='title' AND $7 THEN title END DESC,
             CASE WHEN $9<>'title' AND NOT $7 THEN sort_date END ASC,
             CASE WHEN $9<>'title' AND $7 THEN sort_date END DESC, id ASC
    LIMIT $15"#;
  let after_date = after.and_then(|x| match f.sort {
    Sort::Created => x.created_at,
    Sort::Modified => x.updated_at,
    Sort::Title => None,
  });
  let rows = sqlx::query_as::<_, PageSummary>(sql)
    .bind(workspace)
    .bind(user)
    .bind(request.granted_folder)
    .bind(f.folder)
    .bind(f.page_id)
    .bind(&f.title_contains)
    .bind(f.descending)
    .bind(f.date_field == DateField::Created)
    .bind(order)
    .bind(f.from)
    .bind(f.until)
    .bind(after.map(|x| x.id))
    .bind(after.map(|x| &x.title))
    .bind(after_date)
    .bind((q.limit + 1) as i64)
    .bind(mica_api_types::View::SERVER_NOTE_TYPE)
    .fetch_all(db)
    .await?;
  let more = rows.len() > q.limit;
  Ok(q.finish_page(workspace, request.granted_folder, rows, more))
}
